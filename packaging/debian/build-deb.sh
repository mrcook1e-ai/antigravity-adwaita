#!/usr/bin/env bash
# Build an agy-adwaita Debian / Ubuntu .deb package from the current workspace.
#
# Usage: packaging/debian/build-deb.sh [output-dir] [--release=N] [--no-default-features] [--skip-build]
set -euo pipefail

readonly PKG_NAME="agy-adwaita"
readonly APP_ID="io.github.agy.Desktop"

SCRIPT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd -- "${SCRIPT_DIR}/../.." && pwd)"

OUTPUT_DIR=""
PKG_REV="1"
SKIP_BUILD=0
EXTRA_CARGO_ARGS=()

usage() {
    cat <<'EOF' >&2
Usage: packaging/debian/build-deb.sh [output-dir] [--release=N] [--no-default-features] [--skip-build]

Builds target/release/agy-adwaita and packages a Debian/Ubuntu .deb into output-dir (default: ./dist).
Set DISTRO_TAG (e.g. ubuntu26.04 or debian13) to override automatic /etc/os-release detection.
EOF
}

error() {
    echo "build-deb: error: $*" >&2
    exit 1
}

detect_distro_tag() {
    if [ -n "${DISTRO_TAG:-}" ]; then
        printf '%s\n' "${DISTRO_TAG}"
        return
    fi
    if [ -r /etc/os-release ]; then
        local id="" version_id="" codename=""
        id="$(. /etc/os-release && printf '%s' "${ID:-}")"
        version_id="$(. /etc/os-release && printf '%s' "${VERSION_ID:-}")"
        codename="$(. /etc/os-release && printf '%s' "${VERSION_CODENAME:-}")"
        if [ -n "${id}" ] && [ -n "${version_id}" ]; then
            printf '%s%s\n' "${id}" "${version_id}"
            return
        elif [ -n "${id}" ] && [ -n "${codename}" ]; then
            printf '%s-%s\n' "${id}" "${codename}"
            return
        fi
    fi
    echo "linux"
}

for arg in "$@"; do
    case "$arg" in
        --release=*)
            PKG_REV="${arg#*=}"
            ;;
        --skip-build)
            SKIP_BUILD=1
            ;;
        --no-default-features)
            EXTRA_CARGO_ARGS+=("--no-default-features")
            ;;
        -h|--help)
            usage
            exit 0
            ;;
        -*)
            error "unknown option: $arg"
            ;;
        *)
            if [ -n "${OUTPUT_DIR}" ]; then
                error "unexpected extra positional argument: $arg"
            fi
            OUTPUT_DIR="$arg"
            ;;
    esac
done

if [ -z "${OUTPUT_DIR}" ]; then
    OUTPUT_DIR="${REPO_ROOT}/dist"
elif [[ "${OUTPUT_DIR}" != /* ]]; then
    OUTPUT_DIR="$(pwd -P)/${OUTPUT_DIR}"
fi

for tool in cargo dpkg dpkg-deb dpkg-shlibdeps install sha256sum awk; do
    command -v "$tool" >/dev/null 2>&1 || error "missing required tool: $tool"
done

PKG_VERSION="$(awk -F'"' '/^version = "/ { print $2; exit }' "${REPO_ROOT}/Cargo.toml")"
[ -n "${PKG_VERSION}" ] || error "failed to read workspace version from Cargo.toml"

ARCH="$(dpkg --print-architecture)"
DISTRO_TAG_RESOLVED="$(detect_distro_tag)"
[[ "${DISTRO_TAG_RESOLVED}" =~ ^[a-z0-9.+~-]+$ ]] || error "invalid DISTRO_TAG '${DISTRO_TAG_RESOLVED}'"

DEB_VERSION="${PKG_VERSION}-${PKG_REV}~${DISTRO_TAG_RESOLVED}"
BIN_PATH="${REPO_ROOT}/target/release/agy-adwaita"

if [ "${SKIP_BUILD}" -eq 0 ]; then
    echo "==> Building release binary (${PKG_NAME} ${DEB_VERSION}, ${ARCH})..."
    cargo build --manifest-path "${REPO_ROOT}/Cargo.toml" --release --locked -p agy-adwaita "${EXTRA_CARGO_ARGS[@]}"
elif [ ! -x "${BIN_PATH}" ]; then
    error "--skip-build was set, but ${BIN_PATH} does not exist or is not executable"
fi

TOPDIR="$(mktemp -d "${TMPDIR:-/tmp}/agy-adwaita-deb.XXXXXX")"
trap 'rm -rf -- "${TOPDIR}"' EXIT
trap 'exit 1' HUP INT TERM

PKGROOT="${TOPDIR}/pkgroot"
mkdir -p "${PKGROOT}/DEBIAN"

echo "==> Staging package tree..."
install -Dm755 "${BIN_PATH}" "${PKGROOT}/usr/bin/agy-adwaita"
install -Dm644 "${REPO_ROOT}/crates/agy-adwaita/data/${APP_ID}.desktop" \
    "${PKGROOT}/usr/share/applications/${APP_ID}.desktop"
install -Dm644 "${REPO_ROOT}/crates/agy-adwaita/data/${APP_ID}.metainfo.xml" \
    "${PKGROOT}/usr/share/metainfo/${APP_ID}.metainfo.xml"

for variant in "${APP_ID}.svg" "${APP_ID}-dark.svg" "${APP_ID}-light.svg" "${APP_ID}-mono.svg" "${APP_ID}-bare.svg"; do
    install -Dm644 "${REPO_ROOT}/crates/agy-adwaita/data/icons/hicolor/scalable/apps/${variant}" \
        "${PKGROOT}/usr/share/icons/hicolor/scalable/apps/${variant}"
done

install -Dm644 "${REPO_ROOT}/crates/agy-adwaita/data/icons/hicolor/symbolic/apps/${APP_ID}-symbolic.svg" \
    "${PKGROOT}/usr/share/icons/hicolor/symbolic/apps/${APP_ID}-symbolic.svg"

install -Dm644 "${REPO_ROOT}/README.md" \
    "${PKGROOT}/usr/share/doc/${PKG_NAME}/README.md"
install -Dm644 "${REPO_ROOT}/LICENSE-MIT" \
    "${PKGROOT}/usr/share/licenses/${PKG_NAME}/LICENSE-MIT"
install -Dm644 "${REPO_ROOT}/LICENSE-APACHE" \
    "${PKGROOT}/usr/share/licenses/${PKG_NAME}/LICENSE-APACHE"
install -Dm644 "${REPO_ROOT}/crates/agy-adwaita/data/icons/TABLER_LICENSE.txt" \
    "${PKGROOT}/usr/share/licenses/${PKG_NAME}/TABLER_LICENSE.txt"

cat > "${PKGROOT}/usr/share/doc/${PKG_NAME}/copyright" <<'EOF'
Format: https://www.debian.org/doc/packaging-manuals/copyright-format/1.0/
Upstream-Name: agy-adwaita
Source: https://github.com/mrcook1e-ai/antigravity-adwaita

Files: *
Copyright: 2026 Agy Desktop Contributors
License: MIT or Apache-2.0
 Full license texts are installed under /usr/share/licenses/agy-adwaita/.

Files: crates/agy-adwaita/data/icons/*
Copyright: Paweł Kuna / Tabler Icons contributors
License: MIT
 See /usr/share/licenses/agy-adwaita/TABLER_LICENSE.txt.
EOF

if command -v desktop-file-validate >/dev/null 2>&1; then
    desktop-file-validate "${PKGROOT}/usr/share/applications/${APP_ID}.desktop"
fi
if command -v appstreamcli >/dev/null 2>&1; then
    appstreamcli validate --no-net "${PKGROOT}/usr/share/metainfo/${APP_ID}.metainfo.xml"
fi

echo "==> Computing shared library dependencies via dpkg-shlibdeps..."
mkdir -p "${TOPDIR}/shlib/debian"
cat > "${TOPDIR}/shlib/debian/control" <<EOF
Source: ${PKG_NAME}

Package: ${PKG_NAME}
Architecture: ${ARCH}
EOF

SHLIBS="$(
    cd "${TOPDIR}/shlib"
    dpkg-shlibdeps -O "${PKGROOT}/usr/bin/agy-adwaita" | sed -n 's/^shlibs:Depends=//p'
)"

if [ -n "${SHLIBS}" ]; then
    DEPENDS="${SHLIBS}, hicolor-icon-theme"
else
    DEPENDS="hicolor-icon-theme"
fi

INSTALLED_SIZE="$(du -sk "${PKGROOT}/usr" | awk '{ print $1 }')"

cat > "${PKGROOT}/DEBIAN/control" <<EOF
Package: ${PKG_NAME}
Version: ${DEB_VERSION}
Section: devel
Priority: optional
Architecture: ${ARCH}
Installed-Size: ${INSTALLED_SIZE}
Maintainer: Agy Desktop Contributors <https://github.com/mrcook1e-ai/antigravity-adwaita>
Homepage: https://github.com/mrcook1e-ai/antigravity-adwaita
Depends: ${DEPENDS}
Recommends: git, poppler-utils
Description: Native GTK4 / Libadwaita desktop client for Google Antigravity (agy acp)
 Fast native Linux desktop client built with Rust, GTK4, and Libadwaita for
 Google Antigravity (agy acp), OpenCode, and other Agent Client Protocol (ACP)
 coding agents. Supports streaming Markdown, thinking blocks, interactive Git
 diffs, Swarm and subagent monitoring, integrated VTE4 terminal, file explorer,
 and WebKitGTK6 preview.
EOF

install -Dm755 "${SCRIPT_DIR}/postinst" "${PKGROOT}/DEBIAN/postinst"
install -Dm755 "${SCRIPT_DIR}/postrm" "${PKGROOT}/DEBIAN/postrm"

mkdir -p "${OUTPUT_DIR}"
DEB_FILE="${OUTPUT_DIR}/${PKG_NAME}_${DEB_VERSION}_${ARCH}.deb"

echo "==> Assembling ${DEB_FILE}..."
dpkg-deb --root-owner-group --build "${PKGROOT}" "${DEB_FILE}"

(
    cd "${OUTPUT_DIR}"
    sha256sum "$(basename "${DEB_FILE}")" > SHA256SUMS
)

echo "==> Built DEB: ${DEB_FILE}"
dpkg-deb --info "${DEB_FILE}"
dpkg-deb --contents "${DEB_FILE}"
