# Installation & Build Guide (`agy-adwaita`)

This document covers prebuilt packages, runtime prerequisites, building from source, and assembling local `.rpm`, `.deb`, and Arch `.pkg.tar.zst` packages.

---

## 1. Runtime Prerequisites

Agy Desktop communicates with an external **ACP (Agent Client Protocol)** backend over stdio.

- **Recommended primary backend**: Google Antigravity CLI (`agy`) installed and authenticated (`agy acp --stdio`).
- **Alternative backends**: OpenCode (`opencode acp`) or any custom ACP-compatible agent binary configured in **Preferences → Agent**.
- **Optional offline UI preview**: Run `agy-adwaita --mock` to try the interface with the built-in mock ACP server without installing `agy`.
- **Optional helper utilities**:
  - `git` — enables the Git review panel, commit composer, diff hunks, worktrees, and PR creation.
  - `poppler-utils` / `poppler` (`pdftoppm`, `pdfinfo`) — enables PDF rendering in the Preview pane.

---

## 2. Prebuilt Packages (`x86_64` / `amd64`)

Prebuilt packages and `SHA256SUMS` are published on the [GitHub Releases](https://github.com/mrcook1e-ai/antigravity-adwaita/releases) page.

### System library requirements
Agy Desktop targets modern GNOME/GTK4 stacks:
- `gtk4 >= 4.16`
- `libadwaita >= 1.6`
- `gtksourceview5 >= 5.6`
- `vte-2.91-gtk4 >= 0.76`
- `webkitgtk-6.0 >= 2.46` (optional at compile time via `--no-default-features`)

Supported distributions: **Fedora 43 / 44 / 45**, **Ubuntu 26.04 LTS**, **Debian 13 (Trixie)**, and **Arch Linux**.

### Fedora (`.rpm`)

```bash
sudo dnf install ./agy-adwaita-0.3.0-1.fc45.x86_64.rpm
```

### Ubuntu 26.04 LTS / Debian 13 Trixie (`.deb`)

```bash
sudo apt install ./agy-adwaita_0.3.0-1~ubuntu26.04_amd64.deb
# or on Debian 13:
sudo apt install ./agy-adwaita_0.3.0-1~debian13_amd64.deb
```

### Arch Linux (`.pkg.tar.zst` or `PKGBUILD`)

```bash
# Option A: install prebuilt package
sudo pacman -U ./agy-adwaita-0.3.0-1-x86_64.pkg.tar.zst

# Option B: build locally with makepkg (place PKGBUILD and agy-adwaita.install in a clean directory)
makepkg -si
```

---

## 3. Building from Source

Requires a recent **Rust stable** toolchain (Rust edition 2024, `rustc >= 1.85`; install via [rustup.rs](https://rustup.rs/) if your distro ships an older compiler).

### Install Build Dependencies

#### Fedora 43–45
```bash
sudo dnf install \
  gcc pkgconf-pkg-config \
  gtk4-devel libadwaita-devel gtksourceview5-devel vte291-gtk4-devel \
  webkitgtk6.0-devel
```

#### Ubuntu 26.04 LTS / Debian 13 (Trixie)
```bash
sudo apt update
sudo apt install \
  build-essential pkg-config \
  libgtk-4-dev libadwaita-1-dev libgtksourceview-5-dev libvte-2.91-gtk4-dev \
  libwebkitgtk-6.0-dev
```

#### Arch Linux
```bash
sudo pacman -S --needed \
  base-devel rust pkgconf \
  gtk4 libadwaita gtksourceview5 vte4 webkitgtk-6.0 hicolor-icon-theme
```

### Compile and Run

```bash
git clone https://github.com/mrcook1e-ai/antigravity-adwaita.git
cd antigravity-adwaita

# Run unit and integration tests
cargo test --workspace --locked

# Build release binary
cargo build --release --locked -p agy-adwaita

# Launch
./target/release/agy-adwaita
```

### Building Without WebKitGTK6

If you do not want the `webkitgtk-6.0` dependency (the right-side HTML/localhost preview tab will gracefully disable while all native GTK4 features — chat, Markdown, code editor, diffs, Git, files, and VTE4 terminal — remain fully functional):

```bash
cargo build --release --locked -p agy-adwaita --no-default-features
```

### Optional: Faster Local Linking with `mold`

`.cargo/config.toml` is intentionally gitignored so builds work out of the box without extra linkers. To speed up incremental Rust linking locally, install `mold` and create `.cargo/config.toml`:

```toml
[target.x86_64-unknown-linux-gnu]
rustflags = ["-C", "link-arg=-fuse-ld=mold"]
```

---

## 4. Building Distro Packages Locally

All packaging scripts live under `packaging/` and read the version from `Cargo.toml`:

### Fedora RPM
```bash
sudo dnf install rpm-build desktop-file-utils appstream
./packaging/fedora/build-rpm.sh --output-dir=./dist
# Or build and immediately install/upgrade:
./packaging/fedora/build-rpm.sh --install
```

### Debian / Ubuntu DEB
```bash
sudo apt install dpkg-dev desktop-file-utils appstream
./packaging/debian/build-deb.sh ./dist
```

### Arch Linux Package (`.pkg.tar.zst`)
Run as a non-root user (`makepkg` refuses root):
```bash
./packaging/arch/build-arch.sh ./dist
```

---

## 5. Uninstall

- **Fedora**: `sudo dnf remove agy-adwaita`
- **Ubuntu / Debian**: `sudo apt remove agy-adwaita`
- **Arch Linux**: `sudo pacman -R agy-adwaita`

User configuration and local session state under `~/.config/agy-adwaita/` are preserved across upgrades and removals.
