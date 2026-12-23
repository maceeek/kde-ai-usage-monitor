# Providers

Each provider is read from whatever its own tooling already wrote to disk — the
monitor never asks you for a password and never stores one.

| Provider | Where credentials come from | Windows shown |
| --- | --- | --- |
| Claude Code | `~/.claude/.credentials.json`, or `$CLAUDE_CREDENTIALS_FILE`, or the desktop keyring | 5h session, 7d |
| Codex | `~/.codex/auth.json`, or `$CODEX_HOME/auth.json` | 5h, weekly |
| Cursor | Cursor's `state.vscdb`, or `$CURSOR_SESSION_TOKEN` | Auto %, API % (both reset at the billing cycle) |
| OpenCode | `$OPENCODE_GO_WORKSPACE_ID` + `$OPENCODE_GO_AUTH_COOKIE`, or `~/.config/opencode-go/config.json` | rolling, 7d or 30d |
| Antigravity | `~/.antigravity/auth.json`, `$ANTIGRAVITY_AUTH_FILE`, or the `gemini:antigravity` keyring entry | 5h, weekly |
| GitHub Copilot | `$COPILOT_GITHUB_TOKEN`, `$GH_TOKEN`, `$GITHUB_TOKEN`, the Copilot editor plugins' `~/.config/github-copilot/apps.json`, the GitHub CLI's `hosts.yml`, or `gh auth token` | 30d premium requests, plus metered chat/completions |

Alongside the headline windows the monitor passes through whatever else the
provider reports: Claude's per-model weekly caps and extra-usage spend, Codex's
monthly spend-control limit and credit balance, and the plan name.

A provider that answers `429 Too Many Requests` (or a 5xx with `Retry-After`)
is left alone until the time it asked for has passed — capped at an hour — and
shows its last known numbers in the meantime.

The keyring is read through `secret-tool` (libsecret) or `kwallet-query`
(KWallet), whichever is installed. A provider with no credentials reports
`no_credentials` and the widget says so rather than showing a zero.

**Antigravity is the least tested path.** Upstream reads its token from Windows
Credential Manager; the Linux equivalent is inferred, not verified against a
real install. If it does not work for you, run
`kde-ai-usage-monitor --providers antigravity --diagnose` and open an issue with
the log.
