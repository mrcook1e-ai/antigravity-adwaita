%global debug_package %{nil}
%global app_id io.github.agy.Desktop

%{!?_pkg_version:%global _pkg_version 0.3.2}
%{!?_pkg_release:%global _pkg_release 1}

Name:           agy-adwaita
Version:        %{_pkg_version}
Release:        %{_pkg_release}%{?dist}
Summary:        Native GTK4 / Libadwaita desktop client for Google Antigravity (agy acp)

License:        MIT OR Apache-2.0
URL:            https://github.com/mrcook1e-ai/antigravity-adwaita

Requires:       hicolor-icon-theme
Recommends:     poppler-utils
Recommends:     git

%description
Native Linux desktop client built with Rust, GTK4, and Libadwaita for Google
Antigravity (agy acp), OpenCode, and other Agent Client Protocol (ACP) coding
agents. Supports streaming Markdown, thinking blocks, interactive Git diffs,
Swarm & subagent monitoring, integrated VTE4 terminal, file explorer, and
WebKitGTK6 preview.

%prep
# Built directly from the local Cargo workspace via packaging/fedora/build-rpm.sh.

%build
if [ -z "%{?_src_root}" ] || [ ! -x "%{?_bin_path}" ]; then
    echo "ERROR: Build via packaging/fedora/build-rpm.sh (requires _src_root and _bin_path)." >&2
    exit 1
fi

%install
rm -rf %{buildroot}

install -Dm755 "%{_bin_path}" "%{buildroot}%{_bindir}/agy-adwaita"

install -Dm644 "%{_src_root}/crates/agy-adwaita/data/%{app_id}.desktop" \
    "%{buildroot}%{_datadir}/applications/%{app_id}.desktop"

install -Dm644 "%{_src_root}/crates/agy-adwaita/data/%{app_id}.metainfo.xml" \
    "%{buildroot}%{_datadir}/metainfo/%{app_id}.metainfo.xml"

for variant in "%{app_id}.svg" "%{app_id}-dark.svg" "%{app_id}-light.svg" "%{app_id}-mono.svg" "%{app_id}-bare.svg"; do
    install -Dm644 "%{_src_root}/crates/agy-adwaita/data/icons/hicolor/scalable/apps/${variant}" \
        "%{buildroot}%{_datadir}/icons/hicolor/scalable/apps/${variant}"
done

install -Dm644 "%{_src_root}/crates/agy-adwaita/data/icons/hicolor/symbolic/apps/%{app_id}-symbolic.svg" \
    "%{buildroot}%{_datadir}/icons/hicolor/symbolic/apps/%{app_id}-symbolic.svg"

install -Dm644 "%{_src_root}/README.md" \
    "%{buildroot}%{_docdir}/%{name}/README.md"

install -Dm644 "%{_src_root}/LICENSE-MIT" \
    "%{buildroot}%{_licensedir}/%{name}/LICENSE-MIT"
install -Dm644 "%{_src_root}/LICENSE-APACHE" \
    "%{buildroot}%{_licensedir}/%{name}/LICENSE-APACHE"
install -Dm644 "%{_src_root}/crates/agy-adwaita/data/icons/TABLER_LICENSE.txt" \
    "%{buildroot}%{_licensedir}/%{name}/TABLER_LICENSE.txt"

%check
desktop-file-validate "%{buildroot}%{_datadir}/applications/%{app_id}.desktop"
appstreamcli validate --no-net "%{buildroot}%{_datadir}/metainfo/%{app_id}.metainfo.xml"

%files
%license %{_licensedir}/%{name}/LICENSE-MIT
%license %{_licensedir}/%{name}/LICENSE-APACHE
%license %{_licensedir}/%{name}/TABLER_LICENSE.txt
%doc %{_docdir}/%{name}/README.md
%{_bindir}/agy-adwaita
%{_datadir}/applications/%{app_id}.desktop
%{_datadir}/metainfo/%{app_id}.metainfo.xml
%{_datadir}/icons/hicolor/scalable/apps/%{app_id}.svg
%{_datadir}/icons/hicolor/scalable/apps/%{app_id}-dark.svg
%{_datadir}/icons/hicolor/scalable/apps/%{app_id}-light.svg
%{_datadir}/icons/hicolor/scalable/apps/%{app_id}-mono.svg
%{_datadir}/icons/hicolor/scalable/apps/%{app_id}-bare.svg
%{_datadir}/icons/hicolor/symbolic/apps/%{app_id}-symbolic.svg

%changelog
* Mon Dec 14 2026 Agy Desktop Contributors - 0.3.2-1
- Decode percent-encoded UTF-8 and file:// ACP session cwd paths so non-ASCII and space-containing project chats bucket reliably

* Mon Dec 14 2026 Agy Desktop Contributors - 0.3.1-1
- Fix SIGSEGV in vte_terminal_set_pty(NULL) on terminal tab close/restart (vte291-gtk4 0.84.x)
- Default agy acp to single-process mode (opt-in --process-per-session in Preferences)
- Add GitHub Releases auto-updater with SHA-256 verification and native package install

* Mon Dec 14 2026 Agy Desktop Contributors - 0.3.0-5
- Unify multi-distro packaging layout and ship MIT/Apache-2.0 licenses

* Sun Dec 13 2026 Agy Desktop Contributors - 0.3.0-4
- Rebuild squircle app icon variants in authentic ColloidApps 64x64 style

* Sun Dec 13 2026 Agy Desktop Contributors - 0.3.0-1
- Initial Fedora RPM package for Agy Desktop (agy-adwaita)
