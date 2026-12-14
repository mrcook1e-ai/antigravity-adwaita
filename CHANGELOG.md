# Changelog

All notable changes to **Agy Desktop (`agy-adwaita`)** are documented in this file.

## [0.3.2] — 2026-12-14

### Fixed
- **Missing chats in non-ASCII / Cyrillic / space-containing project folders**: decoded percent-encoded UTF-8 and `file://` `cwd` paths returned by `agy acp` `session/list` (`decode_acp_cwd` / `normalize_dir_path`), restoring sidebar project grouping, `session/load`, Git, Files, and Terminal context for affected workspaces.

## [0.3.1] — 2026-12-14

### Fixed
- **VTE4 terminal tab close/restart crash (`SIGSEGV`)**: stopped calling `vte_terminal_set_pty(term, NULL)` in `PtyTab::shutdown()` and `PtyTab::restart_shell()`, working around an upstream NULL-pointer dereference in `vte291-gtk4` 0.84.x. Spawned shell PIDs are now tracked and cleanly signaled with `SIGHUP`, while VTE's destructor handles PTY teardown safely.

### Added
- **In-app Auto-Updates**: background GitHub Releases update checker (respecting `ProxyConfig`, disabled in `--mock`), top `adw::Banner` notification, release notes dialog, strict `SHA256SUMS` verification, one-click native package upgrade via `pkexec` (Fedora RPM, Debian/Ubuntu DEB, Arch `.pkg.tar.zst`), post-update restart prompt, and a new **Application Updates** section in **Preferences → System** (localized in EN/RU/ZH-CN).

### Changed
- Defaulted `process_per_session` to `false` so `agy acp` runs in single-process mode out of the box (saving ~1+ GB RAM across multiple chats and Swarm workers). The per-session isolation toggle remains available in **Preferences → Agent**.

## [0.3.0] — 2026-12-14

### Added
- **Multi-distro packaging & CI/CD**:
  - Fedora 43–45 RPM (`packaging/fedora/agy-adwaita.spec`, `build-rpm.sh`)
  - Ubuntu 26.04 LTS & Debian 13 Trixie DEB (`packaging/debian/build-deb.sh`, `postinst`, `postrm`)
  - Arch Linux `.pkg.tar.zst` + `PKGBUILD` (`packaging/arch/PKGBUILD`, `build-arch.sh`, `agy-adwaita.install`)
  - GitHub Actions CI (`.github/workflows/ci.yml`) and multi-distro Release Packages workflow (`.github/workflows/release.yml`) with unified `SHA256SUMS`
- **Full Localization (`EN / RU / ZH-CN`)**: modular compile-time JSON i18n engine covering shell, chat, markdown, preview pane, preferences, runtime, tray, and desktop/AppStream metadata, with live language selector in Preferences.
- **Colloid Squircle App Icons & Live Icon Switcher**: authentic 64×64 Colloid-style dark/light/mono/bare variants and symbolic tray/app icon, switchable directly from Preferences.
- **Swarm & Subagent Monitoring**: inline Swarm progress cards, live Swarm worker board in the Agent inspector tab, role-colored worker avatars, and subagent log dock.
- **Quotas & Token Analytics Window**: dedicated `StatsWindow` showing rolling 5h/weekly quota bars, cache hit rate, context gauge, and per-session token breakdown.
- **LLM & Maintainer Documentation**: `AGENTS.md`, `docs/README.md`, `docs/DEVELOPMENT.md`, `INSTALL.md`, `CONTRIBUTING.md`, `CONTRIBUTING.ru.md`, brand header/social cards, and curated Dark/Light screenshots.

### Changed
- Lowered `libadwaita` feature requirement in `Cargo.toml` from `v1_8` to `v1_6` so Debian 13 (Trixie, `libadwaita 1.7.6`) builds cleanly alongside Fedora, Ubuntu 26.04, and Arch Linux.
- Removed hardcoded `.cargo/config.toml` (`mold` linker) from version control so source builds succeed on all machines out of the box.
- Added explicit `LICENSE-MIT` and `LICENSE-APACHE` files matching workspace metadata.

## [0.2.0] — 2026-12-11

### Added
- Multi-tab right workspace (`PreviewPane`) with Files explorer, Git Changes/History/Commit panel, unified/split Diff viewer, `sourceview5` editor, media/PDF preview, and optional `webkit6` HTML/localhost preview (`preview-webkit` feature).
- Native multi-tab `vte4` PTY terminal with clickable file/URL links and dev-server detection.
- Asynchronous sidebar **Inbox**, Command Palette (`Ctrl+K`), bounded transcript persistence, and 106 bundled Tabler symbolic icons embedded via `gio::Resource`.
- 5-page `adw::PreferencesDialog` (Agent, Extensions, Network, Interface, System) with proxy pool support and customization discovery.

## [0.1.0] — 2026-12-08

### Added
- Initial Cargo workspace separating pure async `agy-acp` (JSON-RPC 2.0 over stdio, `ProcessSupervisor` with `PR_SET_PDEATHSIG`, deterministic mock server) and GTK4/Libadwaita `agy-adwaita`.
- Native zero-WebView streaming Markdown renderer (`pulldown-cmark` + `sourceview5`), collapsible thinking blocks, tool call cards, interactive permission cards, workspace/session management, and smart composer (`@files`, `/commands`, image attachments).
