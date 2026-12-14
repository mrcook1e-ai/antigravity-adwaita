# Documentation Hub (`agy-adwaita`)

Welcome to the technical documentation for **Agy Desktop (`agy-adwaita`)**.

## Start Here

- **[../README.md](../README.md)** ([Русский](../README.ru.md)) — Overview, screenshots, and binary package installation for Fedora, Ubuntu, Debian, and Arch Linux.
- **[../INSTALL.md](../INSTALL.md)** — System dependencies, building from source, optional `mold` linker speedup, `--no-default-features`, and building local `.rpm` / `.deb` / `.pkg.tar.zst` packages.
- **[../AGENTS.md](../AGENTS.md)** — Canonical guide for LLM coding agents and maintainers: full module map, threading/reentrancy invariants, i18n/icon contracts, and verification commands.
- **[../CONTRIBUTING.md](../CONTRIBUTING.md)** ([Русский](../CONTRIBUTING.ru.md)) — How to contribute code, translations, and bug reports.
- **[../CHANGELOG.md](../CHANGELOG.md)** — Release history.

## Technical Reference

| Document | Contents |
| --- | --- |
| **[ARCHITECTURE.md](ARCHITECTURE.md)** | Workspace architecture (`agy-acp` + `agy-adwaita`), thread model (`tokio` ↔ `glib::MainContext`), modular UI layout, persistence, and error handling. |
| **[DEVELOPMENT.md](DEVELOPMENT.md)** | Day-to-day developer cookbook: `--mock` mode, adding i18n strings, adding Tabler symbolic icons, headless Broadway visual testing, and release checklists. |
| **[ACP_PROTOCOL_MAP.md](ACP_PROTOCOL_MAP.md)** | Agent Client Protocol (ACP) JSON-RPC 2.0 methods, streaming notifications, and observed `agy acp` capabilities/dialect details. |
| **[UX_DESIGN.md](UX_DESIGN.md)** | GNOME HIG / Libadwaita design principles, layout proportions, and interaction flows. |
| **[DESKTOP_MODULES.md](DESKTOP_MODULES.md)** | Complete catalog of AI desktop modules mapped to implementation status. |
| **[ROADMAP.md](ROADMAP.md)** | Phased development roadmap (`v0.1` → `v1.0`) and architectural decisions. |
