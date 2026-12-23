# Providers

Each provider is read from whatever its own tooling already wrote to disk — the
monitor never asks you for a password and never stores one.

| Provider | Where credentials come from | Windows shown |
| --- | --- | --- |
| Claude Code | `~/.claude/.credentials.json`, or `$CLAUDE_CREDENTIALS_FILE`, or the desktop keyring | 5h session, 7d |
| Codex | `~/.codex/auth.json`, or `$CODEX_HOME/auth.json` | 5h, weekly |
| Cursor | Cursor's `state.vscdb`, or `$CURSOR_SESSION_TOKEN` | Auto %, API % (both reset with the billing cycle) |
| OpenCode | `$OPENCODE_GO_WORKSPACE_ID` + `$OPENCODE_GO_AUTH_COOKIE`, or `~/.config/opencode-go/config.json` | 5h, 7d or 30d |
| Antigravity | `~/.antigravity/auth.json`, `$ANTIGRAVITY_AUTH_FILE`, or the `gemini:antigravity` keyring entry | 5h, weekly for Gemini |
| GitHub Copilot | `$COPILOT_GITHUB_TOKEN`, `$GH_TOKEN`, `$GITHUB_TOKEN`, the Copilot editor plugins' `~/.config/github-copilot/apps.json`, the GitHub CLI's `hosts.yml`, or `gh auth token` | 30d premium requests, plus metered chat/completions |
| Mistral Vibe | `$MISTRAL_API_KEY`, `~/.vibe/.env` (or `$VIBE_HOME/.env`), or the keyring entry Vibe writes | 30d Vibe budget |

Alongside the headline windows the monitor passes through whatever else the
provider reports: Claude's per-model weekly caps (Fable, Opus, …) and
extra-usage spend, Antigravity's separate allowances for Claude and GPT models
and for Gemini 4 Argon, Codex's monthly spend-control limit and credit balance,
and the plan name.

A provider that answers `429 Too Many Requests` (or a 5xx with `Retry-After`)
is left alone until the time it asked for has passed — a minute if it named
none, 15 minutes at most — and shows its last known numbers in the meantime.
Refreshing the widget by hand asks sooner, but at most once a minute.

The keyring is read through `secret-tool` (libsecret) or `kwallet-query`
(KWallet), whichever is installed. A provider with no credentials reports
`no_credentials` and the widget says so rather than showing a zero.

## OpenCode

Usage comes from OpenCode's console, which needs the session cookie of a signed-in
browser. Copy the value of the `__Host-console_session` cookie (it starts with
`st_`) or of the older `auth` cookie from opencode.ai, and the workspace id
(`wrk_…`) from the address bar:

```json
{ "workspace_id": "wrk_…", "auth_cookie": "st_…" }
```

A whole `Cookie` header works too.

## Cursor

Newer Cursor builds can encrypt the login in `state.vscdb` with a key from the
wallet. The monitor recognises such a login but does not decrypt it. Set
`CURSOR_SESSION_TOKEN` to the value of the `WorkosCursorSessionToken` cookie from
cursor.com instead; the widget sees it when Plasma was started with it, for
example from `~/.config/plasma-workspace/env/`.

## Mistral Vibe

The monitor needs Vibe's API key. If Mistral turns the key down, its role in the
workspace may not be allowed to read usage; the next place in the table is tried
then. Vibe's browser sign-in, which stores no API key, is not supported.

## Antigravity

**Antigravity is the least tested path.** Upstream reads its token from Windows
Credential Manager; the Linux equivalent is inferred, not verified against a
real install. If it does not work for you, run
`kde-ai-usage-monitor --providers antigravity --diagnose` and open an issue with
the log.
