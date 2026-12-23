//! OpenCode Go usage, from the console's JSON API.
//!
//! Ported from the upstream Windows monitor (`src/poller/opencode.rs`). The
//! endpoint, the cookie handling, and the "most constrained long window wins"
//! rule are upstream's; the config search path drops `%APPDATA%` for XDG
//! locations.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};

use serde::Deserialize;

use super::{
    build_agent, non_empty_environment, parse_iso8601, request_error, PollError, PollOptions,
};
use crate::diagnose;
use crate::models::{UsageData, UsageLimit, UsageSection};

const GO_STATUS_URL: &str = "https://opencode.ai/console/api/go/status";
const DASHBOARD_USER_AGENT: &str =
    "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/126.0 Safari/537.36";
const WORKSPACE_ID_ENV: &str = "OPENCODE_GO_WORKSPACE_ID";
const AUTH_COOKIE_ENV: &str = "OPENCODE_GO_AUTH_COOKIE";
const CONFIG_FILE_ENV: &str = "OPENCODE_GO_CONFIG_FILE";

#[derive(Deserialize)]
struct DashboardConfig {
    #[serde(alias = "workspaceId", alias = "workspaceID")]
    workspace_id: String,
    #[serde(alias = "authCookie", alias = "cookie")]
    auth_cookie: String,
}

struct DashboardCredentials {
    workspace_id: String,
    auth_cookie: String,
    source: String,
}

#[derive(Clone, Debug, PartialEq)]
struct UsageWindow {
    usage_percent: f64,
    resets_at: Option<i64>,
}

#[derive(Debug, Default, PartialEq)]
struct DashboardUsage {
    rolling: Option<UsageWindow>,
    weekly: Option<UsageWindow>,
    monthly: Option<UsageWindow>,
}

// The console sends microcent amounts as strings (JavaScript BigInts).
#[derive(Deserialize)]
struct GoStatus {
    access: Option<GoAccess>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GoAccess {
    ends_at: String,
    meters: GoMeters,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GoMeters {
    five_hour: GoMeter,
    week: GoMeter,
    month: GoMeter,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GoMeter {
    limit_micro_cents: String,
    used_micro_cents: String,
    /// Missing for the month, which ends with the subscription period, and for
    /// a rolling window nobody has used yet.
    resets_at: Option<String>,
}

pub fn poll(_options: PollOptions) -> Result<UsageData, PollError> {
    let credentials = read_credentials().ok_or_else(|| {
        diagnose::log("OpenCode poll failed: no dashboard credentials found");
        PollError::NoCredentials
    })?;

    let usage = fetch_usage(&credentials).inspect_err(|error| {
        diagnose::log(format!(
            "OpenCode dashboard poll failed via {}: {error:?}",
            credentials.source
        ));
    })?;

    Ok(usage_from_dashboard(&usage))
}

fn usage_from_dashboard(usage: &DashboardUsage) -> UsageData {
    let (weekly, weekly_label) = select_long_window(usage);
    // Whichever long window the panel does not show still belongs in the popup.
    let showing_monthly = weekly_label.as_deref() == Some("30d");
    let monthly = usage
        .monthly
        .as_ref()
        .filter(|_| !showing_monthly)
        .map(section_from_window);
    let limits = usage
        .weekly
        .as_ref()
        .filter(|_| showing_monthly)
        .map(|window| UsageLimit {
            key: "weekly".into(),
            label: "Weekly 7d".into(),
            active: false,
            usage: section_from_window(window),
        })
        .into_iter()
        .collect();
    UsageData {
        session: usage
            .rolling
            .as_ref()
            .map(section_from_window)
            .unwrap_or_default(),
        weekly,
        weekly_label,
        monthly,
        limits,
        ..Default::default()
    }
}

/// The console reports both a weekly and a monthly allowance; whichever is
/// further consumed is the one that will actually stop the user, so that is the
/// one the widget shows.
fn select_long_window(usage: &DashboardUsage) -> (UsageSection, Option<String>) {
    match (&usage.weekly, &usage.monthly) {
        (Some(weekly), Some(monthly)) if monthly.usage_percent > weekly.usage_percent => {
            (section_from_window(monthly), Some("30d".to_string()))
        }
        (Some(weekly), _) => (section_from_window(weekly), Some("7d".to_string())),
        (None, Some(monthly)) => (section_from_window(monthly), Some("30d".to_string())),
        (None, None) => (UsageSection::default(), None),
    }
}

fn section_from_window(window: &UsageWindow) -> UsageSection {
    UsageSection::new(window.usage_percent, window.resets_at)
}

fn read_credentials() -> Option<DashboardCredentials> {
    if let (Some(workspace_id), Some(auth_cookie)) = (
        non_empty_environment(WORKSPACE_ID_ENV),
        non_empty_environment(AUTH_COOKIE_ENV),
    ) {
        if valid_workspace_id(&workspace_id) && valid_cookie(&auth_cookie) {
            return Some(DashboardCredentials {
                workspace_id,
                auth_cookie,
                source: "environment".to_string(),
            });
        }
    }

    config_paths()
        .into_iter()
        .find_map(|path| read_config(&path))
}

fn read_config(path: &Path) -> Option<DashboardCredentials> {
    let content = std::fs::read_to_string(path).ok()?;
    let config: DashboardConfig = serde_json::from_str(&content).ok()?;
    let workspace_id = config.workspace_id.trim().to_string();
    let auth_cookie = config.auth_cookie.trim().to_string();
    if !valid_workspace_id(&workspace_id) || !valid_cookie(&auth_cookie) {
        return None;
    }
    Some(DashboardCredentials {
        workspace_id,
        auth_cookie,
        source: path.display().to_string(),
    })
}

fn fetch_usage(credentials: &DashboardCredentials) -> Result<DashboardUsage, PollError> {
    let cookie = cookie_header(&credentials.auth_cookie);
    let response = match build_agent()?
        .get(GO_STATUS_URL)
        .set("Accept", "application/json")
        .set("x-org-id", &credentials.workspace_id)
        .set("Cookie", &cookie)
        .set("User-Agent", DASHBOARD_USER_AGENT)
        .call()
    {
        Ok(response) => response,
        Err(error) => {
            diagnose::log(format!(
                "OpenCode Go console was sent the cookies {}",
                cookie_names(&cookie)
            ));
            return Err(request_error(error, "OpenCode Go console"));
        }
    };

    let status = response.into_json::<Option<GoStatus>>().map_err(|error| {
        diagnose::log_error("unable to parse OpenCode Go status", error);
        PollError::RequestFailed
    })?;
    usage_from_status(status).ok_or(PollError::RequestFailed)
}

/// A complete Cookie header is sent as it is. A bare value gets its name back:
/// console sessions are `st_` tokens, anything else is a legacy `auth` cookie,
/// which may contain `=` padding.
fn cookie_header(value: &str) -> String {
    let is_header = value.split(';').any(|part| {
        let part = part.trim_start();
        part.starts_with("auth=") || part.starts_with("__Host-console_session=")
    });
    if is_header {
        value.to_string()
    } else if value.starts_with("st_") {
        format!("__Host-console_session={value}")
    } else {
        format!("auth={value}")
    }
}

/// The cookie names in a Cookie header, without their values, for diagnostics.
fn cookie_names(cookie: &str) -> String {
    cookie
        .split(';')
        .filter_map(|part| part.split_once('=').map(|(name, _)| name.trim()))
        .filter(|name| !name.is_empty())
        .collect::<Vec<_>>()
        .join(", ")
}

fn usage_from_status(status: Option<GoStatus>) -> Option<DashboardUsage> {
    let Some(access) = status.and_then(|status| status.access) else {
        diagnose::log("OpenCode Go status has no active subscription");
        return None;
    };
    let window = |meter: &GoMeter, resets_at: Option<&str>| {
        let window = window_from_meter(meter, resets_at);
        if window.is_none() {
            diagnose::log("OpenCode Go status has an invalid amount or reset time");
        }
        window
    };
    let meters = &access.meters;
    Some(DashboardUsage {
        rolling: Some(window(
            &meters.five_hour,
            meters.five_hour.resets_at.as_deref(),
        )?),
        weekly: Some(window(&meters.week, meters.week.resets_at.as_deref())?),
        monthly: Some(window(&meters.month, Some(&access.ends_at))?),
    })
}

fn window_from_meter(meter: &GoMeter, resets_at: Option<&str>) -> Option<UsageWindow> {
    let limit: u128 = meter.limit_micro_cents.parse().ok()?;
    let used: u128 = meter.used_micro_cents.parse().ok()?;
    let resets_at = match resets_at {
        Some(value) => Some(parse_iso8601(Some(value))?),
        None => None,
    };
    Some(UsageWindow {
        usage_percent: if limit == 0 {
            0.0
        } else {
            used as f64 / limit as f64 * 100.0
        },
        resets_at,
    })
}

fn config_paths() -> Vec<PathBuf> {
    let mut paths = Vec::new();
    if let Some(path) = non_empty_environment(CONFIG_FILE_ENV).map(PathBuf::from) {
        paths.push(path);
    }
    if let Some(config) = dirs::config_dir() {
        paths.push(config.join("opencode-go").join("config.json"));
        paths.push(config.join("opencode-bar").join("opencode-go.json"));
        paths.push(config.join("opencode-quota").join("opencode-go.json"));
    }
    paths
}

/// Neither value may smuggle a newline into the request: the cookie is
/// concatenated into one header and the workspace id into another.
fn valid_workspace_id(value: &str) -> bool {
    !value.is_empty()
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
}

fn valid_cookie(value: &str) -> bool {
    !value.is_empty() && !value.bytes().any(|byte| matches!(byte, b'\r' | b'\n'))
}

pub(super) fn credential_watch_snapshot() -> Vec<String> {
    let mut parts = match read_credentials() {
        Some(credentials) => {
            let mut hasher = DefaultHasher::new();
            credentials.workspace_id.hash(&mut hasher);
            credentials.auth_cookie.hash(&mut hasher);
            vec![format!(
                "dashboard|present|{:x}|{}",
                hasher.finish(),
                credentials.source
            )]
        }
        None => vec!["dashboard|missing".to_string()],
    };
    parts.extend(
        config_paths()
            .iter()
            .map(|path| super::file_watch_signature(path)),
    );
    parts
}

#[cfg(test)]
mod tests {
    use super::*;

    const STATUS: &str = include_str!("fixtures/opencode.json");

    fn status(json: &str) -> Option<UsageData> {
        usage_from_status(serde_json::from_str(json).unwrap())
            .map(|usage| usage_from_dashboard(&usage))
    }

    #[test]
    fn the_console_status_maps_amounts_and_resets() {
        let data = status(STATUS).unwrap();
        assert_eq!(data.session.percentage, 12.5);
        assert_eq!(
            data.session.resets_at,
            parse_iso8601(Some("2026-09-17T05:00:00Z"))
        );
        // The month (60%) is further along than the week (45%), so it is the
        // long window, and the week moves to the other limits.
        assert_eq!(data.weekly.percentage, 60.0);
        assert_eq!(data.weekly_label.as_deref(), Some("30d"));
        assert_eq!(
            data.weekly.resets_at,
            parse_iso8601(Some("2026-10-01T00:00:00Z"))
        );
        assert!(data.monthly.is_none());
        assert_eq!(data.limits[0].label, "Weekly 7d");
        assert_eq!(data.limits[0].usage.percentage, 45.0);

        let week_first = status(&STATUS.replace("\"12000000000\"", "\"0\"")).unwrap();
        assert_eq!(week_first.weekly_label.as_deref(), Some("7d"));
        assert_eq!(week_first.monthly.unwrap().percentage, 0.0);
        assert!(week_first.limits.is_empty());
    }

    #[test]
    fn an_unused_rolling_window_has_no_reset() {
        let data = status(
            &STATUS
                .replace("\"250000000\"", "\"0\"")
                .replace("\"2026-09-17T05:00:00.000Z\"", "null"),
        )
        .unwrap();
        assert!(data.session.available);
        assert_eq!(data.session.percentage, 0.0);
        assert_eq!(data.session.resets_at, None);
    }

    #[test]
    fn missing_subscriptions_and_bad_amounts_are_not_usage() {
        assert!(status("null").is_none());
        assert!(status(r#"{"access": null}"#).is_none());
        assert!(status(&STATUS.replace("\"250000000\"", "\"-1\"")).is_none());
        assert!(status(&STATUS.replace("2026-09-21T00:00:00.000Z", "soon")).is_none());
    }

    #[test]
    fn cookies_get_the_name_the_console_expects() {
        for (value, expected) in [
            ("token==", "auth=token=="),
            ("st_0123-ef", "__Host-console_session=st_0123-ef"),
            ("auth=a; theme=dark", "auth=a; theme=dark"),
            ("__Host-console_session=a==", "__Host-console_session=a=="),
        ] {
            assert_eq!(cookie_header(value), expected);
        }
        assert_eq!(
            cookie_names("auth=; __Host-console_session=st_secret; theme=dark"),
            "auth, __Host-console_session, theme"
        );
    }

    #[test]
    fn dashboard_identifiers_and_cookie_headers_reject_request_injection() {
        assert!(valid_workspace_id("wrk_01-test"));
        assert!(!valid_workspace_id("../other"));
        assert!(valid_cookie("auth=abc; theme=dark"));
        assert!(!valid_cookie("auth=abc\r\nX-Test: injected"));
    }
}
