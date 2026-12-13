#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd -- "${SCRIPT_DIR}/../.." && pwd)"

INSTALL_RPM=0
RELEASE_NUM=""
EXTRA_CARGO_ARGS=()

for arg in "$@"; do
    case "$arg" in
        --install)
            INSTALL_RPM=1
            ;;
        --release=*)
            RELEASE_NUM="${arg#*=}"
            ;;
        --no-default-features)
            EXTRA_CARGO_ARGS+=("--no-default-features")
            ;;
        -h|--help)
            cat <<'EOF'
Usage: packaging/rpm/build-rpm.sh [--install] [--release=N] [--no-default-features]

Builds target/release/agy-adwaita and packages a Fedora RPM into target/rpm/RPMS/.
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

echo "==> Building release binary (agy-adwaita ${PKG_VERSION}-${RELEASE_NUM})..."
cargo build --manifest-path "${REPO_ROOT}/Cargo.toml" --release --locked -p agy-adwaita "${EXTRA_CARGO_ARGS[@]}"

BIN_PATH="${REPO_ROOT}/target/release/agy-adwaita"
TOPDIR="${REPO_ROOT}/target/rpm"
rm -rf "${TOPDIR}/BUILD" "${TOPDIR}/BUILDROOT" "${TOPDIR}/RPMS"
mkdir -p "${TOPDIR}"/{BUILD,BUILDROOT,RPMS,SOURCES,SPECS,SRPMS}

echo "==> Packaging RPM with rpmbuild..."
rpmbuild -bb "${SCRIPT_DIR}/agy-adwaita.spec" \
    --define "_topdir ${TOPDIR}" \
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
