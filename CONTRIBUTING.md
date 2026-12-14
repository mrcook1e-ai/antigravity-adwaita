# Contributing to Agy Desktop (`agy-adwaita`)

**English** · [Русский](CONTRIBUTING.ru.md)

Contributions from both human developers and AI-assisted workflows are welcome! Before opening a pull request, please read **[AGENTS.md](AGENTS.md)** and **[docs/DEVELOPMENT.md](docs/DEVELOPMENT.md)**.

## Quick Workflow

1. Fork and clone the repository.
2. Develop and test offline without spending API quotas:
   ```bash
   cargo run -p agy-adwaita -- --mock
   ```
3. Keep changes focused and modular. Avoid mixing unrelated refactors with feature/bug fixes.

## Checklist Before Opening a PR

- **Tests pass**: `cargo test --workspace --locked`
- **Optional feature build**: `cargo check -p agy-adwaita --locked --no-default-features`
- **Linting**: `cargo clippy --workspace --all-targets --locked`
- **Localization (`i18n`)**: Every new user-facing string is added to `en.json`, `ru.json`, and `zh_cn.json` under `crates/agy-adwaita/data/i18n/` (`cargo test -p agy-adwaita i18n::`).
- **Bundled icons**: Any new UI icon uses the `agy-*-symbolic` namespace, is registered in `resources.gresource.xml` and `BUNDLED_SYMBOLIC_ICONS`, and passes `cargo test -p agy-adwaita icons::`.
- **Visual verification**: For UI/CSS changes, run the headless Broadway visual audit (`ux_audit.rs`) and inspect both Light and Dark renders.
- **Metadata & scripts**: If you touched desktop files or `packaging/`, validate with `desktop-file-validate`, `appstreamcli validate --no-net`, and `bash -n`.
- **Privacy**: Never include real tokens, proxy passwords, personal home paths, or private transcripts in tests, fixtures, or screenshots.

## AI / LLM-Assisted Contributions

This repository is designed to be maintainable by coding LLMs as well as humans:
- Point your agent at **[AGENTS.md](AGENTS.md)** first so it respects GTK4 threading, `RefCell` reentrancy safety, i18n parity, icon bundling, and multi-distro `libadwaita v1_6` compatibility.
- Review and run all verification commands locally before submitting a PR.
- Keep documentation (`AGENTS.md`, `docs/`, `README.md`, `README.ru.md`) synchronized with behavioral changes.

## License

By contributing, you agree that your contributions will be dual-licensed under **MIT OR Apache-2.0**, matching `Cargo.toml`.
