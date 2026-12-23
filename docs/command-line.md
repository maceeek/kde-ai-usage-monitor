# Command line

The widget gets its numbers from the `kde-ai-usage-monitor` command, which you
can also use on its own.

```console
$ kde-ai-usage-monitor --format text
Claude Code     5h   12% (resets in 3h 40m)   7d   58% (resets in 4d 2h)
                Opus 7d   20% (resets in 4d 2h)
                Sonnet 7d   41% (resets in 4d 2h)
Codex           5h    0% (resets in 5h)   7d  3.0% (resets in 6d 1h)
GitHub Copilot  30d   25% (resets in 19d 9h)
```

## Options

```
-f, --format <json|text>  Output format (default: json)
-p, --providers <LIST>    Providers to poll, e.g. claude,codex
-w, --watch               Keep polling, one JSON document per line
-i, --interval <SECONDS>  Seconds between polls in --watch mode
    --refresh-tokens      Let a provider's CLI refresh an expired token
    --manual              Ask again sooner a provider that is rate limiting
    --no-cache            Ignore and do not update the last-known cache
    --list-providers      List the providers this build knows about
    --config              Print the config file path and its contents
    --save-config         Write the effective settings to the config file
    --diagnose            Log what the poller is doing to stderr and a file
    --diagnose-append     As --diagnose, but add to the log file
```

## Files

Settings live in `~/.config/kde-ai-usage-monitor/config.json` and last-known
usage in `~/.cache/kde-ai-usage-monitor/usage.json`. `--diagnose` also writes
its log to `~/.local/state/kde-ai-usage-monitor/diagnose.log`.

The applet keeps its own copy of the provider list in its Plasma configuration
and passes it on the command line, so the two never fight over the file.

## Watching

`--watch` re-polls early when a credentials file changes, so a new login shows
up straight away instead of at the end of the interval. The widget does not use
`--watch`; it runs the command on its own timer.

## Refreshing expired tokens

`--refresh-tokens` is off by default. When on, an expired token makes the
monitor run the provider's own CLI (`claude -p .`, `codex exec .`) to refresh
it — which starts a process you did not ask for, from a panel widget. Turn it on
only if usage stops updating after a token expires.

## Rate limits

A provider that is rate limiting is not asked again before the time it named.
`--manual`, which the widget passes when you refresh it yourself, shortens that
to once a minute.

## JSON format

The applet and the backend agree on this document, versioned by `schema`:

```json
{
  "schema": 1,
  "version": "0.3.0",
  "generated_at": 1787167371,
  "summary": {
    "provider": "claude", "name": "Claude Code", "label": "7d",
    "percentage": 58.0, "text": "58%"
  },
  "providers": [
    {
      "id": "claude", "name": "Claude Code", "plan": "max",
      "state": "ok", "ok": true, "stale": false, "past_reset": false,
      "polled_at": 1787167371,
      "session": {
        "label": "5h", "percentage": 12.0, "text": "12%",
        "resets_at": 1787180571, "resets_in": 13200, "resets_in_text": "3h 40m"
      },
      "weekly": { "label": "7d", "percentage": 58.0, "text": "58%" },
      "limits": [
        { "key": "seven_day_opus", "label": "Opus 7d", "percentage": 20.0, "text": "20%" }
      ],
      "credits": {
        "used": 12.5, "limit": 50.0, "remaining": 37.5,
        "percentage": 25.0, "text": "$12.50 of $50.00"
      }
    }
  ]
}
```

- `state` is `ok` or one of `no_credentials`, `auth_required`, `token_expired`,
  `request_failed`, `rate_limited`; a failure also carries a human-readable
  `message`, and `rate_limited` a `retry_at` (Unix seconds) when known.
- `stale: true` means the poll failed and these are cached numbers.
- `session`, `weekly` and `monthly` are each present only when the provider
  reported that window — Copilot and Mistral Vibe have no `session`, and
  `monthly` appears only alongside a weekly window (Codex spend-control limits,
  OpenCode). A provider may report `limits` alone.
- `limits` lists secondary quotas (`active: true` marks the one holding usage
  back), `credits` paid usage past the plan, `plan` the subscription name. All
  three are omitted when the provider has nothing to say.
- `summary` is the headline window closest to running out across every
  provider that answered — what the panel shows when it has room for one
  number. Secondary `limits` never count towards it.

Exit code is `1` when no provider answered (the JSON is still printed), `2` for
a bad argument, `0` otherwise.
