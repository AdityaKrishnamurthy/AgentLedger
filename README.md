# Agent Ledger

**A tiny, local-only Windows app for tracking AI coding agent sessions, tokens, disk usage, and estimated API cost.**

- **Small & Fast** — A ~3 MB native Win32 executable with ~4 MB private memory usage while open.
- **Quiet** — No background service, no tray icon, and no startup entry. Scans local logs only when opened or on `F5`.
- **Private & Local** — Reads files on your disk only. No account, no telemetry, and no network requests. Never opens credential files (`auth.json`, `.credentials.json`, OAuth tables).

---

## Install

Download from [Releases](https://github.com/AdityaKrishnamurthy/AgentLedger/releases):

- **Installer (`AgentLedger-Setup-1.0.0.exe`)** — Installs per-user under `%LOCALAPPDATA%\Programs\AgentLedger` (no admin rights needed), creates a Start Menu shortcut (and optional desktop shortcut), and registers in **Settings > Apps**.
  - Re-running setup updates in place.
  - Silent install: `AgentLedger-Setup-1.0.0.exe /S`
  - Uninstall: **Settings > Apps** or `agent-ledger.exe --uninstall`
- **Portable (`agent-ledger-1.0.0-portable.exe`)** — Runs directly from any folder.

> **Note:** Binaries are not code-signed yet, so Windows SmartScreen may warn on first launch. Choose **More info > Run anyway**, or verify against `SHA256SUMS.txt`.

---

## Supported Agents

| Agent | Log Location | Tokens | Cost | Delete Support |
|---|---|---|---|---|
| **Claude Code** (CLI, desktop, IDE, T3 Code) | `~/.claude/projects/**.jsonl` | Yes | List price | Recycle Bin |
| **Codex** (CLI, IDE, T3 Code) | `~/.codex/sessions`, `archived_sessions` (incl. `.jsonl.zst`) | Yes | List price | Recycle Bin |
| **Antigravity (app)** | `~/.gemini/antigravity/conversations/*.db` | Yes | List price | Recycle Bin |
| **Antigravity CLI** | `~/.gemini/antigravity-cli/conversations/*.db`, `~/.t3/userdata/providers/antigravity` | Yes | List price | Recycle Bin |
| **Gemini CLI** | `~/.gemini/tmp/*/chats` | Yes | List price | Recycle Bin |
| **OpenCode** | `~/.local/share/opencode/opencode.db` | Yes | Reported by OpenCode | `opencode session delete` |

- Agents with no sessions in the selected range are hidden from the sidebar.
- Client wrappers like **T3 Code** appear under **Clients**, so you can filter by either client or underlying agent.
- **Accounting:** Claude Code messages are deduplicated per message and request ID (keeping the largest value per token kind, with advisor calls added on their own model). Antigravity protobuf usage in `steps` and `gen_metadata` is deduplicated by ID.
- Cloud-only chats (`claude.ai`, ChatGPT apps) leave no local token logs and cannot be counted.

---

## Features

- **Time ranges & filtering** — 1, 2, 3, and 6 months, 1 year, all time, or custom dates; filter by agent and client; search across sessions and folders.
- **Token breakdown & pricing** — Input, cache read, cache write, output, and reasoning tokens (with hover tooltips), readable model names, and API cost estimates using:
  1. Custom overrides in `%LOCALAPPDATA%\AgentLedger\prices.json`
  2. Published Anthropic Claude prices (including 5-minute and 1-hour cache writes)
  3. Cached LiteLLM price list (if present from T3 Code)
  4. Built-in fallbacks for common OpenAI and Gemini models
- **Charts & tables** — Three chart views (tokens per day by agent, by token type, or running total **Progress**) plus sortable **Folders**, **Sessions**, and **Models** tables.
- **Safe cleanup** — Delete selected sessions, all sessions in a folder, sessions older than 30 days, or empty sessions. Files go to the **Recycle Bin** (except OpenCode, which uses `opencode session delete`). Sessions written in the last 10 minutes are marked **Live** and protected. Close Antigravity before deleting its conversations.
- **Themes & rendering** — Midnight, Graphite, Light, and Sand themes with 6 accent presets or any custom color, DirectWrite ClearType text rendering, label caching, and eased scrolling.
- **Share card export** — Export a 2400×1260 PNG (2× of 1200×630) and copy it to the clipboard, with remembered options for date range, agents, cost, and top models.
- **Elevated relaunch** — **Restart as administrator** in the gear menu relaunches via UAC when reading logs written by another account or elevated agent.

### Keyboard Shortcuts

| Key | Action |
|---|---|
| `F5` | Rescan logs |
| `Ctrl+F` | Focus search |
| `Ctrl+E` | Export share card |
| `Delete` | Delete selected sessions (with confirmation) |
| `Esc` | Clear selection / close menu |
| `PgUp` / `PgDn` / `Home` / `End` | Scroll |

### Command Line

```powershell
agent-ledger --json --range 6m
agent-ledger --card usage.png          # optional: --no-cost, --no-models
```

---

## Price Overrides

Create `%LOCALAPPDATA%\AgentLedger\prices.json` with prices in USD per million tokens. Keys match by prefix after normalization (e.g. `claude-opus-5-5` also matches dated or `[1m]` variants):

```json
{
  "my-local-model": { "input": 0, "output": 0 },
  "gpt-6.2-sol": { "input": 1.25, "output": 10, "cache_read": 0.125 }
}
```

`cache_read` defaults to `10%` of input; cache writes default to `1.25×` input (`2×` for 1-hour writes). Cost estimates reflect public API list prices and do not account for subscriptions, batch discounts, regional pricing, or long-context tiers.

---

## Build from Source

Requires Rust 1.82+ with the MSVC toolchain:

```powershell
cargo build --release
target\release\agent-ledger.exe
```

To package the installer, portable executable, and `SHA256SUMS.txt` into `dist\`:

```powershell
powershell -ExecutionPolicy Bypass -File scripts\package.ps1
```

---

## Architecture & Local Files

- **No UI framework** — Raw Win32 window with a strip-blitted software canvas (~0.5 MB back buffer) and DirectWrite ClearType text rendering.
- **Fast cached parsing** — Log files are parsed in parallel and cached by file size and modification time, keeping subsequent opens to tens of milliseconds.
- **Data directory** — All app files live under `%LOCALAPPDATA%\AgentLedger`:
  - `cache.json` — Parsed session summaries (safe to delete)
  - `settings.json` — Saved theme, range, tab, sort, and export preferences
  - `prices.json` — Optional user price overrides
