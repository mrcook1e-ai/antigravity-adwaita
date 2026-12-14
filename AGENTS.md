# Agent and Maintainer Guide (`agy-adwaita`)

This repository contains **Agy Desktop (`agy-adwaita`)** — a native Linux desktop client built with **Rust, GTK4, and Libadwaita** for **Google Antigravity (`agy acp`)**, OpenCode, and any Agent Client Protocol (ACP) coding agent.

Any coding agent (LLM) or human contributor modifying this repository must follow the layout, invariants, build/test commands, localization/icon contracts, and hygiene rules below.

---

## 1. Canonical Repository Layout

The Cargo workspace splits cleanly into two crates with strict separation of concerns:

```text
agy-adwaita/
├── Cargo.toml                     # Workspace manifest (edition 2024, libadwaita v1_6, gtk4 v4_16)
├── AGENTS.md                      # This guide (canonical reference for LLMs & maintainers)
├── README.md / README.ru.md       # English & Russian user-facing presentations
├── INSTALL.md                     # Distro dependencies, source builds, local packaging
├── CONTRIBUTING.md / .ru.md       # Contribution & PR checklist (EN / RU)
├── CHANGELOG.md                   # Release history
├── LICENSE-MIT / LICENSE-APACHE   # Dual license (MIT OR Apache-2.0)
├── assets/
│   ├── brand/                     # header.svg, social-preview.{svg,png}
│   └── screenshots/               # Curated GTK4 screenshots (generated via ux_audit.rs)
├── docs/
│   ├── README.md                  # Documentation hub
│   ├── ARCHITECTURE.md            # Crate/thread/module architecture & data flow
│   ├── DEVELOPMENT.md             # Cookbook: --mock, i18n, icons, Broadway visual tests, releases
│   ├── ACP_PROTOCOL_MAP.md        # ACP v1 JSON-RPC 2.0 methods, updates, and agy dialect notes
│   ├── UX_DESIGN.md               # GNOME HIG / Libadwaita UX patterns
│   ├── DESKTOP_MODULES.md         # Full AI Desktop module catalog & status matrix
│   └── ROADMAP.md                 # Release roadmap (Phase 0–5)
├── packaging/
│   ├── fedora/                    # agy-adwaita.spec, build-rpm.sh
│   ├── debian/                    # build-deb.sh, postinst, postrm (Ubuntu 26.04, Debian 13)
│   └── arch/                      # PKGBUILD, agy-adwaita.install, build-arch.sh
├── .github/workflows/
│   ├── ci.yml                     # Hygiene, Fedora 45 & Debian 13 builds/tests, clippy
│   └── release.yml                # Multi-distro RPM / DEB / Arch builds & GitHub Releases
└── crates/
    ├── agy-acp/                   # Pure async Rust ACP client (Tokio + serde, ZERO GTK deps)
    └── agy-adwaita/               # Native GTK4 / Libadwaita desktop GUI application
```

### `crates/agy-acp/src/` — Pure Async Protocol Layer (No GTK)

| File | Responsibility |
| --- | --- |
| `lib.rs` | Public re-exports for the ACP client, protocol types, proxy, quota, and mock server. |
| `protocol.rs` | Typed ACP v1 JSON-RPC 2.0 models (`initialize`, `session/*`, `SessionUpdate`, `ToolCallInfo`, `PlanEntry`, `TokenUsage`, `QuotaSnapshot`, etc.) with `camelCase`/`snake_case` serde aliases and `extra` preservation. |
| `rpc.rs` | Bidirectional NDJSON JSON-RPC 2.0 transport over `AsyncBufRead`/`AsyncWrite`, request correlation, timeouts, cancellation, and redacted wire logging (`--wire-log`). |
| `process.rs` | `ProcessSupervisor` and `AgyLaunchConfig`: spawns `agy acp --stdio` (or custom ACP binaries), sets `PR_SET_PDEATHSIG` on Linux, captures ring-buffered `stderr`, handles graceful shutdown. |
| `client.rs` | High-level `AcpClient` lifecycle, broadcast event stream, and agent-to-client request handlers (`session/request_permission`, optional `fs/*`). |
| `proxy.rs` | Proxy modes (`System`, `Direct`, `Manual`, `AgyPool`) with credential redaction for display/logging. |
| `quota.rs` | Quota & account metadata fetching/parsing. |
| `mock.rs` | Deterministic in-process mock ACP server for offline UI testing and integration tests. |
| `error.rs` | Typed `AcpError` enum (`thiserror`). |

### `crates/agy-adwaita/src/` — GTK4 / Libadwaita Desktop App

| Path | Responsibility |
| --- | --- |
| `main.rs` | `adw::Application` entry point, CSS loading (`style.css`), icon setup, Wayland `GSK_RENDERER=gl` default. |
| `style.css` | Application stylesheet extending Libadwaita semantic tokens (Light & Dark aware). |
| `i18n.rs` | Compile-time embedded JSON localization engine (`en`, `ru`, `zh_cn`) across 5 domains in `data/i18n/{common,chat,shell,prefs,preview}/`. |
| `icons.rs` | `gio::Resource` registration for 106 bundled Tabler symbolic icons (`agy-*-symbolic`) and live app icon theme switcher. |
| `transcript.rs` | Bounded JSONL/local transcript persistence, turn replay, and summary caching. |
| `customizations.rs` | Discovery/management of skills, rules, workflows, and MCP server configs. |
| `fuzzy.rs` | Fast subsequence fuzzy matching for Command Palette and `@file` autocomplete. |
| `tray.rs` | Optional system tray / StatusNotifierItem integration. |
| `logging.rs` | `tracing` subscriber initialization (`RUST_LOG`). |
| `ux_audit.rs` | `#[cfg(test)]` headless GTK4 screenshot harness (`gtk4-broadwayd` + `gsk::CairoRenderer`) for visual audits and README screenshots. |
| `runtime/` | Tokio-side background workers: `acp_bridge.rs` (bridges `AcpClient` ↔ GTK via `async-channel`), `agent_client.rs`, `git.rs` (async git status/diff/hunk/commit/worktree/PR), `shell.rs`, `updater.rs` (GitHub Releases update checker, SHA-256 verification, native package install), `workspace_fs.rs`. |
| `state/` | Pure Rust serializable state & persistence: `settings.rs` (`settings/{cli,launch,layout}.rs`), `session.rs`, `workspace.rs`, `composer.rs`, `git.rs`, `inbox.rs`, `preview.rs`, `util.rs`. |
| `ui/window/` | Main window shell: `mod.rs`, `chrome.rs`, `actions.rs`, `events.rs`, `acp_events.rs` (batched session update drain), `sessions.rs`, `composer_bridge.rs`, `preview_bridge.rs`, `palette_bridge.rs`, `updater_ui.rs`. |
| `ui/sidebar/` | Left navigation sidebar: `mod.rs`, `inbox.rs` (async attention inbox), `project_section.rs`, `session_row.rs`, `footer.rs` (account, connection status, quota ring). |
| `ui/chat_view/` | Center conversation stream: `mod.rs`, `updates.rs`, `replay.rs`, `thought.rs`, `tool_cards.rs`, `task_card.rs`, `swarm_card.rs`, `subagent_dock.rs`, `subagent_parser.rs`, `permission_card.rs`, `clarification_card.rs`, `media_card.rs`, `recap.rs`, `timeline_rail.rs`. |
| `ui/markdown/` | Native zero-WebView incremental Markdown renderer (`pulldown-cmark` → GTK4 widgets): `mod.rs`, `blocks.rs`, `inline.rs`, `cards.rs`, `pacer.rs`. |
| `ui/composer/` | Message input card: `mod.rs`, `attachments.rs`, `autocomplete.rs` (`@files`, `/commands`), `controls.rs` (model/thinking/mode), `git_footer.rs`. |
| `ui/preview_pane/` | Right multi-tab workspace: `mod.rs`, `shell.rs`, `tab_bar.rs`, `tabs.rs`, `layout.rs`, `modules_menu.rs`, `objects.rs`, `agent_panel.rs` (Plan & Swarm board), `files_panel/` (tree + CRUD), `git_panel/` (Changes + History + Commit), `terminal/` (`vte4` PTY tabs + dev-server link detection), `viewer/` (`sourceview5` editor, unified/split diff, media/PDF, structured/transcript, diagrams, versions, optional `webkit6` web preview). |
| `ui/preferences/` | 5-page `adw::PreferencesDialog`: `agent_page.rs`, `extensions_page.rs`, `network_page.rs`, `interface_page.rs`, `system_page.rs`, `helpers.rs`. |
| `ui/stats_window/` | Quotas & token analytics dashboard: `mod.rs`, `quotas_card.rs`, `breakdown_card.rs`, `sessions_card.rs`, `helpers.rs`. |
| `ui/palette.rs`, `code_block.rs`, `swarm_style.rs` | Command Palette (`Ctrl+K`), `sourceview5` syntax-highlighted code blocks, and Swarm worker avatars/styling. |

---

## 2. Mandatory Build, Test, and Verification Commands

Always run these commands before concluding any code, UI, packaging, or doc change:

```bash
# 1. Full unit + integration test suite (fast, zero network/quota usage)
cargo test --workspace --locked

# 2. Verify optional WebKitGTK6 feature gate compiles cleanly when disabled
cargo check -p agy-adwaita --locked --no-default-features

# 3. Lint (when clippy is installed)
cargo clippy --workspace --all-targets --locked

# 4. Offline GUI manual test (uses built-in mock ACP server — no agy CLI or quota needed)
cargo run -p agy-adwaita -- --mock

# 5. Desktop metadata, whitespace, and packaging script syntax checks
git diff --check
desktop-file-validate crates/agy-adwaita/data/io.github.agy.Desktop.desktop
appstreamcli validate --no-net crates/agy-adwaita/data/io.github.agy.Desktop.metainfo.xml
bash -n packaging/fedora/build-rpm.sh packaging/debian/build-deb.sh packaging/arch/build-arch.sh packaging/arch/PKGBUILD packaging/arch/agy-adwaita.install
sh -n packaging/debian/postinst packaging/debian/postrm
```

### Headless Visual Screenshot Verification (`gtk4-broadwayd`)

Whenever you change CSS, widgets, layout, icons, or themes, verify visually in both Light and Dark modes without needing a live desktop session:

```bash
gtk4-broadwayd -p 8915 :15 &
BWPID=$!
sleep 0.5
GDK_BACKEND=broadway BROADWAY_DISPLAY=:15 AGY_UX_AUDIT_DIR=/tmp/agy-ux-audit \
  cargo test -p agy-adwaita ux_audit::capture_all_ux_screenshots -- --ignored --nocapture
kill $BWPID 2>/dev/null || true
```

To regenerate curated README screenshots under `assets/screenshots/`, run `ux_audit::capture_readme_screenshots` under `gtk4-broadwayd`.

---

## 3. Non-Negotiable Engineering Invariants

### Threading & GTK4 Safety
- **GTK4 widgets are `!Send`**: Never touch GTK/Libadwaita objects outside `glib::MainContext` (the main thread).
- **Never block the UI loop**: All subprocesses (`agy`, `git`), filesystem scans, and network/quota calls run in `tokio::Runtime` (`crates/agy-adwaita/src/runtime/`). Bridge state changes through `async-channel` consumed in `glib::spawn_future_local`.
- **Reentrancy-safe `RefCell` discipline**: GTK signals (`notify::selected`, `toggled`, `changed`, popover replacement) fire synchronously during widget mutations. Always clone/extract values and **drop `RefCell` borrows before calling GTK setters or invoking callbacks**. Never hold a `borrow_mut()` across a signal emission.
- **Weak references in async/timer closures**: Store `glib::WeakRef` or `std::rc::Weak` in `glib::timeout_add_local` and `spawn_future_local` callbacks so closed windows/tabs terminate cleanly without leaks or panics.

### Performance & Bounded Streaming
- **Zero WebView in chat**: The conversation feed (`ui/chat_view/` + `ui/markdown/`) is 100% native GTK4 + `pulldown-cmark` + `sourceview5`. `webkit6` is strictly isolated to the right-hand Preview tab under `#[cfg(feature = "preview-webkit")]`.
- **Linear streaming**: Preserve batched `SessionUpdate` draining (`acp_events.rs`) and incremental Markdown block updates (`ui/markdown/`). Do not regress the 100 KB Markdown streaming test or multi-MB bounded transcript test.

### Localization (`i18n`) Contract
- Every user-visible UI label, tooltip, dialog title, button, and error message must go through `crate::i18n::t("key")` or `crate::i18n::t_fmt("key", &[...])`.
- Add every new key to **all three** language files (`en.json`, `ru.json`, `zh_cn.json`) in the appropriate domain under `crates/agy-adwaita/data/i18n/{common,chat,shell,prefs,preview}/`.
- Keep placeholder names (`{name}`, `{count}`) identical across all three locales. `cargo test -p agy-adwaita i18n::` enforces 100% key parity.

### Bundled Icon Contract
- Do **not** rely on host system icon themes for UI glyphs.
- All UI symbolic icons use the `agy-*-symbolic` namespace, stored under `crates/agy-adwaita/data/icons/hicolor/scalable/actions/` (Tabler outline SVGs converted to `<path fill="#222222">` so GTK4 recolors them cleanly in Light/Dark/Accent themes).
- Every added icon must be registered in both `crates/agy-adwaita/data/icons/resources.gresource.xml` and `BUNDLED_SYMBOLIC_ICONS` in `crates/agy-adwaita/src/icons.rs`. `cargo test -p agy-adwaita icons::` verifies 100% coverage.

### ACP Protocol & Process Safety
- Preserve `#[serde(alias = "...")]` for `camelCase`/`snake_case` compatibility and `#[serde(flatten)] pub extra: Map<String, Value>` on extensible ACP structs so forward-compatible `agy acp` fields never fail deserialization.
- Never remove `PR_SET_PDEATHSIG` in `crates/agy-acp/src/process.rs` (prevents orphaned `agy acp` processes on GUI crash).
- Always redact proxy credentials, cookies, and auth tokens in logs and `--wire-log` output.
- Preserve WebKit preview sandbox/symlink containment checks in `crates/agy-adwaita/src/ui/preview_pane/viewer/web_preview.rs`.

### Multi-Distro Build Compatibility
- Keep `libadwaita = { version = "0.9", features = ["v1_6"] }` and `gtk4 = { version = "0.11", features = ["v4_16"] }` in `Cargo.toml` so **Debian 13 (Trixie, libadwaita 1.7.6)**, **Ubuntu 26.04 LTS**, **Fedora 43–45**, and **Arch Linux** all compile cleanly. Do not bump to `v1_8` unless Debian stable ships it.
- **Never commit `.cargo/config.toml`** with hardcoded linkers like `-fuse-ld=mold` (it breaks builds on systems without `mold`). Developers may configure it locally (it is gitignored).

---

## 4. Release Version Synchronization

When bumping the version (e.g. `0.3.0` → `0.4.0`), update **all** of these files together (CI enforces parity):
1. `Cargo.toml` (`[workspace.package] version`) + `Cargo.lock`
2. `packaging/fedora/agy-adwaita.spec` (`_pkg_version` and `%changelog`)
3. `packaging/arch/PKGBUILD` (`pkgver` and `pkgrel=1`)
4. `crates/agy-adwaita/data/io.github.agy.Desktop.metainfo.xml` (`<releases>`)
5. `CHANGELOG.md`

---

## 5. Strict Safety & Hygiene Prohibitions

1. **No secrets or personal data**: Never commit real OAuth tokens, proxy credentials, personal emails/usernames, real home paths (`/home/<user>`), or private chat transcripts in tests, fixtures, screenshots, or docs. All test fixtures must be synthetic.
2. **No unrequested git mutations**: Never run `git commit`, `git push`, or `git tag` without explicit user authorization.
3. **No live quota spend in tests**: Automated tests must run against `agy_acp::mock` and never invoke live `agy acp` against remote APIs.
4. **Documentation synchronization**: Whenever architecture, CLI flags, settings, ACP methods, or packaging change, update `AGENTS.md`, `docs/`, `INSTALL.md`, `README.md`, and `README.ru.md` in the same change.
