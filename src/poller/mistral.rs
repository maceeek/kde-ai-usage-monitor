//! Mistral Vibe usage.
//!
//! Ported from the upstream Windows monitor (`src/poller/mistral.rs`, new in
//! v2.27). The endpoint and the budget mapping are upstream's, as is the order
//! in which Vibe's own key locations are tried. Vibe stores its key through
//! Python's `keyring`, which means the Secret Service or KWallet here instead
//! of Windows Credential Manager.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::PathBuf;

use serde::Deserialize;

use super::secret_store;
use super::{
    build_agent, non_empty_environment, parse_iso8601, request_error, PollError, PollOptions,
};
use crate::diagnose;
use crate::models::{UsageData, UsageSection};

/// The budget endpoint Vibe reads for its own usage line.
const BUDGET_URL: &str = "https://api.mistral.ai/v1/billing/budget";
/// Vibe reads this variable before anything it stored itself, and uses the
/// same name in its `.env` file and in the keyring.
const API_KEY: &str = "MISTRAL_API_KEY";
const VIBE_HOME_ENV: &str = "VIBE_HOME";
const KEYRING_SERVICE: &str = "ai.mistral.vibe";
const USER_AGENT: &str = concat!(env!("CARGO_PKG_NAME"), "/", env!("CARGO_PKG_VERSION"));

#[derive(Debug, Deserialize)]
struct BudgetResponse {
    vibe_budget: Option<VibeBudget>,
}

#[derive(Debug, Deserialize)]
struct VibeBudget {
    usage_percentage: Option<f64>,
    reset_at: Option<String>,
}

/// Where a key may be, and how to read it.
type KeySource = (&'static str, fn() -> Option<String>);

pub fn poll(_options: PollOptions) -> Result<UsageData, PollError> {
    // Lazy, so the keyring is only asked when the earlier keys do not work.
    let sources: [KeySource; 3] = [
        ("the environment", || non_empty_environment(API_KEY)),
        ("Vibe's .env file", env_file_key),
        ("the keyring", || {
            secret_store::read_python_keyring(KEYRING_SERVICE, API_KEY)
        }),
    ];

    let mut tried: Vec<String> = Vec::new();
    let mut last_error = PollError::NoCredentials;
    for (source, read) in sources {
        let Some(key) = read().filter(|key| is_header_safe_token(key) && !tried.contains(key))
        else {
            continue;
        };
        match fetch_usage(&key) {
            // Another stored key may belong to a workspace that can see its
            // usage: Mistral answers 403 when this one's role cannot.
            Err(error @ (PollError::AuthRequired | PollError::RequestFailed)) => {
                diagnose::log(format!(
                    "Mistral did not accept the key from {source}: {error:?}"
                ));
                last_error = error;
                tried.push(key);
            }
            result => return result,
        }
    }
    if last_error == PollError::NoCredentials {
        diagnose::log(
            "Mistral poll failed: no Vibe login found (sign in with 'vibe', or set MISTRAL_API_KEY)",
        );
    }
    Err(last_error)
}

fn fetch_usage(key: &str) -> Result<UsageData, PollError> {
    let response = match build_agent()?
        .get(BUDGET_URL)
        .set("Authorization", &format!("Bearer {key}"))
        .set("Accept", "application/json")
        .set("User-Agent", USER_AGENT)
        .call()
    {
        Ok(response) => response,
        Err(error) => return Err(request_error(error, "Mistral budget endpoint")),
    };

    let response: BudgetResponse = response.into_json().map_err(|error| {
        diagnose::log_error("unable to parse Mistral usage response", error);
        PollError::RequestFailed
    })?;
    usage_from_budget(response).ok_or_else(|| {
        diagnose::log("Mistral usage response has no Vibe budget");
        PollError::RequestFailed
    })
}

/// The Vibe allowance is one monthly pool with no short window, so like
/// Copilot's it is the long window, and the session stays unreported.
fn usage_from_budget(response: BudgetResponse) -> Option<UsageData> {
    let budget = response.vibe_budget?;
    let percentage = budget.usage_percentage.filter(|value| value.is_finite())?;
    Some(UsageData {
        weekly: UsageSection::new(percentage, parse_iso8601(budget.reset_at.as_deref())),
        weekly_label: Some("30d".into()),
        ..Default::default()
    })
}

fn env_file_path() -> Option<PathBuf> {
    let home = match non_empty_environment(VIBE_HOME_ENV) {
        Some(home) => match home.strip_prefix("~/") {
            Some(rest) => dirs::home_dir()?.join(rest),
            None => PathBuf::from(home),
        },
        None => dirs::home_dir()?.join(".vibe"),
    };
    Some(home.join(".env"))
}

fn env_file_key() -> Option<String> {
    env_file_value(&std::fs::read_to_string(env_file_path()?).ok()?, API_KEY)
}

/// Vibe writes this file with python-dotenv, which quotes values; hand-edited
/// files may also use `export` or no quotes at all. The last assignment wins.
fn env_file_value(content: &str, name: &str) -> Option<String> {
    content.lines().rev().find_map(|line| {
        let line = line.trim();
        let line = line.strip_prefix("export ").unwrap_or(line);
        let (key, value) = line.split_once('=')?;
        if key.trim() != name {
            return None;
        }
        let value = value.trim();
        let value = ['\'', '"']
            .into_iter()
            .find_map(|quote| Some(value.strip_prefix(quote)?.split_once(quote)?.0))
            .unwrap_or_else(|| value.split(" #").next().unwrap_or(value).trim());
        (!value.is_empty()).then(|| value.to_string())
    })
}

/// Keys go into a header, so anything that could split it is unusable.
fn is_header_safe_token(token: &str) -> bool {
    !token.is_empty() && token.bytes().all(|byte| byte.is_ascii_graphic())
}

/// Fingerprints only: the variable is hashed, the file reduced to size and
/// mtime. The keyring is deliberately not asked here — this is called every
/// few seconds in `--watch` mode.
pub(super) fn credential_watch_snapshot() -> Vec<String> {
    let environment = match non_empty_environment(API_KEY) {
        Some(value) => {
            let mut hasher = DefaultHasher::new();
            value.hash(&mut hasher);
            format!("{API_KEY}|present|{:x}", hasher.finish())
        }
        None => format!("{API_KEY}|missing"),
    };
    std::iter::once(environment)
        .chain(env_file_path().map(|path| super::file_watch_signature(&path)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn usage(json: &str) -> Option<UsageData> {
        usage_from_budget(serde_json::from_str(json).unwrap())
    }

    #[test]
    fn the_vibe_budget_is_the_monthly_window() {
        let data = usage(include_str!("fixtures/mistral.json")).unwrap();
        assert_eq!(data.weekly.percentage, 37.5);
        assert_eq!(data.weekly.resets_at, Some(1_796_083_200));
        assert_eq!(data.weekly_label.as_deref(), Some("30d"));
        assert!(!data.session.available);

        let overspent =
            usage(r#"{"vibe_budget": {"usage_percentage": 112.0, "reset_at": null}}"#).unwrap();
        assert_eq!(overspent.weekly.percentage, 100.0);
        assert_eq!(overspent.weekly.resets_at, None);
    }

    #[test]
    fn responses_without_a_vibe_budget_are_rejected() {
        assert!(usage("{}").is_none());
        assert!(usage(r#"{"vibe_budget": null}"#).is_none());
        assert!(usage(r#"{"vibe_budget": {"initial_budget": 15.0}}"#).is_none());
    }

    #[test]
    fn env_file_keys_parse_as_vibe_writes_them() {
        let read = |content: &str| env_file_value(content, API_KEY);
        for content in [
            "MISTRAL_API_KEY='abc123'\n",
            "MISTRAL_API_KEY=\"abc123\"",
            "export MISTRAL_API_KEY=abc123",
            "  MISTRAL_API_KEY = abc123 # note\r\n",
            "MISTRAL_API_KEY='old'\nOTHER=1\nMISTRAL_API_KEY='abc123'",
        ] {
            assert_eq!(read(content).as_deref(), Some("abc123"), "{content}");
        }
        assert!(read("OTHER_MISTRAL_API_KEY='abc'\n# MISTRAL_API_KEY=x").is_none());
        assert!(read("MISTRAL_API_KEY=''").is_none());
        assert!(read("").is_none());
    }

    #[test]
    fn keys_that_could_split_a_header_are_refused() {
        assert!(is_header_safe_token("abc123"));
        assert!(!is_header_safe_token(""));
        assert!(!is_header_safe_token("abc\r\nInjected: yes"));
        assert!(!is_header_safe_token("two words"));
    }
}
