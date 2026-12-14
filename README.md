<h1>
  <img src="assets/brand/header.svg" alt="Agy Desktop — Native GTK4 / Libadwaita ACP Client" width="100%">
</h1>

<p><strong>English</strong> · <a href="README.ru.md">Русский</a></p>

<p>Native Linux desktop client built with <strong>Rust, GTK4, and Libadwaita</strong> for <strong>Google Antigravity (<code>agy acp</code>)</strong>, OpenCode, and any Agent Client Protocol (ACP) coding agent.<br>Zero Electron. Zero WebView chat overhead. Built for GNOME and Wayland.</p>

<p>
  <a href="https://github.com/mrcook1e-ai/antigravity-adwaita/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/mrcook1e-ai/antigravity-adwaita/ci.yml?style=flat-square&amp;label=CI" alt="CI status"></a>
  <a href="https://github.com/mrcook1e-ai/antigravity-adwaita/releases"><img src="https://img.shields.io/badge/Packages-RPM_%7C_DEB_%7C_Arch-050505?style=flat-square&amp;labelColor=2A2A2A" alt="RPM, DEB, and Arch packages"></a>
  <a href="docs/ARCHITECTURE.md"><img src="https://img.shields.io/badge/UI-GTK4_%2B_Libadwaita-050505?style=flat-square&amp;labelColor=2A2A2A" alt="GTK4 and Libadwaita"></a>
  <a href="crates/agy-adwaita/data/i18n"><img src="https://img.shields.io/badge/i18n-EN_%7C_RU_%7C_ZH--CN-050505?style=flat-square&amp;labelColor=2A2A2A" alt="Languages: EN, RU, ZH-CN"></a>
  <a href="LICENSE-MIT"><img src="https://img.shields.io/badge/license-MIT_OR_Apache--2.0-050505?style=flat-square&amp;labelColor=2A2A2A" alt="License: MIT OR Apache-2.0"></a>
</p>

<p>
  <a href="docs/README.md"><strong>Documentation</strong></a> ·
  <a href="INSTALL.md">Install &amp; Build</a> ·
  <a href="AGENTS.md">LLM / Agents Guide</a> ·
  <a href="CONTRIBUTING.md">Contribute</a>
</p>

---

## Interface

<p align="center">
  <img src="assets/screenshots/workspace-dark.png" alt="Agy Desktop — 3-pane dark workspace with Inbox, streaming Markdown, Composer, and Swarm board" width="100%">
</p>

<details>
<summary><strong>Light theme preview</strong></summary>
<br>
<p align="center">
  <img src="assets/screenshots/workspace-light.png" alt="Agy Desktop — 3-pane Adwaita Light workspace" width="100%">
</p>
</details>

### Right Inspector: Git Review · File Explorer · Diff Viewer

<p align="center">
  <img src="assets/screenshots/inspector-dark.png" alt="Right workspace panels: Git staging & commit, File tree, and Diff viewer" width="100%">
</p>

### Start Screen · Command Palette · Native Chat Cards

<table>
  <tr>
    <td width="56%" valign="top">
      <img src="assets/screenshots/start-dark.png" alt="Start screen with Inbox, project list, and Composer" width="100%">
    </td>
    <td width="44%" valign="top">
      <img src="assets/screenshots/palette-dark.png" alt="Fuzzy Command Palette (Ctrl+K)" width="100%">
    </td>
  </tr>
  <tr>
    <td width="56%" valign="top">
      <img src="assets/screenshots/cards-dark.png" alt="Interactive Clarification card, Execution Plan, and inline Shell Output" width="100%">
    </td>
    <td width="44%" valign="top">
      <img src="assets/screenshots/stats-dark.png" alt="Quotas and Token Analytics window" width="100%">
    </td>
  </tr>
</table>

### Preferences: Agent Controls & Appearance / Icon Switcher

<table>
  <tr>
    <td width="50%" valign="top">
      <img src="assets/screenshots/preferences-dark.png" alt="Native Libadwaita Preferences — Agent & Security" width="100%">
    </td>
    <td width="50%" valign="top">
      <img src="assets/screenshots/preferences-interface-dark.png" alt="Native Libadwaita Preferences — Appearance, Colloid App Icons, and EN/RU/ZH-CN Language" width="100%">
    </td>
  </tr>
</table>

---

## Highlights

- **Native GNOME / Wayland performance**: single compiled Rust binary, instant cold start, native Light/Dark/Accent themes, 106 bundled Tabler symbolic icons, and live Colloid squircle app icon switching.
- **100% native chat stream**: incremental `pulldown-cmark` Markdown rendering, `GtkSourceView 5` syntax-highlighted code blocks, collapsible thinking blocks, grouped tool cards, edit summaries, and inline permission/clarification approvals.
- **Swarm & subagent orchestration**: live Swarm progress cards in chat plus a dedicated Agent panel showing execution plans and per-worker controls.
- **Integrated developer workspace**: right-hand multi-tab pane with **File Explorer**, **Git Review & Commit**, **Unified/Split Diff Viewer**, native multi-tab **VTE4 PTY Terminal**, and isolated **WebKitGTK6 Preview** (optional via `--no-default-features`).
- **Multi-agent ACP backend**: built on standard **Agent Client Protocol (JSON-RPC 2.0 over stdio)**. Works with Google Antigravity (`agy acp`), OpenCode (`opencode acp`), or any custom ACP agent — plus `--mock` mode for instant offline UI testing.
- **Built-in localization**: English, Russian, and Simplified Chinese (`EN · RU · ZH-CN`).

---

## Install (`x86_64` / `amd64`)

Prebuilt binary packages and `SHA256SUMS` are published on the
[Releases page](https://github.com/mrcook1e-ai/antigravity-adwaita/releases) for
**Fedora 43–45**, **Ubuntu 26.04 LTS**, **Debian 13 (Trixie)**, and **Arch Linux**:

### Fedora 43 / 44 / 45 (`.rpm`)

```bash
sudo dnf install ./agy-adwaita-0.3.0-1.fc45.x86_64.rpm
```

### Ubuntu 26.04 LTS / Debian 13 Trixie (`.deb`)

Download `agy-adwaita_0.3.0-1~<distro>_amd64.deb` (`<distro>` is `ubuntu26.04` or `debian13`) and run:

```bash
sudo apt install ./agy-adwaita_0.3.0-1~ubuntu26.04_amd64.deb
```

### Arch Linux (`.pkg.tar.zst` or `PKGBUILD`)

Option A — install the prebuilt package:

```bash
sudo pacman -U ./agy-adwaita-0.3.0-1-x86_64.pkg.tar.zst
```

Option B — build locally with `makepkg` (place `PKGBUILD` and `agy-adwaita.install` from the release assets or `packaging/arch/` in a clean directory):

```bash
makepkg -si
```

### First launch & prerequisites

- **Primary backend**: install and authenticate the Google Antigravity CLI (`agy`), or configure `opencode acp` / another ACP agent in **Preferences → Agent**.
- **Try the UI without `agy`**: run `agy-adwaita --mock` to launch with the built-in mock ACP server.
- **Optional helpers**: `git` (for Git review/worktrees) and `poppler-utils` / `poppler` (for PDF preview).

### Uninstall

- **Fedora**: `sudo dnf remove agy-adwaita`
- **Ubuntu / Debian**: `sudo apt remove agy-adwaita`
- **Arch Linux**: `sudo pacman -R agy-adwaita`

User settings and local session history in `~/.config/agy-adwaita/` are kept intact.

---

## Build from Source & Maintain with LLMs

This repository is structured for independent long-term evolution by both human contributors and AI coding agents:

- **[AGENTS.md](AGENTS.md)** — canonical guide for LLMs and maintainers: full module map, GTK4/Tokio threading & `RefCell` safety invariants, i18n/icon contracts, and verification commands.
- **[INSTALL.md](INSTALL.md)** — distro build dependencies, `--no-default-features` (without WebKitGTK6), optional `mold` linker setup, and local `.rpm`/`.deb`/Arch packaging.
- **[docs/README.md](docs/README.md)** — technical documentation hub ([Architecture](docs/ARCHITECTURE.md), [Developer Cookbook](docs/DEVELOPMENT.md), [ACP Protocol Map](docs/ACP_PROTOCOL_MAP.md), [UX Design](docs/UX_DESIGN.md), [Roadmap](docs/ROADMAP.md)).
- **[CONTRIBUTING.md](CONTRIBUTING.md)** ([Русский](CONTRIBUTING.ru.md)) — contribution workflow and PR checklist.

Quick local check:

```bash
cargo test --workspace --locked
cargo run -p agy-adwaita -- --mock
```

---

## Credits & License

- UI symbolic icons: curated outline subset from [Tabler Icons](https://github.com/tabler/tabler-icons) (MIT License — see [TABLER_LICENSE.txt](crates/agy-adwaita/data/icons/TABLER_LICENSE.txt)).
- Built with [gtk4-rs](https://gtk-rs.org/), [libadwaita-rs](https://world.pages.gitlab.gnome.org/Rust/libadwaita-rs/), `sourceview5`, `vte4`, `webkit6`, `pulldown-cmark`, and `tokio`.
- Dual-licensed under **[MIT](LICENSE-MIT) OR [Apache-2.0](LICENSE-APACHE)**.
