//! Cursor usage.
//!
//! Ported from the upstream Windows monitor (`src/poller/cursor.rs`). The
//! endpoints, the session-cookie construction, and the JWT subject extraction
//! are upstream's; the state database lives under the Linux config directory
//! and is read through the system SQLite rather than Windows'.
//!
//! Upstream also decrypts logins that newer Cursor builds encrypt, using
//! Windows' data protection. On Linux that would mean reading Cursor's master
//! key out of the wallet, so here such a login is only recognised and reported.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Deserializer};

use super::{
    build_agent, non_empty_environment, parse_iso8601, request_error, PollError, PollOptions,
};
use crate::diagnose;
use crate::models::{now_unix, UsageData, UsageSection};

const USAGE_SUMMARY_URL: &str = "https://cursor.com/api/usage-summary";
/// The service the Cursor app itself asks. It reports the current allowance
/// where the dashboard summary can describe a stale period.
const CURRENT_PERIOD_URL: &str =
    "https://api2.cursor.sh/aiserver.v1.DashboardService/GetCurrentPeriodUsage";
const SESSION_TOKEN_ENV: &str = "CURSOR_SESSION_TOKEN";
const ACCESS_TOKEN_KEY: &str = "cursorAuth/accessToken";
/// Marks a token that Cursor encrypted with Electron's `safeStorage`.
const SAFE_STORAGE_PREFIX: &str = "cursor-safe-storage:v1:";
const ITEM_TABLE_QUERY: &str = "SELECT value FROM ItemTable WHERE key = ?1";

/// Bearer token and dashboard cookie, both from the same login: the two
/// endpoints authenticate differently.
#[derive(Debug, PartialEq)]
struct Auth {
    access_token: String,
    cookie: String,
}

#[derive(Deserialize)]
struct UsageSummaryResponse {
    #[serde(rename = "billingCycleEnd")]
    billing_cycle_end: Option<String>,
    #[serde(rename = "individualUsage")]
    individual_usage: Option<IndividualUsage>,
}

#[derive(Deserialize)]
struct IndividualUsage {
    plan: Option<PlanUsage>,
}

#[derive(Deserialize)]
struct PlanUsage {
    #[serde(
        default,
        rename = "autoPercentUsed",
        alias = "auto_percent_used",
        deserialize_with = "optional_number"
    )]
    auto_percent_used: Option<f64>,
    #[serde(
        default,
        rename = "apiPercentUsed",
        alias = "api_percent_used",
        deserialize_with = "optional_number"
    )]
    api_percent_used: Option<f64>,
    #[serde(
        default,
        rename = "totalPercentUsed",
        alias = "total_percent_used",
        deserialize_with = "optional_number"
    )]
    total_percent_used: Option<f64>,
}

pub fn poll(_options: PollOptions) -> Result<UsageData, PollError> {
    let auth = read_auth()?.ok_or_else(|| {
        diagnose::log(
            "Cursor poll failed: no session found (sign in to Cursor or set CURSOR_SESSION_TOKEN)",
        );
        PollError::NoCredentials
    })?;
    prefer_current_period(
        || fetch_current_period(&auth.access_token),
        || fetch_summary(&auth.cookie),
    )
}

/// An explicit environment value takes priority over the access token Cursor
/// persists in its own state database.
fn read_auth() -> Result<Option<Auth>, PollError> {
    match non_empty_environment(SESSION_TOKEN_ENV) {
        Some(token) => Ok(auth_from_environment(&token)),
        None => match read_access_token_from_state_db() {
            Some(stored) => auth_from_stored_token(stored),
            None => Ok(None),
        },
    }
}

/// The variable may hold a raw access token, a `WorkosCursorSessionToken`
/// cookie, or the combined `<user id>::<access token>` form.
fn auth_from_environment(token: &str) -> Option<Auth> {
    let cookie = normalize_session_cookie(token)?;
    let access_token = cookie
        .split_once("%3A%3A")
        .map(|(_, token)| token)
        .filter(|token| !token.is_empty())
        .unwrap_or(&cookie)
        .to_string();
    Some(Auth {
        access_token,
        cookie,
    })
}

fn auth_from_stored_token(access_token: String) -> Result<Option<Auth>, PollError> {
    if access_token.starts_with(SAFE_STORAGE_PREFIX) {
        diagnose::log("Cursor's stored login is encrypted; set CURSOR_SESSION_TOKEN instead");
        return Err(PollError::EncryptedCredentials);
    }
    Ok(cookie_from_access_token(&access_token).map(|cookie| Auth {
        access_token,
        cookie,
    }))
}

fn normalize_session_cookie(token: &str) -> Option<String> {
    if token.bytes().any(|byte| matches!(byte, b'\r' | b'\n')) {
        return None;
    }
    let token = token
        .trim()
        .strip_prefix("WorkosCursorSessionToken=")
        .unwrap_or(token.trim())
        .trim();
    if token.is_empty() {
        None
    } else if token.contains("%3A%3A") {
        Some(token.to_string())
    } else if token.contains("::") {
        Some(token.replace("::", "%3A%3A"))
    } else {
        cookie_from_access_token(token).or_else(|| Some(token.to_string()))
    }
}

/// The dashboard cookie is `<user id>::<access token>`, URL-encoded.
fn cookie_from_access_token(access_token: &str) -> Option<String> {
    Some(format!(
        "{}%3A%3A{access_token}",
        extract_user_id(access_token)?
    ))
}

fn extract_user_id(jwt: &str) -> Option<String> {
    let payload = jwt.split('.').nth(1)?;
    let decoded = base64_url_decode(payload)?;
    let json: serde_json::Value = serde_json::from_slice(&decoded).ok()?;
    let subject = json.get("sub")?.as_str()?;
    Some(
        subject
            .rsplit_once('|')
            .map(|(_, id)| id.to_string())
            .unwrap_or_else(|| subject.to_string()),
    )
}

fn base64_url_decode(input: &str) -> Option<Vec<u8>> {
    if input.len() % 4 == 1 {
        return None;
    }
    let mut output = Vec::with_capacity(input.len() * 3 / 4);
    let mut buffer = 0u32;
    let mut bits = 0u32;
    for byte in input.bytes() {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'-' => 62,
            b'_' => 63,
            _ => return None,
        } as u32;
        buffer = (buffer << 6) | value;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            output.push(((buffer >> bits) & 0xff) as u8);
        }
    }
    // Whatever is left over must be padding zeroes, not dropped data.
    let padding_mask = (1u32 << bits).saturating_sub(1);
    (buffer & padding_mask == 0).then_some(output)
}

fn state_db_paths() -> Vec<PathBuf> {
    let Some(config) = dirs::config_dir() else {
        return Vec::new();
    };
    // Cursor's own build and the community Flatpak disagree on capitalisation.
    ["Cursor", "cursor"]
        .iter()
        .map(|directory| {
            config
                .join(directory)
                .join("User")
                .join("globalStorage")
                .join("state.vscdb")
        })
        .collect()
}

fn state_db_path() -> Option<PathBuf> {
    state_db_paths().into_iter().find(|path| path.is_file())
}

fn read_access_token_from_state_db() -> Option<String> {
    let path = state_db_path()?;
    match query_access_token(&path) {
        Ok(token) => token,
        Err(error) => {
            // A running Cursor holds a write lock often enough that a copy is
            // the normal path rather than the exception.
            diagnose::log(format!(
                "Cursor state DB direct read failed ({error}); retrying via temp copy"
            ));
            query_access_token_from_copy(&path)
        }
    }
}

fn query_access_token_from_copy(path: &Path) -> Option<String> {
    let temporary = std::env::temp_dir().join(format!(
        "kde-ai-usage-monitor-cursor-{}-{}.vscdb",
        std::process::id(),
        now_unix()
    ));
    if let Err(error) = std::fs::copy(path, &temporary) {
        diagnose::log(format!("Cursor state DB temp copy failed: {error}"));
        return None;
    }
    let result = query_access_token(&temporary);
    let _ = std::fs::remove_file(&temporary);
    match result {
        Ok(token) => token,
        Err(error) => {
            diagnose::log(format!("Cursor state DB temp-copy read failed: {error}"));
            None
        }
    }
}

fn query_access_token(path: &Path) -> Result<Option<String>, crate::linux_sqlite::Error> {
    crate::linux_sqlite::query_optional_text(path, ITEM_TABLE_QUERY, ACCESS_TOKEN_KEY)
        .map(|token| token.filter(|token| !token.is_empty()))
}

/// Ask the app's own service first and the dashboard only when that fails. The
/// service is internal and may turn some accounts away, which says nothing
/// about the dashboard login, so the summary's error is the one that counts.
fn prefer_current_period(
    current_period: impl FnOnce() -> Result<UsageData, PollError>,
    summary: impl FnOnce() -> Result<UsageData, PollError>,
) -> Result<UsageData, PollError> {
    current_period().or_else(|error| {
        diagnose::log(format!(
            "Cursor GetCurrentPeriodUsage unavailable ({error:?}); trying usage-summary"
        ));
        summary()
    })
}

fn fetch_current_period(access_token: &str) -> Result<UsageData, PollError> {
    let response = match build_agent()?
        .post(CURRENT_PERIOD_URL)
        .set("Authorization", &format!("Bearer {access_token}"))
        .set("User-Agent", "Mozilla/5.0")
        .send_json(serde_json::json!({}))
    {
        Ok(response) => response,
        Err(error) => return Err(request_error(error, "Cursor GetCurrentPeriodUsage")),
    };

    // Undocumented and known to drift, so parse loosely and log the top-level
    // keys when the expected shape is missing.
    let value: serde_json::Value = response.into_json().map_err(|error| {
        diagnose::log_error("unable to parse Cursor GetCurrentPeriodUsage", error);
        PollError::RequestFailed
    })?;
    usage_from_current_period(&value).ok_or_else(|| {
        diagnose::log(format!(
            "Cursor GetCurrentPeriodUsage has no plan usage; keys: {:?}",
            value
                .as_object()
                .map(|object| object.keys().collect::<Vec<_>>())
        ));
        PollError::RequestFailed
    })
}

fn fetch_summary(cookie: &str) -> Result<UsageData, PollError> {
    let response = match build_agent()?
        .get(USAGE_SUMMARY_URL)
        .set("Cookie", &format!("WorkosCursorSessionToken={cookie}"))
        .set("User-Agent", "Mozilla/5.0")
        .call()
    {
        Ok(response) => response,
        Err(error) => return Err(request_error(error, "Cursor usage-summary endpoint")),
    };

    let response: UsageSummaryResponse = response.into_json().map_err(|error| {
        diagnose::log_error("unable to parse Cursor usage-summary response", error);
        PollError::RequestFailed
    })?;

    usage_from_summary(response).ok_or_else(|| {
        diagnose::log("Cursor usage-summary response missing plan usage");
        PollError::RequestFailed
    })
}

fn usage_from_current_period(value: &serde_json::Value) -> Option<UsageData> {
    if value.get("enabled").and_then(serde_json::Value::as_bool) == Some(false) {
        return None;
    }
    let plan = value
        .get("planUsage")
        .or_else(|| value.get("plan"))
        .or_else(|| value.pointer("/individualUsage/plan"))?;
    let plan: PlanUsage = serde_json::from_value(plan.clone()).ok()?;
    let start = epoch_millis(value.get("billingCycleStart"));
    let end = epoch_millis(value.get("billingCycleEnd"));
    usage_from_plan(
        plan,
        end.filter(|end| *end >= 0).map(|end| end / 1_000),
        period_label(start, end),
    )
}

fn usage_from_summary(response: UsageSummaryResponse) -> Option<UsageData> {
    let plan = response.individual_usage?.plan?;
    let reset = parse_iso8601(response.billing_cycle_end.as_deref());
    usage_from_plan(plan, reset, None)
}

/// Cursor bills two pools against one billing cycle, so both windows share a
/// reset instant: `session` carries Auto usage, `weekly` carries API usage.
/// The length of the cycle joins the labels when Cursor reports it.
fn usage_from_plan(
    plan: PlanUsage,
    reset: Option<i64>,
    period: Option<String>,
) -> Option<UsageData> {
    let auto = plan.auto_percent_used.or(plan.total_percent_used);
    if auto.is_none() && plan.api_percent_used.is_none() {
        return None;
    }
    let section = |percentage: Option<f64>| {
        percentage
            .map(|percentage| UsageSection::new(percentage, reset))
            .unwrap_or_default()
    };
    let label = |pool: &str| match &period {
        Some(period) => format!("{pool} {period}"),
        None => pool.to_string(),
    };
    Some(UsageData {
        session: section(auto),
        weekly: section(plan.api_percent_used),
        session_label: Some(label("Auto")),
        weekly_label: Some(label("API")),
        ..Default::default()
    })
}

/// Length of the billing cycle in whole units, e.g. `7d` or `5h`.
fn period_label(start_ms: Option<i64>, end_ms: Option<i64>) -> Option<String> {
    let seconds = end_ms?.checked_sub(start_ms?)? / 1_000;
    match seconds {
        86_400.. => Some(format!("{}d", seconds / 86_400)),
        3_600.. => Some(format!("{}h", seconds / 3_600)),
        60.. => Some(format!("{}m", seconds / 60)),
        _ => None,
    }
}

fn epoch_millis(value: Option<&serde_json::Value>) -> Option<i64> {
    match value? {
        serde_json::Value::Number(number) => number.as_i64(),
        serde_json::Value::String(text) => text.parse().ok(),
        _ => None,
    }
}

/// A percentage as a number or a string; anything else counts as unreported.
fn optional_number<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<f64>, D::Error> {
    let value = Option::<serde_json::Value>::deserialize(deserializer)?;
    Ok(value
        .and_then(|value| match value {
            serde_json::Value::Number(number) => number.as_f64(),
            serde_json::Value::String(text) => text.parse().ok(),
            _ => None,
        })
        .filter(|number| number.is_finite()))
}

pub(super) fn credential_watch_snapshot() -> Vec<String> {
    let environment = non_empty_environment(SESSION_TOKEN_ENV)
        .map(|value| secret_signature("environment", &value))
        .unwrap_or_else(|| "environment|missing".into());
    let mut snapshot = vec![environment];
    snapshot.extend(
        state_db_paths()
            .iter()
            .map(|path| super::file_watch_signature(path)),
    );
    snapshot
}

fn secret_signature(source: &str, value: &str) -> String {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    format!("{source}|present|{}|{:x}", value.len(), hasher.finish())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_the_user_id_from_a_jwt() {
        let jwt = "header.eyJzdWIiOiJhdXRoMHx1c2VyXzEyMyJ9.signature";
        assert_eq!(extract_user_id(jwt).as_deref(), Some("user_123"));
        assert_eq!(
            cookie_from_access_token(jwt).as_deref(),
            Some("user_123%3A%3Aheader.eyJzdWIiOiJhdXRoMHx1c2VyXzEyMyJ9.signature")
        );
    }

    #[test]
    fn rejects_malformed_base64_and_cookie_header_injection() {
        assert!(base64_url_decode("a").is_none());
        assert!(normalize_session_cookie("value\r\nInjected: yes").is_none());
    }

    #[test]
    fn already_encoded_session_cookies_are_passed_through() {
        assert_eq!(
            normalize_session_cookie("WorkosCursorSessionToken=user_1%3A%3Atoken").as_deref(),
            Some("user_1%3A%3Atoken")
        );
        assert_eq!(
            normalize_session_cookie("user_1::token").as_deref(),
            Some("user_1%3A%3Atoken")
        );
    }

    #[test]
    fn usage_maps_auto_and_api_percentages() {
        let response: UsageSummaryResponse = serde_json::from_str(
            r#"{
                "billingCycleEnd": "2026-08-25T19:27:24.000Z",
                "individualUsage": {
                    "plan": {
                        "autoPercentUsed": 12.5,
                        "apiPercentUsed": 3.0,
                        "totalPercentUsed": 10.0
                    }
                }
            }"#,
        )
        .unwrap();

        let data = usage_from_summary(response).unwrap();
        assert_eq!(data.session.percentage, 12.5);
        assert_eq!(data.weekly.percentage, 3.0);
        assert_eq!(data.session_label.as_deref(), Some("Auto"));
        assert_eq!(data.weekly_label.as_deref(), Some("API"));
        assert_eq!(data.session.resets_at, data.weekly.resets_at);
        assert!(data.session.resets_at.is_some());
    }

    fn current_period(json: &str) -> Option<UsageData> {
        usage_from_current_period(&serde_json::from_str(json).unwrap())
    }

    #[test]
    fn the_current_period_maps_plan_usage_and_names_the_cycle() {
        let data = current_period(include_str!("fixtures/cursor.json")).unwrap();
        assert_eq!(data.session.percentage, 7.08);
        assert_eq!(data.session.resets_at, Some(1_793_010_260));
        assert_eq!(data.session_label.as_deref(), Some("Auto 7d"));
        assert!(data.weekly.available);
        assert_eq!(data.weekly.percentage, 0.0);
        assert_eq!(data.weekly_label.as_deref(), Some("API 7d"));

        let data = current_period(
            r#"{"billingCycleStart": 0, "billingCycleEnd": 18000000,
                "planUsage": {"auto_percent_used": "12.5"}}"#,
        )
        .unwrap();
        assert_eq!(data.session.percentage, 12.5);
        assert_eq!(data.session_label.as_deref(), Some("Auto 5h"));
        assert!(!data.weekly.available, "an unreported pool is not 0%");
    }

    #[test]
    fn a_current_period_without_figures_leaves_it_to_the_summary() {
        for json in [
            r#"{"enabled": false, "planUsage": {"autoPercentUsed": 7}}"#,
            r#"{"enabled": true, "billingCycleEnd": "1793010260651"}"#,
            r#"{"planUsage": {"autoPercentUsed": null}}"#,
            r#"{"planUsage": {"autoPercentUsed": "NaN", "apiPercentUsed": "inf"}}"#,
            r#"{"planUsage": {"autoPercentUsed": "invalid", "apiPercentUsed": false}}"#,
            r#"{}"#,
        ] {
            assert!(current_period(json).is_none(), "{json}");
        }
        let total = current_period(
            r#"{"planUsage": {"autoPercentUsed": "NaN", "totalPercentUsed": "7.1"}}"#,
        )
        .unwrap();
        assert_eq!(total.session.percentage, 7.1);
    }

    #[test]
    fn the_summary_is_asked_only_when_the_current_period_fails() {
        let data = UsageData::default();
        assert_eq!(
            prefer_current_period(|| Ok(data.clone()), || panic!("unexpected fallback")),
            Ok(data.clone())
        );
        assert_eq!(
            prefer_current_period(|| Err(PollError::AuthRequired), || Ok(data.clone())),
            Ok(data)
        );
        assert_eq!(
            prefer_current_period(
                || Err(PollError::AuthRequired),
                || Err(PollError::RequestFailed)
            ),
            Err(PollError::RequestFailed)
        );
    }

    #[test]
    fn cycle_labels_use_the_largest_whole_unit() {
        let label = |seconds: i64| period_label(Some(1_000), Some(1_000 + seconds * 1_000));
        assert_eq!(label(30 * 86_400).as_deref(), Some("30d"));
        assert_eq!(label(5 * 3_600).as_deref(), Some("5h"));
        assert_eq!(label(45 * 60).as_deref(), Some("45m"));
        assert_eq!(label(0), None);
        assert_eq!(label(-86_400), None);
        assert_eq!(period_label(None, Some(1)), None);
        assert_eq!(period_label(Some(i64::MIN), Some(i64::MAX)), None);
    }

    #[test]
    fn the_environment_yields_a_bearer_token_from_every_form() {
        let jwt = "header.eyJzdWIiOiJhdXRoMHx1c2VyXzEyMyJ9.signature";
        let cookie = format!("user_123%3A%3A{jwt}");
        for value in [
            jwt.to_string(),
            cookie.clone(),
            format!("user_123::{jwt}"),
            format!("WorkosCursorSessionToken={cookie}"),
        ] {
            let auth = auth_from_environment(&value).unwrap();
            assert_eq!(auth.access_token, jwt);
            assert_eq!(auth.cookie, cookie);
        }
    }

    #[test]
    fn an_encrypted_login_is_named_rather_than_called_missing() {
        assert_eq!(
            auth_from_stored_token(format!("{SAFE_STORAGE_PREFIX}djEwAAEC")),
            Err(PollError::EncryptedCredentials)
        );
        let jwt = "header.eyJzdWIiOiJhdXRoMHx1c2VyXzEyMyJ9.signature";
        assert_eq!(
            auth_from_stored_token(jwt.into())
                .unwrap()
                .unwrap()
                .access_token,
            jwt
        );
    }

    #[test]
    fn plans_without_usage_are_not_a_summary() {
        let response: UsageSummaryResponse =
            serde_json::from_str(r#"{"individualUsage":{}}"#).unwrap();
        assert!(usage_from_summary(response).is_none());
    }
}
