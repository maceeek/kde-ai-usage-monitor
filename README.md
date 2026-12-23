# AI Usage Monitor for KDE

A KDE Plasma panel widget that shows how much of your AI coding limits is used
up and when they reset, for Claude Code, Codex, GitHub Copilot, Cursor,
OpenCode, Antigravity and Mistral Vibe. It is a Linux port of
[Claude Code Usage Monitor](https://github.com/CodeZeno/Claude-Code-Usage-Monitor),
a Windows widget by Craig Constable.

Compared with Claude Code Usage Monitor, it adds:

- A Plasma 6 panel widget instead of a Windows one
- A command that also works on its own, in a terminal or a script, with text or JSON output
- Logins found where Linux tools keep them, including KWallet and the Secret Service
- A separate status for every service, instead of one error for all of them

It never asks for a password. Grok Build and several accounts per service are
not ported yet.

## Installation

Works on any distribution with Plasma 6.

```bash
curl -fsSL https://raw.githubusercontent.com/maceeek/kde-ai-usage-monitor/main/packaging/install.sh | bash
```

Run the same command again to update. On Arch and CachyOS it installs a pacman
package; elsewhere it builds into `~/.local` and needs Git and Rust 1.87 or newer.

Other ways to install: [docs/installation.md](https://github.com/maceeek/kde-ai-usage-monitor/blob/main/docs/installation.md).

## Usage

1. Right-click your panel, choose **Add Widgets…** and search for **AI Usage**.
   If it is not there, restart Plasma with
   `kquitapp6 plasmashell && kstart plasmashell`.
2. Open the widget's settings and tick the providers you use. Only Claude Code is
   on by default.

The same numbers in a terminal:

```console
$ kde-ai-usage-monitor --format text --providers claude,codex
Claude Code     5h   12% (resets in 3h 40m)   7d   58% (resets in 4d 2h)
Codex           5h    0% (resets in 5h)   7d  3.0% (resets in 6d 1h)
```

## Documentation

- [Installation](https://github.com/maceeek/kde-ai-usage-monitor/blob/main/docs/installation.md): paru, building by hand, uninstalling
- [Widget](https://github.com/maceeek/kde-ai-usage-monitor/blob/main/docs/widget.md): what the panel, tooltip and popup show
- [Providers](https://github.com/maceeek/kde-ai-usage-monitor/blob/main/docs/providers.md): where each login is read from, and which limits are shown
- [Command line](https://github.com/maceeek/kde-ai-usage-monitor/blob/main/docs/command-line.md): options, files and the JSON format
- [Development](https://github.com/maceeek/kde-ai-usage-monitor/blob/main/docs/development.md): structure, tests, releases and changes from upstream

## License

MIT, like upstream; see [LICENSE](LICENSE). The code that reads the limits comes
from Claude Code Usage Monitor by Craig Constable / Code Zeno Pty Ltd. The port
was written by an AI agent (Claude); [NOTICE](NOTICE) lists what comes from where.
