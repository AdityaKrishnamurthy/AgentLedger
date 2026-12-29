# Agent Ledger

**A tiny, local-only desktop app for tracking AI coding agent sessions, tokens, disk usage, and estimated API cost.**

- **Small & Fast** — A ~3 MB native Win32 executable with ~4 MB private memory usage while open.
- **Quiet** — No background service, no tray icon, and no startup entry. Scans when opened, on `F5`, and every minute while open. Use **Refresh** at the top right to rescan immediately. Turn off auto-refresh in Settings.
- **Private & Local** — Usage scans and reports stay on your PC. No account or telemetry. Choosing **Check for updates** contacts GitHub. Installation requires a matching checksum in the release manifest. Never opens credential files (`auth.json`, `.credentials.json`, OAuth tables).

---

## Screenshots

| Dark theme (X11) | Light theme (Wayland) |
|---|---|
| ![Agent Ledger dark theme on X11](https://raw.githubusercontent.com/Omprakash-p06/AgentLedger/a71f059c8bcd837875657d4e8fba8dcb9b892459/agentledger-x11-dark.png) | ![Agent Ledger light theme on Wayland](https://raw.githubusercontent.com/Omprakash-p06/AgentLedger/a71f059c8bcd837875657d4e8fba8dcb9b892459/agentledger-wayland-light.png) |

<details>
<summary>HiDPI (2× scale on X11)</summary>

![Agent Ledger at 2× HiDPI scale on X11](https://raw.githubusercontent.com/Omprakash-p06/AgentLedger/a71f059c8bcd837875657d4e8fba8dcb9b892459/agentledger-x11-hidpi.png)

</details>

---

## Install

For Linux, use the [build and install instructions](#linux).

### Windows

Download from [Releases](https://github.com/AdityaKrishnamurthy/AgentLedger/releases):

- **Installer (`AgentLedger-Setup-1.6.0.exe`)** — Installs per-user under `%LOCALAPPDATA%\Programs\AgentLedger` (no admin rights needed), creates a Start Menu shortcut (and optional desktop shortcut), and registers in **Settings > Apps**.
  - Re-running setup updates in place.
  - Silent install: `AgentLedger-Setup-1.6.0.exe /S`
  - Uninstall: **Settings > Apps** or `agent-ledger.exe --uninstall`
- **Portable (`agent-ledger-1.6.0-portable.exe`)** — Runs directly from any folder.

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
| **OpenCode desktop and CLI** | `~/.local/share/opencode/opencode.db` | Yes | Reported when available, otherwise estimated | `opencode session delete` |
| **Freebuff** | `~/.config/manicode/projects/*/chats/*` | Sessions & disk only | — | Recycle Bin / Trash |

- Codex honors `CODEX_HOME`, Gemini and Antigravity honor `GEMINI_CLI_HOME` (the parent of `.gemini`), and OpenCode honors `XDG_DATA_HOME` and `OPENCODE_DB`. Claude also honors `CLAUDE_CONFIG_DIR`.
- Click agents to add or remove them from the selection. **All agents** resets it. **Google** groups Antigravity, Antigravity CLI, and Gemini CLI. Use **+** to expand and select individual providers. Turn on **Clients** in the lower left to show client filters. Turning it off clears the client filter. The list narrows the selected agents to a client such as T3 Code, the Codex app, or Codex CLI.
- **Settings → Edit provider paths** opens `sources.json`. Use absolute paths with forward slashes, save, then press F5. Blank values keep defaults. Set `claude_home` to the directory containing projects, `gemini_home` to the .gemini directory, `antigravity_home` and `antigravity_cli_home` to directories containing conversations, `freebuff_projects` to the projects directory, `opencode_db` to the database file, and `t3_home` to the T3 data root containing userdata. `codex_home` adds a root containing sessions and archived_sessions alongside the default locations.
- Agent Ledger counts a Codex session once across local and T3 Code history. OpenCode desktop and CLI use the same session store and appear together.
- Client wrappers like **T3 Code** appear under **Clients**, so you can filter by either client or underlying agent.
- **Accounting:** Claude Code messages are deduplicated per message and request ID (keeping the largest value per token kind, with advisor calls added on their own model). Antigravity protobuf usage in `steps` and `gen_metadata` is deduplicated by ID.
- Cloud-only chats (`claude.ai`, ChatGPT apps) leave no local token logs and cannot be counted.

---

## Features

- **Time ranges & filtering** — 1 day, 1 week (with previous/next stepping), 1, 3, and 6 months, 1 year, all time, or custom dates; filter by agent and client; search across sessions and folders.
- **Token breakdown & pricing** — Input, cache read, cache write, output, and reasoning tokens (with hover tooltips), readable model names, and API cost estimates using:
  1. Custom overrides in `prices.json` in the [configuration directory](#architecture--local-files)
  2. Published standard text rates for supported Anthropic, OpenAI, and Gemini models
  3. Exact model matches in the LiteLLM price list cached by T3 Code

  The total combines OpenCode's recorded amounts (including documented free tiers) and list-price estimates for other usage. Models without a verified rate are marked unpriced. Estimates exclude subscription charges, tool fees, and request-specific pricing tiers when the logs omit them. The JSON report includes both cost subtotals and usage by client.
- **Charts & tables** — Four chart views (tokens per day by agent, by token type, running total **Progress**, or **Heatmap** with daily token totals) plus sortable **Folders**, **Sessions**, and **Models** tables.
- **Comparison and pricing** — Cards compare tokens, cost, and sessions with the preceding equal-length period, except for All time. Coverage counts tokens with recorded or estimated prices.
- **Session details and CSV** — Click a session title for per-model usage, costs and file paths. Use checkboxes to select sessions. CSV exports the filtered view, including private titles and folder paths.
- **Safe cleanup** — Delete selected sessions, all sessions in a folder, sessions older than 30 days, or empty sessions. Review the confirmation before deleting. Cleanup affects whole sessions, including usage outside the date filter. Changed or active sessions are skipped. Files go to the **Recycle Bin** on Windows or **Trash** on Linux (except OpenCode, which uses `opencode session delete`). Sessions written in the last 10 minutes are marked **Live** and protected. Close Antigravity before deleting its conversations.
- **Themes & rendering** — Midnight, Graphite, Light, and Sand themes with 6 accent presets or any custom color, DirectWrite on Windows, Pango on Linux, label caching, and eased scrolling.
- **Share card export** — Export a 2400×1260 PNG (2× of 1200×630) and copy it to the clipboard, with remembered options for date range, agents, cost, and top models.
- **Elevated relaunch (Windows)** — **Restart as administrator** in the gear menu relaunches via UAC when reading logs written by another account or elevated agent.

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
agent-ledger --csv sessions.csv --range 1w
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

### Windows

Use stable Rust with the MSVC toolchain:

```powershell
cargo build --release
target\release\agent-ledger.exe
```

To package the installer, portable executable, and `SHA256SUMS.txt` into `dist\`:

```powershell
powershell -ExecutionPolicy Bypass -File scripts\package.ps1
```

### Linux

Install stable Rust and your distribution's build dependencies:

| Distribution | Command |
| --- | --- |
| Debian / Ubuntu | `sudo apt install build-essential pkg-config libgtk-3-dev libpango1.0-dev` |
| Arch Linux | `sudo pacman -S --needed base-devel gtk3 pango` |
| Fedora | `sudo dnf install gcc glibc-devel pkgconf-pkg-config gtk3-devel pango-devel` |

```sh
cargo build --locked --release
./target/release/agent-ledger
```

GTK supports both X11 and Wayland. If you run a prebuilt binary, install your distribution's GTK 3 runtime (`libgtk-3-0` or `libgtk-3-0t64` on Debian/Ubuntu, `gtk3` on Arch/Fedora).

To package and install a per-user copy with an application launcher:

```sh
./scripts/package-linux.sh
tar -xzf "dist/agent-ledger-linux-$(uname -m).tar.gz"
"./agent-ledger-linux-$(uname -m)/install.sh"
```

The installer puts the binary in `~/.local/bin` and the launcher and icon in `$XDG_DATA_HOME` (default `~/.local/share`).

---

## Architecture & Local Files

- **Shared software canvas** — Win32 and DirectWrite on Windows, GTK 3 and Pango on Linux. Both use the same layout, theme and drawing code.
- **Fast cached parsing** — Log files are parsed in parallel and cached by file size and modification time, keeping subsequent opens to tens of milliseconds.
- **Local files** — Windows uses `%LOCALAPPDATA%\AgentLedger`. Linux stores settings and price overrides under `${XDG_CONFIG_HOME:-~/.config}/agent-ledger` and the scan cache under `${XDG_CACHE_HOME:-~/.cache}/agent-ledger`.
  - `cache.json` — Parsed session summaries (safe to delete)
  - `settings.json` — Saved theme, range, tab, sort, and export preferences
  - `prices.json` — Optional user price overrides
