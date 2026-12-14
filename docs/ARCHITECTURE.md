# Architecture of `agy-adwaita` (Rust + GTK4 / Libadwaita)

## 1. High-Level Overview

`agy-adwaita` is organized as a two-crate Cargo workspace (~87k LOC) with strict separation between the headless async protocol crate (`agy-acp`) and the native desktop GUI crate (`agy-adwaita`). The UI layer never parses raw JSON-RPC frames and never spawns or manages ACP subprocesses directly.

```mermaid
flowchart LR
    subgraph UI["crates/agy-adwaita — GTK4 / Libadwaita (glib::MainContext)"]
        Win["ui/window/<br/>MainWindow & Actions"]
        Side["ui/sidebar/<br/>Projects · Inbox · Sessions · Footer"]
        Chat["ui/chat_view/ + ui/markdown/<br/>Native Stream · Tools · Swarm · Plan"]
        Comp["ui/composer/<br/>@files · /cmds · Images · Modes"]
        Prev["ui/preview_pane/<br/>Files · Git · VTE4 · Diff · WebKit6 · Agent"]
        Prefs["ui/preferences/ & ui/stats_window/"]
    end

    subgraph Bridge["Async Event Bridge"]
        Chan["async-channel<br/>UiCommand ↔ AppEvent"]
    end

    subgraph Runtime["crates/agy-adwaita/src/runtime/ (Tokio Runtime)"]
        AcpBr["acp_bridge.rs"]
        GitRt["git.rs · workspace_fs.rs · shell.rs"]
    end

    subgraph State["State & Local Persistence"]
        St["state/ (settings, workspaces, sessions, inbox)"]
        Tr["transcript.rs (bounded JSONL replay)"]
        I18n["i18n.rs (EN/RU/ZH-CN) & icons.rs (106 SVGs)"]
    end

    subgraph ACP["crates/agy-acp — Pure Async Rust (Zero GTK)"]
        Client["AcpClient (lifecycle & handlers)"]
        RPC["JsonRpcTransport (NDJSON + wire-log)"]
        Proc["ProcessSupervisor (PR_SET_PDEATHSIG)"]
        Mock["mock.rs (offline deterministic server)"]
    end

    subgraph Backend["External ACP Agent Process"]
        Agy["agy acp --stdio<br/>(--sandbox, optional --process-per-session)"]
        Other["opencode acp / custom ACP"]
    end

    UI <--> State
    UI <--> Chan
    Chan <--> Runtime
    AcpBr <--> Client
    Client <--> RPC
    RPC <--> Proc
    Proc <--> Backend
    Client -. "--mock" .-> Mock
```

---

## 2. Layer Responsibilities

### 2.1 Protocol Layer (`crates/agy-acp`)

- **`process.rs` (`ProcessSupervisor`)**: Spawns the configured ACP command (`agy acp --stdio` by default) with piped `stdin`/`stdout`/`stderr`, applies Linux `prctl(PR_SET_PDEATHSIG, SIGTERM)` so agent child processes never orphan if the GUI crashes, drains `stderr` into a bounded ring buffer, and performs clean shutdown (`stdin` close → `SIGTERM` → `SIGKILL`).
- **`rpc.rs` (`JsonRpcTransport`)**: Full-duplex NDJSON JSON-RPC 2.0 multiplexer over `tokio::io::{AsyncBufRead, AsyncWrite}`. Correlates outbound requests via `oneshot` channels, dispatches inbound agent requests (`session/request_permission`, `fs/*`) and notifications (`session/update`), supports timeouts/cancellation, and writes redacted wire logs when `--wire-log` is enabled.
- **`protocol.rs`**: Strongly typed ACP v1 models with `camelCase` + `snake_case` `#[serde(alias)]` support and `#[serde(flatten)] extra` maps so upstream `agy acp` additions never break deserialization.
- **`client.rs` (`AcpClient`)**: High-level session API (`initialize`, `session/new`, `session/list`, `session/load`, `session/resume`, `session/fork`, `session/close`, `session/prompt`, `session/cancel`, `session/set_mode`, `session/set_config_option`).
- **`proxy.rs` & `quota.rs`**: Proxy resolution (`System`, `Direct`, `Manual`, `AgyPool`) with password redaction, plus quota snapshot parsing.
- **`mock.rs`**: In-process mock ACP server powering `cargo test -p agy-acp` and `agy-adwaita --mock`.

### 2.2 Threading & Event Bridge (`tokio` ↔ `glib::MainContext`)

GTK4 widgets are `!Send` and live exclusively on the main thread. All async I/O, ACP stdio frames, Git operations, and filesystem scans run on a background multi-threaded `tokio::Runtime` (`runtime/`).

- **UI → Runtime**: `async_channel::Sender<UiCommand>` sends prompt submissions, cancellations, permission responses, git staging/commits, file operations, and workspace reloads without blocking GTK.
- **Runtime → UI**: `async_channel::Receiver<AppEvent>` is polled inside `glib::spawn_future_local` in `ui/window/events.rs`. High-frequency `SessionUpdate` bursts are drained in bounded batches (`ui/window/acp_events.rs`) to keep scrolling and animations smooth at 60–120 Hz.
- **Reentrancy Discipline**: Mutable UI state uses `Rc<RefCell<...>>`. Callbacks always drop `RefCell` borrows before mutating GTK widgets or triggering nested GTK signals.

### 2.3 Modular GUI Architecture (`crates/agy-adwaita/src/ui/`)

- **Main Window (`ui/window/`)**: Orchestrates the 3-pane layout (`Sidebar` + `ChatView`/`Composer` + `PreviewPane`), header bar chrome, keyboard shortcuts, session switching, and bridge wiring across `actions.rs`, `chrome.rs`, `events.rs`, `acp_events.rs`, `sessions.rs`, `composer_bridge.rs`, `preview_bridge.rs`, and `palette_bridge.rs`.
- **Left Sidebar (`ui/sidebar/`)**: Project workspace groups with live Git branch/dirty badges, pinned & active sessions with streaming/permission indicators, asynchronous **Inbox** (`inbox.rs`), and account/quota footer (`footer.rs`).
- **Chat Stream & Native Markdown (`ui/chat_view/`, `ui/markdown/`)**:
  - 100% native GTK4 widgets — zero WebView overhead.
  - Incremental `pulldown-cmark` rendering (`blocks.rs`, `inline.rs`, `pacer.rs`) with `sourceview5` syntax-highlighted code blocks (`code_block.rs`).
  - Collapsible thinking blocks (`thought.rs`), grouped tool call cards (`tool_cards.rs`), task/plan summaries (`task_card.rs`), inline Swarm & subagent cards (`swarm_card.rs`, `subagent_dock.rs`, `subagent_parser.rs`), interactive permission & clarification cards (`permission_card.rs`, `clarification_card.rs`), media cards (`media_card.rs`), turn recaps (`recap.rs`), and timeline navigation rail (`timeline_rail.rs`).
- **Composer (`ui/composer/`)**: Auto-growing input card with `@file` fuzzy autocomplete, `/` slash-command completion, image drag-and-drop/paste attachments, dynamic model/effort/mode selectors, and a Git branch/worktree footer.
- **Right Multi-Tab Workspace (`ui/preview_pane/`)**:
  - **Files (`files_panel/`)**: Virtualized directory tree with git badges, filter, and CRUD actions.
  - **Git (`git_panel/`)**: Staged/working-tree diff review, hunk staging/reverting, commit box (with agent-assisted message hook), and commit history.
  - **Agent (`agent_panel.rs`)**: Live execution plan checklist and Swarm worker board with per-worker controls.
  - **Terminal (`terminal/`)**: Native multi-tab `vte4` PTY terminals in workspace/worktree `cwd` with clickable file/URL link detection and dev-server discovery.
  - **Viewer (`viewer/`)**: Multi-tab `sourceview5` code editor, unified/split diff viewer, image/PDF preview (`pdftoppm`), transcript/JSON viewers, diagram viewer, artifact version history, and isolated `webkit6` HTML/localhost preview (gated behind Cargo feature `preview-webkit`, enabled by default).
- **Preferences & Analytics (`ui/preferences/`, `ui/stats_window/`)**: 5-page `adw::PreferencesDialog` (Agent, Extensions, Network, Interface, System) with live language & Colloid app-icon switching, plus a Quotas & Token Analytics window.

---

## 3. State, Localization, and Asset Bundling

- **Configuration & State (`~/.config/agy-adwaita/`)**: Atomic writes (`write_bytes_atomic`) for `settings.json`, `workspaces.json`, session metadata, and bounded local transcripts (`transcript.rs`).
- **Localization (`i18n.rs` + `data/i18n/`)**: Embedded JSON catalogs for English (`en`), Russian (`ru`), and Simplified Chinese (`zh_cn`) across 5 domains (`common`, `chat`, `shell`, `prefs`, `preview`), verified for 100% key parity by unit tests.
- **Icons (`icons.rs` + `build.rs` + `data/icons/`)**: `build.rs` compiles `resources.gresource.xml` into `agy-adwaita.gresource` embedded into the binary via `include_bytes!`. All 106 symbolic UI icons come from Tabler Icons (MIT) converted to `<path fill="#222222">` for native GTK4 Light/Dark/Accent recoloring.
- **Headless Visual Audits (`ux_audit.rs`)**: `#[cfg(test)]` suite that renders real widgets into PNGs under `gtk4-broadwayd` using `gsk::CairoRenderer` for automated visual verification.
