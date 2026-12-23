//! Antigravity (Google) usage.
//!
//! Ported from the upstream Windows monitor (`src/poller/antigravity.rs`). The
//! Code Assist endpoints, the quota-summary selection, and the
//! remaining-fraction maths are upstream's. Credential discovery is rewritten:
//! upstream reads the `gemini:antigravity` entry out of Windows Credential
//! Manager, so here the same target name is looked up in the desktop secret
//! store, with the on-disk auth files the Linux build writes tried first.

use std::collections::HashMap;
use std::path::PathBuf;

use serde::Deserialize;

use super::secret_store;
use super::{
    build_agent, non_empty_environment, parse_iso8601, request_error, PollError, PollOptions,
};
use crate::diagnose;
use crate::models::{slug, UsageData, UsageLimit, UsageSection};

const CREDENTIAL_TARGET: &str = "gemini:antigravity";
const AUTH_FILE_ENV: &str = "ANTIGRAVITY_AUTH_FILE";
/// The daily summary lists the "Gemini 4 Argon" group only for this form of
/// the Antigravity CLI's User-Agent.
const USER_AGENT: &str = "antigravity/cli/1.4.0";
const ENDPOINTS: &[&str] = &[
    "https://daily-cloudcode-pa.googleapis.com",
    "https://cloudcode-pa.googleapis.com",
    "https://daily-cloudcode-pa.sandbox.googleapis.com",
];

#[derive(Deserialize)]
struct AuthFile {
    token: TokenData,
}

#[derive(Deserialize)]
struct TokenData {
    access_token: String,
}

#[derive(Deserialize)]
struct LoadResponse {
    #[serde(rename = "cloudaicompanionProject")]
    project: Option<String>,
}

#[derive(Deserialize)]
struct ModelsResponse {
    models: HashMap<String, ModelInfo>,
}

#[derive(Deserialize)]
struct ModelInfo {
    #[serde(rename = "quotaInfo")]
    quota_info: Option<QuotaInfo>,
}

#[derive(Deserialize)]
struct QuotaInfo {
    #[serde(rename = "remainingFraction")]
    remaining_fraction: Option<f64>,
    #[serde(rename = "resetTime")]
    reset_time: Option<String>,
}

#[derive(Deserialize)]
struct QuotaSummaryResponse {
    groups: Option<Vec<QuotaSummaryGroup>>,
}

#[derive(Deserialize)]
struct QuotaSummaryGroup {
    #[serde(rename = "displayName")]
    display_name: Option<String>,
    description: Option<String>,
    buckets: Option<Vec<QuotaSummaryBucket>>,
}

#[derive(Deserialize)]
struct QuotaSummaryBucket {
    #[serde(rename = "bucketId")]
    bucket_id: Option<String>,
    #[serde(rename = "displayName")]
    display_name: Option<String>,
    window: Option<String>,
    #[serde(rename = "remainingFraction")]
    remaining_fraction: Option<f64>,
    #[serde(rename = "resetTime")]
    reset_time: Option<String>,
}

pub fn poll(_options: PollOptions) -> Result<UsageData, PollError> {
    let token = read_credentials().ok_or_else(|| {
        diagnose::log("Antigravity poll failed: no credentials found");
        PollError::NoCredentials
    })?;
    fetch_usage(&token.access_token)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Source {
    Summary,
    Models,
}

fn fetch_usage(token: &str) -> Result<UsageData, PollError> {
    select_usage(ENDPOINTS, |base_url| {
        fetch_usage_from_endpoint(base_url, token)
    })
}

/// The three hosts serve the same API to different cohorts, so each is tried
/// before giving up. The first quota summary is authoritative. Model quotas do
/// not say which window they belong to, so they only count when no host has a
/// summary. An auth failure anywhere outranks a transport failure — the token
/// is the thing the user has to fix.
fn select_usage(
    endpoints: &[&str],
    mut fetch: impl FnMut(&str) -> Result<(UsageData, Source), PollError>,
) -> Result<UsageData, PollError> {
    let mut models = None;
    let mut auth_error = false;
    let mut last_error = PollError::RequestFailed;

    for base_url in endpoints {
        match fetch(base_url) {
            Ok((data, Source::Summary)) => return Ok(data),
            Ok((data, Source::Models)) => {
                models.get_or_insert(data);
            }
            Err(PollError::AuthRequired) => auth_error = true,
            Err(error) => last_error = error,
        }
    }

    models.ok_or(if auth_error {
        PollError::AuthRequired
    } else {
        last_error
    })
}

fn fetch_usage_from_endpoint(
    base_url: &str,
    token: &str,
) -> Result<(UsageData, Source), PollError> {
    let project = fetch_project(base_url, token)?;

    if let Some(project) = project.as_deref() {
        match fetch_quota_summary(base_url, token, project) {
            Ok(data) => return Ok((data, Source::Summary)),
            Err(PollError::AuthRequired) => return Err(PollError::AuthRequired),
            Err(error) => diagnose::log(format!(
                "Antigravity retrieveUserQuotaSummary failed, falling back to model quota: {error:?}"
            )),
        }
    }

    let models = fetch_models(base_url, token, project.as_deref())?;
    usage_from_models(models)
        .map(|data| (data, Source::Models))
        .ok_or(PollError::RequestFailed)
}

fn post_json<T: serde::de::DeserializeOwned>(
    url: &str,
    token: &str,
    body: serde_json::Value,
    context: &str,
) -> Result<T, PollError> {
    let response = match build_agent()?
        .post(url)
        .set("Authorization", &format!("Bearer {token}"))
        .set("Content-Type", "application/json")
        .set("User-Agent", USER_AGENT)
        .send_json(&body)
    {
        Ok(response) => response,
        Err(error) => return Err(request_error(error, &format!("Antigravity {context}"))),
    };

    response.into_json().map_err(|error| {
        diagnose::log_error(
            &format!("unable to parse Antigravity {context} response"),
            error,
        );
        PollError::RequestFailed
    })
}

fn fetch_project(base_url: &str, token: &str) -> Result<Option<String>, PollError> {
    let response: LoadResponse = post_json(
        &format!("{base_url}/v1internal:loadCodeAssist"),
        token,
        serde_json::json!({"metadata": {"ideType": "ANTIGRAVITY"}}),
        "loadCodeAssist",
    )?;
    Ok(response.project.filter(|project| !project.is_empty()))
}

fn fetch_models(
    base_url: &str,
    token: &str,
    project: Option<&str>,
) -> Result<ModelsResponse, PollError> {
    post_json(
        &format!("{base_url}/v1internal:fetchAvailableModels"),
        token,
        match project {
            Some(project) => serde_json::json!({"project": project}),
            None => serde_json::json!({}),
        },
        "fetchAvailableModels",
    )
}

/// Gemini models only: another family's quota must not pass for Gemini's.
fn usage_from_models(response: ModelsResponse) -> Option<UsageData> {
    let session = best_section(
        response
            .models
            .into_iter()
            .filter(|(model, _)| model.starts_with("gemini"))
            .filter_map(|(_, info)| section_from_quota(info.quota_info?)),
    )?;
    Some(UsageData {
        session,
        ..Default::default()
    })
}

fn fetch_quota_summary(base_url: &str, token: &str, project: &str) -> Result<UsageData, PollError> {
    let response: QuotaSummaryResponse = post_json(
        &format!("{base_url}/v1internal:retrieveUserQuotaSummary"),
        token,
        serde_json::json!({"project": project}),
        "retrieveUserQuotaSummary",
    )?;
    usage_from_summary(response).ok_or(PollError::RequestFailed)
}

fn section_from_quota(quota: QuotaInfo) -> Option<UsageSection> {
    let remaining = quota.remaining_fraction?.clamp(0.0, 1.0);
    Some(UsageSection::new(
        (1.0 - remaining) * 100.0,
        parse_iso8601(quota.reset_time.as_deref()),
    ))
}

fn section_from_summary_bucket(bucket: &QuotaSummaryBucket) -> Option<UsageSection> {
    let remaining = bucket.remaining_fraction?.clamp(0.0, 1.0);
    Some(UsageSection::new(
        (1.0 - remaining) * 100.0,
        parse_iso8601(bucket.reset_time.as_deref()),
    ))
}

/// Antigravity groups quota by model family. The main Gemini pool fills the
/// headline windows; every other pool (Claude and GPT, Gemini 4 Argon) has its
/// own allowance and is listed under the other limits.
///
/// Any list of groups is an answer: without a recognised window there is no
/// limit data, which is not a failure to paper over with model quotas.
fn usage_from_summary(response: QuotaSummaryResponse) -> Option<UsageData> {
    let groups = response.groups?;
    let headline = headline_group(&groups);
    let mut data = headline
        .and_then(|index| usage_from_summary_group(&groups[index]))
        .unwrap_or_default();
    data.limits = groups
        .iter()
        .enumerate()
        .filter(|(index, _)| Some(*index) != headline)
        .flat_map(|(_, group)| limits_from_summary_group(group))
        .collect();
    Some(data)
}

/// Which group is the main Gemini pool.
fn headline_group(groups: &[QuotaSummaryGroup]) -> Option<usize> {
    let find = |matches: &dyn Fn(&QuotaSummaryGroup) -> bool| {
        groups
            .iter()
            .position(|group| matches(group) && usage_from_summary_group(group).is_some())
    };
    let is_main = |group: &QuotaSummaryGroup| is_gemini_group(group) && !is_argon_group(group);

    if let Some(index) = find(&is_main) {
        return Some(index);
    }
    let is_named = |group: &QuotaSummaryGroup| {
        is_gemini_group(group) || is_argon_group(group) || is_external_group(group)
    };
    if !groups.iter().any(is_named) {
        // An unrecognised group stands in only when it is the sole one with
        // quota; a guess by position could show one pool under another's name.
        let mut unnamed =
            (0..groups.len()).filter(|index| usage_from_summary_group(&groups[*index]).is_some());
        return unnamed.next().filter(|_| unnamed.next().is_none());
    }
    // Google has folded Argon into the main pool, whose description then lists
    // it. Its buckets still carry the generic Gemini ids; Argon's own do not.
    find(&|group| is_argon_group(group) && has_generic_gemini_buckets(group))
}

fn group_windows(group: &QuotaSummaryGroup) -> impl Iterator<Item = (bool, UsageSection)> + '_ {
    group.buckets.iter().flatten().filter_map(|bucket| {
        let window = bucket.window.as_deref()?;
        let weekly = window.eq_ignore_ascii_case("weekly");
        (weekly || window.eq_ignore_ascii_case("5h"))
            .then_some((weekly, section_from_summary_bucket(bucket)?))
    })
}

fn usage_from_summary_group(group: &QuotaSummaryGroup) -> Option<UsageData> {
    let mut data = UsageData::default();
    let mut has_quota = false;
    for (weekly, section) in group_windows(group) {
        if weekly {
            data.weekly = section;
        } else {
            data.session = section;
        }
        has_quota = true;
    }
    has_quota.then_some(data)
}

/// `Claude and GPT 5h`, `Gemini 4 Argon 7d`: the pool, then the window.
fn limits_from_summary_group(group: &QuotaSummaryGroup) -> Vec<UsageLimit> {
    let name = match group.display_name.as_deref().map(str::trim) {
        Some(name) if !name.is_empty() => name,
        _ if is_external_group(group) => "Claude and GPT",
        _ => return Vec::new(),
    };
    let pool = name
        .strip_suffix(" models")
        .or_else(|| name.strip_suffix(" Models"))
        .unwrap_or(name);
    group_windows(group)
        .map(|(weekly, usage)| {
            let (kind, window) = if weekly {
                ("weekly", "7d")
            } else {
                ("session", "5h")
            };
            UsageLimit {
                key: format!("{}_{kind}", slug(name)),
                label: format!("{pool} {window}"),
                active: false,
                usage,
            }
        })
        .collect()
}

/// Whether any of a group's names, or one of its bucket ids, matches.
fn group_mentions(
    group: &QuotaSummaryGroup,
    text: impl Fn(&str) -> bool,
    bucket_id: impl Fn(&str) -> bool,
) -> bool {
    let matches = |value: &Option<String>, test: &dyn Fn(&str) -> bool| {
        value
            .as_deref()
            .is_some_and(|value| test(&value.to_ascii_lowercase()))
    };
    matches(&group.display_name, &text)
        || matches(&group.description, &text)
        || group.buckets.iter().flatten().any(|bucket| {
            matches(&bucket.bucket_id, &bucket_id) || matches(&bucket.display_name, &text)
        })
}

fn is_gemini_group(group: &QuotaSummaryGroup) -> bool {
    group_mentions(
        group,
        |text| text.contains("gemini"),
        |id| id.starts_with("gemini-"),
    )
}

/// Gemini 4 Argon has a pool of its own beside the main Gemini one.
fn is_argon_group(group: &QuotaSummaryGroup) -> bool {
    group_mentions(
        group,
        |text| text.contains("argon"),
        |id| id.contains("argon"),
    )
}

fn is_external_group(group: &QuotaSummaryGroup) -> bool {
    group_mentions(
        group,
        |text| {
            ["claude", "gpt", "external"]
                .iter()
                .any(|name| text.contains(name))
        },
        |id| {
            ["claude-", "gpt-", "3p-"]
                .iter()
                .any(|prefix| id.starts_with(prefix))
        },
    )
}

fn has_generic_gemini_buckets(group: &QuotaSummaryGroup) -> bool {
    group.buckets.iter().flatten().any(|bucket| {
        bucket.bucket_id.as_deref().is_some_and(|id| {
            let id = id.to_ascii_lowercase();
            id.starts_with("gemini-") && !id.contains("argon")
        })
    })
}

/// Without a quota summary the closest thing to "how used up am I" is the
/// most-consumed model quota.
fn best_section<I: IntoIterator<Item = UsageSection>>(sections: I) -> Option<UsageSection> {
    sections.into_iter().max_by(|a, b| {
        a.percentage
            .partial_cmp(&b.percentage)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.resets_at.cmp(&b.resets_at))
    })
}

fn auth_paths() -> Vec<PathBuf> {
    let mut paths = Vec::new();
    if let Some(path) = non_empty_environment(AUTH_FILE_ENV).map(PathBuf::from) {
        paths.push(path);
    }
    if let Some(home) = dirs::home_dir() {
        paths.push(home.join(".antigravity").join("auth.json"));
    }
    if let Some(config) = dirs::config_dir() {
        paths.push(config.join("Antigravity").join("auth.json"));
    }
    paths
}

fn read_credentials() -> Option<TokenData> {
    let from_file = auth_paths()
        .into_iter()
        .find_map(|path| std::fs::read_to_string(path).ok());
    let content = match from_file {
        Some(content) => content,
        None => secret_store::read_secret(CREDENTIAL_TARGET)?,
    };
    parse_credentials(&content)
}

fn parse_credentials(content: &str) -> Option<TokenData> {
    let auth: AuthFile = serde_json::from_str(content).ok()?;
    (!auth.token.access_token.is_empty()).then_some(auth.token)
}

pub(super) fn credential_watch_snapshot() -> Vec<String> {
    let mut snapshot: Vec<String> = auth_paths()
        .iter()
        .map(|path| super::file_watch_signature(path))
        .collect();
    snapshot.push(secret_store::watch_signature(CREDENTIAL_TARGET));
    snapshot
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remaining_fraction_becomes_consumed_percentage() {
        let section = section_from_quota(QuotaInfo {
            remaining_fraction: Some(0.25),
            reset_time: Some("2026-08-25T19:27:24Z".into()),
        })
        .unwrap();
        assert_eq!(section.percentage, 75.0);
        assert!(section.resets_at.is_some());
    }

    fn summary(json: &str) -> Option<UsageData> {
        usage_from_summary(serde_json::from_str(json).unwrap())
    }

    fn labels(data: &UsageData) -> Vec<(&str, f64)> {
        data.limits
            .iter()
            .map(|limit| (limit.label.as_str(), limit.usage.percentage.round()))
            .collect()
    }

    #[test]
    fn the_live_summary_splits_gemini_from_claude_and_gpt() {
        // Upstream's fixture: the Gemini group's description lists Argon.
        let data = summary(include_str!("fixtures/antigravity.json")).unwrap();
        assert_eq!(data.session.percentage.round(), 20.0);
        assert_eq!(data.weekly.percentage.round(), 45.0);
        assert!(data.weekly.resets_at.is_some());
        assert_eq!(
            labels(&data),
            [("Claude and GPT 7d", 0.0), ("Claude and GPT 5h", 10.0)]
        );
        assert_eq!(data.limits[0].key, "claude_and_gpt_models_weekly");
    }

    #[test]
    fn a_separate_argon_pool_never_fills_the_main_one() {
        let argon = r#"{"displayName":"Gemini 4 Argon","buckets":[
            {"bucketId":"gemini-4-argon","window":"weekly","remainingFraction":0.9}]}"#;
        let main = r#"{"displayName":"Gemini Models","buckets":[
            {"bucketId":"gemini-5h","window":"5h","remainingFraction":0.5}]}"#;
        let data = summary(&format!(r#"{{"groups":[{argon},{main}]}}"#)).unwrap();
        assert_eq!(data.session.percentage, 50.0);
        assert!(!data.weekly.available);
        assert_eq!(labels(&data), [("Gemini 4 Argon 7d", 10.0)]);

        let alone = summary(&format!(r#"{{"groups":[{argon}]}}"#)).unwrap();
        assert!(!alone.session.available && !alone.weekly.available);
        assert_eq!(alone.limits.len(), 1);
    }

    #[test]
    fn pools_are_never_guessed_by_position() {
        let other =
            r#"{"displayName":"Other","buckets":[{"window":"weekly","remainingFraction":0.4}]}"#;
        // A sole unnamed group is the account's quota.
        let data = summary(&format!(r#"{{"groups":[{other}]}}"#)).unwrap();
        assert_eq!(data.weekly.percentage, 60.0);
        assert!(data.limits.is_empty());

        // Two of them, or one beside a named pool, stay under their own names.
        for neighbour in [
            other,
            r#"{"displayName":"Gemini","buckets":[]}"#,
            r#"{"displayName":"Claude and GPT models","buckets":[]}"#,
        ] {
            let data = summary(&format!(r#"{{"groups":[{neighbour},{other}]}}"#)).unwrap();
            assert!(!data.weekly.available, "{neighbour}");
            assert!(data.limits.iter().all(|limit| limit.label == "Other 7d"));
        }
    }

    #[test]
    fn a_summary_without_windows_is_an_answer_and_no_groups_is_not() {
        let data = summary(
            r#"{"groups":[{"displayName":"Gemini","buckets":[{"window":"daily","remainingFraction":0.4}]}]}"#,
        )
        .unwrap();
        assert_eq!(data, UsageData::default());
        assert!(summary(r#"{"groups":[]}"#).is_some());
        assert!(summary("{}").is_none());
    }

    #[test]
    fn the_first_summary_wins_and_model_quotas_are_a_last_resort() {
        let usage = |percentage| UsageData {
            session: UsageSection::new(percentage, None),
            ..Default::default()
        };
        let session = |result: Result<UsageData, PollError>| result.unwrap().session.percentage;

        let mut asked = Vec::new();
        let data = select_usage(&["a", "b", "c"], |url| {
            asked.push(url.to_string());
            match url {
                "a" => Ok((usage(1.0), Source::Models)),
                _ => Ok((usage(2.0), Source::Summary)),
            }
        });
        assert_eq!(session(data), 2.0);
        assert_eq!(asked, ["a", "b"]);

        let data = select_usage(&["a", "b", "c"], |url| match url {
            "a" => Err(PollError::AuthRequired),
            "b" => Ok((usage(3.0), Source::Models)),
            _ => Ok((usage(4.0), Source::Models)),
        });
        assert_eq!(session(data), 3.0);

        let failed = select_usage(&["a", "b"], |url| {
            Err(if url == "a" {
                PollError::AuthRequired
            } else {
                PollError::RequestFailed
            })
        });
        assert_eq!(failed, Err(PollError::AuthRequired));
    }

    #[test]
    fn model_quotas_report_gemini_only() {
        let models = |json: &str| usage_from_models(serde_json::from_str(json).unwrap());
        let data = models(
            r#"{"models":{
                "gemini-3-pro":{"quotaInfo":{"remainingFraction":0.75}},
                "gemini-3-flash":{"quotaInfo":{"remainingFraction":0.5}},
                "claude-opus":{"quotaInfo":{"remainingFraction":0.1}},
                "gemini-embedding":{}
            }}"#,
        )
        .unwrap();
        assert_eq!(data.session.percentage, 50.0);
        assert!(
            models(r#"{"models":{"claude-opus":{"quotaInfo":{"remainingFraction":0.1}}}}"#)
                .is_none()
        );
    }

    #[test]
    fn the_most_consumed_model_quota_wins() {
        let section = best_section([
            UsageSection::new(10.0, None),
            UsageSection::new(80.0, Some(5)),
            UsageSection::new(40.0, None),
        ])
        .unwrap();
        assert_eq!(section.percentage, 80.0);
    }

    #[test]
    fn credentials_need_a_non_empty_access_token() {
        assert!(parse_credentials(r#"{"token":{"access_token":""}}"#).is_none());
        assert_eq!(
            parse_credentials(r#"{"token":{"access_token":"abc"}}"#)
                .unwrap()
                .access_token,
            "abc"
        );
    }
}
