# Agent Ledger

A tiny Windows app that shows where your AI coding agents spent their tokens: sessions per folder, tokens per day, what it would have cost at API list prices, and how much disk the logs take. You can also clear out old sessions.

- **Small.** A single 2.6 MB exe that uses about 4 MB of private memory while open.
- **Quiet.** No service, no tray icon, no startup entry. It reads your logs only when you open it or press F5.
- **Local.** It reads files on your disk and nothing else. No account and no network calls.

## Install

Download `AgentLedger-Setup-<version>.exe` and run it. It installs for your user only (no admin rights):

- the app goes to `%LOCALAPPDATA%\Programs\AgentLedger`
- you get a Start Menu shortcut, and a desktop shortcut if you tick the box
- you can remove it from **Settings > Apps**, or run `agent-ledger.exe --uninstall`

Running setup again updates in place. `AgentLedger-Setup-<version>.exe /S` installs silently.

Prefer no installer? `agent-ledger-<version>-portable.exe` runs from anywhere.

The files aren't code-signed yet, so SmartScreen may warn the first time. Choose **More info > Run anyway**, or check the file against `SHA256SUMS.txt`.

## What it reads

| Agent | Where | Tokens | Cost | Can delete |
|---|---|---|---|---|
| Claude Code (CLI, desktop, IDE, T3 Code) | `~/.claude/projects/**.jsonl` | yes | list price | yes, Recycle Bin |
| Codex (CLI, IDE, T3 Code) | `~/.codex/sessions`, `archived_sessions`, including `.jsonl.zst` | yes | list price | yes, Recycle Bin |
| Antigravity (app) | `~/.gemini/antigravity/conversations/*.db` | yes | list price | yes, Recycle Bin |
| Antigravity CLI | `~/.gemini/antigravity-cli/conversations/*.db`, and T3 Code's own Antigravity home in `~/.t3/userdata/providers/antigravity` | yes | list price | yes, Recycle Bin |
| Gemini CLI | `~/.gemini/tmp/*/chats` | yes | list price | yes, Recycle Bin |
| OpenCode | `~/.local/share/opencode/opencode.db` | yes | reported by OpenCode | yes, through `opencode session delete` |

Agents with no sessions in the selected range are hidden from the sidebar.

Token counting matches Claude Code's own accounting: each message is counted once per message and request id, keeping the largest value seen for each token kind, and advisor calls are added on their own model. Antigravity stores usage as protobuf in each conversation's database (`steps` and `gen_metadata`); the same call appears in both, so it is counted once by its ids.

Wrappers such as T3 Code show up under **Clients**, so you can filter by the app that started a session as well as by the agent behind it.

Chats on claude.ai and in the ChatGPT apps live in the cloud and leave no token logs on disk, so they can't be counted here.

The scanner never opens credential files (`auth.json`, `.credentials.json`, OAuth tables).

## Features

- Time ranges: 1, 2, 3 and 6 months, 1 year, all time, or custom dates
- Totals per agent and per client
- A token breakdown: input, cache read (cached input), cache write, output and reasoning (part of output); hover any token count for the same split
- Readable model names (`claude-opus-5-5` shows as Claude Opus 5.5; the raw id is in the tooltip)
- API value next to every token count, using:
  1. your overrides in `%LOCALAPPDATA%\AgentLedger\prices.json`
  2. Anthropic's published Claude prices, including 5-minute and 1-hour cache writes
  3. the LiteLLM price list, if T3 Code has cached it
  4. built-in fallbacks for common OpenAI and Gemini models
- A chart with three views: tokens per day by agent, by token type, or a running total ("Progress"); long ranges group days into larger bars
- Folders, Sessions and Models tables, each sortable, plus search
- Session titles: your own rename, the agent's summary, or your first prompt
- Folder menu:
  - select all
  - delete all
  - delete sessions older than 30 days
  - delete sessions with no tokens
  - open in Explorer
  - copy path
- Deleting moves files to the **Recycle Bin**. Sessions written in the last 10 minutes are marked **Live** and kept.
  - Antigravity: the conversation files go to the Recycle Bin and the row is removed from Antigravity's list. Close Antigravity first.
  - OpenCode: deleted by OpenCode itself (`opencode session delete`), which can't be undone.
- Themes: Midnight and Graphite (dark), Light and Sand, with six accent colours or any custom colour. The sun/moon button switches between light and dark.
- **Restart as administrator** (gear menu) relaunches through the UAC prompt, for session files another account or an elevated agent wrote
- Text is drawn with DirectWrite (ClearType, gamma-correct) in Segoe UI Variable on Windows 11, Segoe UI on Windows 10
- **Export image** opens a dialog for the card's date range (current view, 7/30/90 days, 1 year, all time), which agents appear, and whether cost and top models show. It saves a 2400×1260 PNG (2× of 1200×630) and copies it to the clipboard. The choices are remembered.
- Scrolling eases instead of jumping. Rendered labels are cached and each frame is shown in one copy, so the window stays smooth while scrolling and hovering.
- Command line:
  - `agent-ledger --json --range 6m` prints a JSON summary
  - `agent-ledger --card usage.png` saves the card without opening the window (`--no-cost`, `--no-models` leave those off)

### Keyboard

| Key | Action |
|---|---|
| F5 | Rescan |
| Ctrl+F | Search |
| Ctrl+E | Export image |
| Delete | Delete the selected sessions (asks first) |
| Esc | Clear selection, close menu |
| PgUp / PgDn / Home / End | Scroll |

## Price overrides

Prices are in US dollars per million tokens. Keys match by prefix after normalising, so `claude-opus-5-5` also covers dated or `[1m]` variants.

```json
{
  "my-local-model": { "input": 0, "output": 0 },
  "gpt-6.2-sol": { "input": 1.25, "output": 10, "cache_read": 0.125 }
}
```

`cache_read` defaults to 10% of input; cache writes default to 1.25× input (2× for 1-hour writes).

These are estimates of what the same tokens would cost on the public API. They are not your bill: subscriptions, batch discounts, regional pricing and long-context tiers are ignored.

## Build

Needs Rust 1.82 or newer with the MSVC toolchain.

```
cargo build --release
target\release\agent-ledger.exe
```

The release profile uses LTO, a single codegen unit, `panic = "abort"` and stripped symbols.

To build the installer and portable exe into `dist\` with checksums:

```
powershell -ExecutionPolicy Bypass -File scripts\package.ps1
```

The installer (`installer/`) embeds the release build of the app, so the app has to be built first; the script does this. The icon resource is drawn by `src/icon.rs` and written by the build script, so no resource compiler is needed.

## How it stays small

- **No UI framework.** The window is raw Win32. A small software canvas draws anti-aliased shapes into a 96-pixel-tall strip and blits it strip by strip, so the back buffer is about half a megabyte at any window size. Text and icons come from GDI with ClearType, using Segoe UI and Segoe MDL2 Assets.
- **Parsing.** Log files are parsed in parallel once. Results are cached in `%LOCALAPPDATA%\AgentLedger\cache.json`, keyed by file size and modification time, so later opens take tens of milliseconds.
- **Prices.** Only entries for models you have actually used are kept from the LiteLLM list.
- **Export.** The PNG is encoded row by row as it is drawn.

## Files it writes

All under `%LOCALAPPDATA%\AgentLedger`:

- `cache.json`: parsed session summaries; safe to delete
- `settings.json`: last range, tab and sort
- `prices.json`: only if you create it

## License

MIT
