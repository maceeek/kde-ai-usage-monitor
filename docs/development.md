# Development

## How it is put together

Two pieces, talking over stdout:

| Piece | What it does |
| --- | --- |
| `kde-ai-usage-monitor` (Rust) | Finds each provider's credentials, calls its usage API, prints one JSON document |
| Plasma 6 applet (QML) | Runs that binary on a timer and draws the result |

Splitting them keeps OAuth, TLS, and SQLite out of QML, and means the backend is
useful on its own — in a script, a status bar, or a terminal.

They agree on a [JSON document](command-line.md#json-format).

## Building and testing

```bash
cargo test                          # no network access needed
cargo clippy --all-targets -- -D warnings
cargo fmt --all
python3 scripts/check-plasmoid.py   # static checks on the applet package
python3 scripts/check-version.py    # version agrees across the three files
```

The Cursor tests read a real SQLite file from `tests/fixtures/`, so they need
`libsqlite3.so.0`; they say so and skip if it is missing.

`check-plasmoid.py` is what stands in for a QML test harness: it verifies that
every `cfg_*` binding in a config page has a matching entry in `config/main.xml`
(Plasma ignores the ones it cannot match, so a typo means a setting that never
saves), that config categories point at files that exist, that the metadata is
well-formed, and that brackets balance. It needs no Qt, which is why CI can run
it. To see the applet itself, with the command on `PATH`:

```bash
plasmoidviewer -a plasmoid/package   # from plasma-sdk
```

`src/poller/fixtures/` holds upstream's redacted responses, so a sync with
upstream shows whether the port still reads what upstream reads.

## Releasing

A release is a version bump merged to `main`:

1. Set the new version in `Cargo.toml`, `plasmoid/package/metadata.json`, and
   `pkgver` in `packaging/arch/kde-ai-usage-monitor/PKGBUILD` (reset `pkgrel`
   to 1), and run `cargo build` so `Cargo.lock` follows.
   `python3 scripts/check-version.py` checks they agree; CI runs it too.
2. Merge to `main`. The release workflow sees a version with no `v<version>`
   tag yet, runs the tests, tags the commit, and publishes the tarball.
3. paru users get it on their next `paru -Syu`.

## What changed from upstream

Upstream is
[CodeZeno/Claude-Code-Usage-Monitor](https://github.com/CodeZeno/Claude-Code-Usage-Monitor).
[NOTICE](../NOTICE) lists which files come from it.

**Kept:** the usage endpoints, OAuth beta headers, rate-limit header handling,
quota-summary selection, and credential file formats for all seven providers —
brought up to date with upstream v2.27.1: the current Haiku
alias for Claude's header probe, no Messages-API fallback while the usage
endpoint is rate limited, Claude's per-model limits and extra-usage spend,
Codex windows placed by length plus its monthly spend-control limit and
credits, `Retry-After` back-offs that a manual refresh may cut short, stricter
timestamp validation, OpenCode's console API, Cursor's current-period endpoint,
Antigravity's separate quota pools, and the GitHub Copilot and Mistral Vibe
providers.

**Rewritten:** credential discovery (Linux paths, libsecret/KWallet instead of
Windows Credential Manager, no WSL probing); SQLite access (`dlopen` on
`libsqlite3.so.0` instead of `winsqlite3.dll`); and the result shape — upstream
collapses a poll into a single error, while this one reports every provider
separately so a widget can draw one row each. Antigravity's Claude and Gemini 4
Argon pools are listed under the other limits instead of being a display option.

**Dropped:** the Win32 window, theme engine, theme studio, tray icon, updater,
and localisation layer — Plasma provides all of that. Also dropped is upstream's
Claude-desktop token cache, which is DPAPI-encrypted and Windows-only; sign in
with the Claude Code CLI instead. Newer Cursor builds encrypt their login the
same way; that is [recognised but not decrypted](providers.md#cursor).

**Not yet ported:** Grok Build, multiple accounts per provider, and
Antigravity's OAuth refresh (it reads client credentials out of the Windows
install).
