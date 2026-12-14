#!/usr/bin/env bash
# Build an agy-adwaita Arch Linux .pkg.tar.zst from the current working tree.
#
# Usage: packaging/arch/build-arch.sh [output-dir]
# Must be invoked as a non-root user (makepkg refuses root).
set -euo pipefail

readonly PKG_NAME="agy-adwaita"
readonly REPO_NAME="antigravity-adwaita"

usage() {
    cat <<'EOF' >&2
Usage: packaging/arch/build-arch.sh [output-dir]

Stages the current repository working tree into an isolated temp directory,
runs makepkg, and writes the resulting .pkg.tar.zst, PKGBUILD,
agy-adwaita.install, and SHA256SUMS into output-dir (default: ./dist).
EOF
}

error() {
    echo "build-arch: error: $*" >&2
    exit 1
}

main() {
    if [ "$#" -gt 1 ]; then
        usage
        exit 64
    fi
    case "${1:-}" in
        -h|--help)
            usage
            exit 0
            ;;
    esac

    if [ "$(id -u)" -eq 0 ]; then
        error "makepkg refuses to run as root; run $0 as a non-root user"
    fi

    local output_dir="${1:-./dist}"
    if [[ "${output_dir}" != /* ]]; then
        output_dir="$(pwd -P)/${output_dir}"
    fi

    local script_dir repo_root
    script_dir="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
    repo_root="$(cd -- "${script_dir}/../.." && pwd)"

    local pkgbuild_src="${script_dir}/PKGBUILD"
    local install_src="${script_dir}/agy-adwaita.install"
    [ -f "${pkgbuild_src}" ] || error "PKGBUILD not found: ${pkgbuild_src}"
    [ -f "${install_src}" ] || error "install script not found: ${install_src}"

    for tool in git tar makepkg sha256sum awk find; do
        command -v "${tool}" >/dev/null 2>&1 || error "missing required tool: ${tool}"
    done

    local version
    version="$(awk -F'"' '/^version = "/ { print $2; exit }' "${repo_root}/Cargo.toml")"
    [ -n "${version}" ] || error "failed to read workspace version from Cargo.toml"
    grep -Fxq "pkgver=${version}" "${pkgbuild_src}" \
        || error "packaging/arch/PKGBUILD pkgver does not match Cargo.toml version (${version})"

    local topdir
    topdir="$(mktemp -d "${TMPDIR:-/tmp}/agy-adwaita-arch.XXXXXX")"
    trap "rm -rf -- $(printf '%q' "${topdir}")" EXIT
    trap 'exit 1' HUP INT TERM

    mkdir -p "${topdir}"/{pkgbuild,build,pkgdest,srcdest,srcpkgdest,logdest}

    echo "==> Staging source archive (${REPO_NAME}-${version})..."
    local stage="${topdir}/src/${REPO_NAME}-${version}"
    mkdir -p "${stage}"

    local file_list
    file_list="$(git -c "safe.directory=${repo_root}" -C "${repo_root}" ls-files -co --exclude-standard)" \
        || error "failed to enumerate repository files"

    local rel
    while IFS= read -r rel; do
        [ -n "${rel}" ] || continue
        case "${rel}" in
            target/*|dist/*|.git/*) continue ;;
        esac
        [ -f "${repo_root}/${rel}" ] || continue
        mkdir -p "${stage}/$(dirname "${rel}")"
        cp -a "${repo_root}/${rel}" "${stage}/${rel}"
    done <<< "${file_list}"

    tar -C "${topdir}/src" -czf \
        "${topdir}/pkgbuild/${REPO_NAME}-${version}.tar.gz" \
        "${REPO_NAME}-${version}"

    cp -a "${install_src}" "${topdir}/pkgbuild/agy-adwaita.install"
    awk -v repo="${REPO_NAME}" -v ver="${version}" '
        /^source=\(/ {
            printf "source=(\"%s-%s.tar.gz\")\n", repo, ver
            replaced = 1
            next
        }
        { print }
        END {
            if (!replaced) exit 1
        }
    ' "${pkgbuild_src}" > "${topdir}/pkgbuild/PKGBUILD" \
        || error "failed to rewrite temporary PKGBUILD source"

    echo "==> Running makepkg..."
    local -a makepkg_args=()
    if [ ! -t 0 ]; then
        makepkg_args+=(--noconfirm)
    fi
    (
        cd "${topdir}/pkgbuild"
        PKGEXT='.pkg.tar.zst' \
        BUILDDIR="${topdir}/build" \
        PKGDEST="${topdir}/pkgdest" \
        SRCDEST="${topdir}/srcdest" \
        SRCPKGDEST="${topdir}/srcpkgdest" \
        LOGDEST="${topdir}/logdest" \
        makepkg "${makepkg_args[@]}"
    )

    mkdir -p "${output_dir}"
    local -a pkgs=()
    mapfile -t pkgs < <(find "${topdir}/pkgdest" -maxdepth 1 -type f -name "${PKG_NAME}-${version}-*.pkg.tar.zst" | sort)
    if [ "${#pkgs[@]}" -ne 1 ]; then
        error "expected exactly one .pkg.tar.zst package, found ${#pkgs[@]}"
    fi
    local pkg_file="${pkgs[0]}"
    cp -f "${pkg_file}" "${pkgbuild_src}" "${install_src}" "${output_dir}/"

    (
        cd "${output_dir}"
        sha256sum "$(basename "${pkg_file}")" PKGBUILD agy-adwaita.install > SHA256SUMS
    )

    echo "==> Build complete:"
    ls -l "${output_dir}"
}

main "$@"
