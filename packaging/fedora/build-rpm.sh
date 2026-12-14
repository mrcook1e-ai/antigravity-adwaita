#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd -- "${SCRIPT_DIR}/../.." && pwd)"

INSTALL_RPM=0
SKIP_BUILD=0
RELEASE_NUM=""
OUTPUT_DIR=""
EXTRA_CARGO_ARGS=()

for arg in "$@"; do
    case "$arg" in
        --install)
            INSTALL_RPM=1
            ;;
        --skip-build)
            SKIP_BUILD=1
            ;;
        --release=*)
            RELEASE_NUM="${arg#*=}"
            ;;
        --output-dir=*)
            OUTPUT_DIR="${arg#*=}"
            ;;
        --no-default-features)
            EXTRA_CARGO_ARGS+=("--no-default-features")
            ;;
        -h|--help)
            cat <<'EOF'
Usage: packaging/fedora/build-rpm.sh [--install] [--release=N] [--output-dir=DIR] [--no-default-features] [--skip-build]

Builds target/release/agy-adwaita and packages a Fedora RPM into target/rpm/RPMS/.
Pass --output-dir=DIR to copy the resulting .rpm and SHA256SUMS into DIR.
Pass --install to install/upgrade the resulting RPM via sudo dnf.
EOF
            exit 0
            ;;
        *)
            echo "Unknown argument: $arg" >&2
            exit 1
            ;;
    esac
done

PKG_VERSION="$(awk -F'"' '/^version = "/ { print $2; exit }' "${REPO_ROOT}/Cargo.toml")"
if [ -z "${PKG_VERSION}" ]; then
    echo "Failed to read workspace version from Cargo.toml" >&2
    exit 1
fi

if [ -z "${RELEASE_NUM}" ]; then
    if git -C "${REPO_ROOT}" rev-parse --short HEAD >/dev/null 2>&1; then
        SHORT_SHA="$(git -C "${REPO_ROOT}" rev-parse --short HEAD)"
        RELEASE_NUM="1.git${SHORT_SHA}"
    else
        RELEASE_NUM="1"
    fi
fi

BIN_PATH="${REPO_ROOT}/target/release/agy-adwaita"
if [ "${SKIP_BUILD}" -eq 0 ]; then
    echo "==> Building release binary (agy-adwaita ${PKG_VERSION}-${RELEASE_NUM})..."
    cargo build --manifest-path "${REPO_ROOT}/Cargo.toml" --release --locked -p agy-adwaita "${EXTRA_CARGO_ARGS[@]}"
elif [ ! -x "${BIN_PATH}" ]; then
    echo "ERROR: --skip-build was set, but ${BIN_PATH} does not exist or is not executable." >&2
    exit 1
fi

TOPDIR="${REPO_ROOT}/target/rpm"
rm -rf "${TOPDIR}/BUILD" "${TOPDIR}/BUILDROOT" "${TOPDIR}/RPMS" "${TOPDIR}/TMP"
mkdir -p "${TOPDIR}"/{BUILD,BUILDROOT,RPMS,SOURCES,SPECS,SRPMS,TMP}

echo "==> Packaging RPM with rpmbuild..."
rpmbuild -bb "${SCRIPT_DIR}/agy-adwaita.spec" \
    --define "_topdir ${TOPDIR}" \
    --define "_tmppath ${TOPDIR}/TMP" \
    --define "_src_root ${REPO_ROOT}" \
    --define "_bin_path ${BIN_PATH}" \
    --define "_pkg_version ${PKG_VERSION}" \
    --define "_pkg_release ${RELEASE_NUM}"

RPM_FILE="$(find "${TOPDIR}/RPMS" -name "agy-adwaita-${PKG_VERSION}-*.rpm" -type f | head -n 1)"
if [ -z "${RPM_FILE}" ] || [ ! -f "${RPM_FILE}" ]; then
    echo "ERROR: Built RPM not found under ${TOPDIR}/RPMS" >&2
    exit 1
fi

echo "==> Built RPM: ${RPM_FILE}"
rpm -qlp "${RPM_FILE}"

if [ -n "${OUTPUT_DIR}" ]; then
    mkdir -p "${OUTPUT_DIR}"
    cp -f "${RPM_FILE}" "${OUTPUT_DIR}/"
    (
        cd "${OUTPUT_DIR}"
        sha256sum "$(basename "${RPM_FILE}")" > SHA256SUMS
    )
    echo "==> Copied RPM and SHA256SUMS to ${OUTPUT_DIR}"
fi

if [ "${INSTALL_RPM}" -eq 1 ]; then
    echo "==> Installing RPM into system via dnf..."
    BUILT_NEVR="$(rpm -qp --qf '%{NAME}-%{VERSION}-%{RELEASE}\n' "${RPM_FILE}")"
    if rpm -q "${BUILT_NEVR}" >/dev/null 2>&1; then
        sudo dnf reinstall -y "${RPM_FILE}"
    else
        sudo dnf install -y "${RPM_FILE}"
    fi
    rpm -qi agy-adwaita
fi
