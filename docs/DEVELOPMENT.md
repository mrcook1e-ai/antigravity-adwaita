# Developer Cookbook (`agy-adwaita`)

This guide covers common development workflows for both human contributors and AI coding agents. For architectural invariants and the full module map, see [../AGENTS.md](../AGENTS.md) and [ARCHITECTURE.md](ARCHITECTURE.md).

---

## 1. Fast Inner Loop (Offline UI Development)

Use `--mock` to launch the full GUI against the deterministic in-process mock ACP server (`crates/agy-acp/src/mock.rs`) — no `agy` CLI installation, network access, or Google quota required:

```bash
cargo run -p agy-adwaita -- --mock
```

Useful CLI flags during development (defined in `crates/agy-adwaita/src/state/settings/launch.rs`):

| Flag | Purpose |
| --- | --- |
| `--mock` | Connect to the built-in mock ACP server instead of spawning `agy acp`. |
| `--cwd <path>` | Override initial workspace directory. |
| `--wire-log <path>` | Record redacted JSON-RPC 2.0 ACP frames to a file for protocol debugging. |
| `--sandbox` / `--no-sandbox` | Override sandbox flag passed to `agy acp`. |
| `--direct` / `--system-proxy` / `--proxy <url>` / `--proxy-pool` | Override outbound proxy settings. |

Enable structured debug logging via `RUST_LOG`:

```bash
RUST_LOG=agy_adwaita=debug,agy_acp=debug cargo run -p agy-adwaita -- --mock
```

---

## 2. Adding or Updating Localized Strings (`i18n`)

Agy Desktop ships with built-in **English (`en`)**, **Russian (`ru`)**, and **Simplified Chinese (`zh_cn`)** catalogs embedded at compile time via `include_str!` (`crates/agy-adwaita/src/i18n.rs`).

Catalog files live under `crates/agy-adwaita/data/i18n/<domain>/<lang>.json`:
- `common` — shared verbs, errors, connection states, time units
- `chat` — timeline, thoughts, tools, swarm cards, permissions, recaps
- `shell` — main window, sidebar, inbox, composer, command palette, stats window
- `prefs` — 5-page Preferences dialog
- `preview` — right workspace (Files, Git, Terminal, Viewer, Agent panel)

### Steps
1. Add the key to **all three** files (`en.json`, `ru.json`, `zh_cn.json`) in the matching domain.
2. Reference it in Rust via `crate::i18n::t("domain.section.key")` or `crate::i18n::t_fmt("domain.section.key", &[("count", &n.to_string())])`.
3. Verify parity across all locales:

```bash
cargo test -p agy-adwaita i18n::
```

---

## 3. Adding a Bundled Symbolic Icon

All UI icons are embedded directly in the binary via `gio::Resource` so the UI looks consistent across GNOME, KDE, Hyprland, Sway, and minimal window managers regardless of host icon themes.

### Steps
1. Take an outline SVG from [Tabler Icons](https://github.com/tabler/tabler-icons) (MIT), convert strokes to filled `<path fill="#222222">` geometry, and save it as:
   `crates/agy-adwaita/data/icons/hicolor/scalable/actions/agy-<name>-symbolic.svg`
2. Add the `<file>` entry to `crates/agy-adwaita/data/icons/resources.gresource.xml`.
3. Add `"agy-<name>-symbolic"` to `BUNDLED_SYMBOLIC_ICONS` in `crates/agy-adwaita/src/icons.rs`.
4. Verify icon registration and coverage:

```bash
cargo test -p agy-adwaita icons::
```

---

## 4. Headless Visual Regression & Screenshot Testing

`crates/agy-adwaita/src/ux_audit.rs` renders real GTK4/Libadwaita widgets using `gtk::WidgetPaintable` and `gsk::CairoRenderer` against `gtk4-broadwayd`, producing deterministic Light and Dark PNG screenshots without needing an interactive Wayland/X11 session.

```bash
# Full UX audit suite (start screen, chat/swarm, cards, preview panels, stats, icons)
gtk4-broadwayd -p 8915 :15 &
BWPID=$!
sleep 0.5
GDK_BACKEND=broadway BROADWAY_DISPLAY=:15 AGY_UX_AUDIT_DIR=/tmp/agy-ux-audit \
  cargo test -p agy-adwaita ux_audit::capture_all_ux_screenshots -- --ignored --nocapture
kill $BWPID 2>/dev/null || true

# All 5 Preferences pages (Dark + Light)
gtk4-broadwayd -p 8915 :15 &
BWPID=$!
sleep 0.5
GDK_BACKEND=broadway BROADWAY_DISPLAY=:15 AGY_UX_AUDIT_DIR=/tmp/agy-ux-audit \
  cargo test -p agy-adwaita ux_audit::capture_preferences_screenshots -- --ignored --nocapture
kill $BWPID 2>/dev/null || true

# Regenerate curated README showcase screenshots in assets/screenshots/
gtk4-broadwayd -p 8915 :15 &
BWPID=$!
sleep 0.5
GDK_BACKEND=broadway BROADWAY_DISPLAY=:15 \
  cargo test -p agy-adwaita ux_audit::capture_readme_screenshots -- --ignored --nocapture
kill $BWPID 2>/dev/null || true
```

---

## 5. Extending the ACP Protocol Layer (`crates/agy-acp`)

Because `agy-acp` has zero GTK dependencies, protocol work compiles and tests in under a second:

```bash
cargo test -p agy-acp
```

Guidelines when adding new ACP methods or `SessionUpdate` variants:
1. Add types to `crates/agy-acp/src/protocol.rs` with `#[serde(rename_all = "camelCase")]`, `snake_case` aliases where `agy acp` varies, and `#[serde(flatten)] pub extra: Map<String, Value>` on structs.
2. Expose the method on `AcpClient` (`crates/agy-acp/src/client.rs`).
3. Add deterministic mock behavior in `crates/agy-acp/src/mock.rs` and an integration test in `crates/agy-acp/tests/acp_integration.rs`.
4. Forward the event through `crates/agy-adwaita/src/runtime/acp_bridge.rs` into `ui/window/acp_events.rs`.
5. Document the new method/notification in [ACP_PROTOCOL_MAP.md](ACP_PROTOCOL_MAP.md).

---

## 6. Release Checklist

1. Bump version in:
   - `Cargo.toml` (`[workspace.package] version`) and refresh `Cargo.lock` (`cargo check --workspace`)
   - `packaging/fedora/agy-adwaita.spec` (`_pkg_version` + `%changelog`)
   - `packaging/arch/PKGBUILD` (`pkgver`, reset `pkgrel=1`)
   - `crates/agy-adwaita/data/io.github.agy.Desktop.metainfo.xml` (`<releases>`)
2. Update `CHANGELOG.md`.
3. Run the full verification matrix from [../AGENTS.md](../AGENTS.md#2-mandatory-build-test-and-verification-commands).
4. Push a `vX.Y.Z` tag — `.github/workflows/release.yml` automatically builds and validates Fedora RPMs, Ubuntu/Debian DEBs, and Arch `.pkg.tar.zst` + `PKGBUILD`, generates unified `SHA256SUMS`, and publishes the GitHub Release.
