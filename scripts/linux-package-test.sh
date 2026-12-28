#!/bin/sh
# linux-package-test.sh PACKAGE: validates packages in a disposable container.
set -eu
fail() { echo "linux-package-test: $*" >&2; exit 1; }
[ "$#" -eq 1 ] || fail "expected one absolute package path"
package=$1
case $package in /*) ;; *) fail "package path must be absolute" ;; esac
[ -f "$package" ] || fail "no package $package"
[ -e /.dockerenv ] || [ -e /run/.containerenv ] || fail "use a disposable container"
[ "$(id -u)" -eq 0 ] || fail "container package tests need root"
case $package in
    *.AppImage)
        version=${package##*/}
        version=${version#Loomterm-}
        version=${version%-linux-*.AppImage}
        ;;
    *.deb) version=$(dpkg-deb -f "$package" Version) ;;
    *.rpm) version=$(rpm -qp --qf '%{VERSION}' "$package") ;;
esac
case $version in ''|*[!0-9.]*) fail "unsupported package version $version" ;; esac
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
app_id=io.loomterm.Loomterm

test_user() {
    id -u ci >/dev/null 2>&1 || useradd --create-home ci
}

seed_config() {
    config=/home/ci/.config/Loomterm/settings.json
    [ ! -e "$config" ] || fail "refusing to replace an existing settings file"
    mkdir -p "$(dirname "$config")"
    printf '%s\n' '{"check_updates":false}' > "$config"
    sha256sum "$config" > "$work/settings.sha256"
}

gui_test() {
    [ "${LINUX_GUI_TEST:-0}" = 1 ] || return 0
    echo "linux-package-test: GUI uses Mesa software OpenGL under Xvfb"
    runuser -u ci -- env LINUX_TEST_OUTPUT="${LINUX_TEST_OUTPUT:-/tmp}" \
        LOOMTERM_TEST_CLI="${LINUX_TEST_CLI:-/usr/bin/loomterm}" \
        LIBGL_ALWAYS_SOFTWARE=1 VK_ICD_FILENAMES=/dev/null \
        xvfb-run -a -s '-screen 0 1600x1000x24' \
        python3 "$(dirname "$0")/linux-gui-test.py" "$@"
}

service_test() (
    root=$(runuser -u ci -- mktemp -d)
    cli=$1
    updater=$2
    service=$3
    package_version=$4
    trap 'rm -rf "$root"' EXIT
    # Keep one enrolled shell as the direct parent of the packaged CLI. A
    # timeout wrapper around each CLI would correctly fail parent validation.
    if ! runuser -u ci -- timeout 90s /bin/sh -s -- "$root" "$cli" "$updater" "$service" "$package_version" <<'SERVICE_TEST'
set -eu
root=$1
cli=$2
updater=$3
service=$4
package_version=$5
"$service" --launcher-identity > "$root/.owner.json"
run_cli() { "$cli" --json --data-root "$root" "$@"; }
trap 'run_cli service stop --terminate >/dev/null 2>&1 || :' EXIT
if ! run_cli new --wait --timeout 20s -- /bin/sh -c 'printf SERVICE_TEST_OK' > "$root/cli-new.json" 2>&1; then
    cat "$root/cli-new.json" >&2
    echo "linux-package-test: packaged CLI failed to start the Service at $cli" >&2
    exit 1
fi
if ! run_cli service status > "$root/service-status.json" 2>&1; then
    cat "$root/service-status.json" >&2
    echo "linux-package-test: packaged CLI could not query the Service at $cli" >&2
    exit 1
fi
attempt=0
while ! run_cli service stop --if-idle > "$root/service-stop.json" 2>&1; do
    if ! grep -q '"code":"Busy"' "$root/service-stop.json" || [ "$attempt" -ge 50 ]; then
        cat "$root/service-stop.json" >&2
        echo 'linux-package-test: packaged Service did not become idle' >&2
        exit 1
    fi
    attempt=$((attempt + 1))
    sleep 0.1
done
grep -q 'SERVICE_TEST_OK' "$root/cli-new.json" || { echo 'linux-package-test: packaged CLI did not receive shell output' >&2; exit 1; }
update=$("$updater" check "$package_version" "https://example.invalid/Loomterm-$package_version.tar.gz" 0000000000000000000000000000000000000000000000000000000000000000)
printf '%s\n' "$update" | grep -q '"status":"checked"' || { echo 'linux-package-test: packaged updater rejected the release guide' >&2; exit 1; }
echo 'PASSED: packaged Service started by enrolled CLI, answered status and stopped'
SERVICE_TEST
    then
        fail "packaged Service smoke test failed at $cli"
    fi
)

payload() {
    root=$1
    for command in loomterm-desktop loomterm-service loomterm loomterm-updater; do
        executable="$root/usr/bin/$command"
        [ -x "$executable" ] || fail "missing executable: $executable"
        ldd "$executable" > "$work/ldd"
        cat "$work/ldd"
        if grep -q 'not found' "$work/ldd"; then fail "unresolved ELF dependency: $executable"; fi
    done
    desktop="$root/usr/share/applications/$app_id.desktop"
    [ -f "$desktop" ] || fail "missing desktop entry"
    if ! desktop-file-validate "$desktop"; then
        fail "invalid desktop entry: $desktop"
    fi
    [ -s "$root/usr/share/icons/hicolor/scalable/apps/$app_id.svg" ] || fail "missing icon"
    [ -s "$root/usr/share/doc/loomterm/copyright" ] || fail "missing license"
    [ -s "$root/usr/share/doc/loomterm/THIRD-PARTY-LICENSES.txt" ] || fail "missing dependency license notices"
    [ -s "$root/usr/share/man/man1/loomterm.1.gz" ] || fail "missing manual page"
    grep -q 'MIT License' "$root/usr/share/doc/loomterm/copyright" || fail "missing MIT license text"
    grep -q 'SunSoft' "$root/usr/share/doc/loomterm/libX11-lcUniConv" || fail "missing libX11's notice for the decoder's tables"
    freetype_license="$root/usr/share/doc/loomterm/FreeType-LICENSE.txt"
    [ -s "$freetype_license" ] || fail "missing FreeType license"
    grep -q 'The FreeType Project LICENSE' "$freetype_license" || fail "missing FreeType license text"
}

case $package in
    *.AppImage)
        [ -x "$package" ] || fail "AppImage is not executable"
        magic=$(od -An -tx1 -j8 -N3 "$package" | tr -d ' \n')
        [ "$magic" = 414902 ] || fail "not a type 2 AppImage"
        file "$package"
        cd "$work"
        "$package" --appimage-extract > extract.log
        [ -x squashfs-root/AppRun ] || fail "missing AppRun"
        [ -f "squashfs-root/$app_id.desktop" ] || fail "missing root desktop entry"
        [ -s "squashfs-root/$app_id.svg" ] || fail "missing root icon"
        payload "$work/squashfs-root"
        chmod 755 "$work"
        test_user
        service_test "$work/squashfs-root/usr/bin/loomterm" "$work/squashfs-root/usr/bin/loomterm-updater" "$work/squashfs-root/usr/bin/loomterm-service" "$version"
        seed_config
        install -m755 "$package" "$work/portable.AppImage"
        LINUX_TEST_CLI="$work/squashfs-root/usr/bin/loomterm" gui_test "$work/portable.AppImage" --appimage-extract-and-run
        sha256sum -c "$work/settings.sha256"
        rm "$work/portable.AppImage"
        [ ! -e "$work/portable.AppImage" ] || fail "portable copy remains after removal"
        sha256sum -c "$work/settings.sha256"
        echo "PASSED: AppImage type, permissions, extraction, payload, license and ELF dependencies"
        echo "PASSED: AppImage portable copy, removal and settings preservation"
        [ "${LINUX_GUI_TEST:-0}" = 1 ] || echo "NOT TESTED: AppImage GUI launch"
        echo "NOT TESTED: Wayland in this container"
        exit 0
        ;;
    *.deb)
        export DEBIAN_FRONTEND=noninteractive
        [ "$(dpkg-deb -f "$package" Package)" = loomterm ] || fail "wrong DEB package name"
        [ "$(dpkg-deb -f "$package" Architecture)" = amd64 ] || fail "wrong DEB architecture"
        dpkg-deb --info "$package"
        dpkg-deb --contents "$package"
        if dpkg-query -W -f='${db:Status-Status}' loomterm 2>/dev/null | grep -qx installed; then
            fail "use a clean container without Loomterm installed"
        fi
        printf '%s\n' 'path-include=/usr/share/doc/loomterm/*' \
            'path-include=/usr/share/man/man1/loomterm.1.gz' \
            > /etc/dpkg/dpkg.cfg.d/zz-loomterm-package-test
        apt-get update -o APT::Update::Error-Mode=any -o Acquire::Retries=3
        apt-get install -y --no-install-recommends ca-certificates desktop-file-utils
        ;;
    *.rpm)
        [ "$(rpm -qp --qf '%{NAME}' "$package")" = loomterm ] || fail "wrong RPM package name"
        [ "$(rpm -qp --qf '%{ARCH}' "$package")" = x86_64 ] || fail "wrong RPM architecture"
        rpm -qpi "$package"
        rpm -qpl "$package"
        rpm -qpR "$package"
        if rpm -q loomterm >/dev/null 2>&1; then fail "use a clean container"; fi
        dnf install -y --setopt=install_weak_deps=False desktop-file-utils shadow-utils util-linux
        ;;
    *) fail "unsupported package format: $package" ;;
esac

test_user
seed_config

case $package in
    *.deb)
        version=$(dpkg-deb -f "$package" Version)
        case $version in ''|*[!0-9.]*) fail "unsupported DEB fixture version $version" ;; esac
        older_version=$version~packaging-test
        dpkg --compare-versions "$older_version" lt "$version" || fail "fixture must sort before target"
        dpkg-deb -R "$package" "$work/older"
        sed "s/^Version: .*/Version: $older_version/" "$work/older/DEBIAN/control" > "$work/control"
        mv "$work/control" "$work/older/DEBIAN/control"
        dpkg-deb --root-owner-group --build "$work/older" "$work/older.deb"
        apt-get install -y --no-install-recommends "$work/older.deb"
        [ "$(dpkg-query -W -f='${Version}' loomterm)" = "$older_version" ] || fail "fixture was not installed"
        sha256sum -c "$work/settings.sha256"
        apt-get install -y --no-install-recommends "$package"
        [ "$(dpkg-query -W -f='${Version}' loomterm)" = "$version" ] || fail "target version was not installed"
        update-alternatives --list x-terminal-emulator | grep -Fx /usr/bin/loomterm-desktop >/dev/null || fail "missing terminal alternative"
        echo "PASSED: DEB metadata-only upgrade fixture, $older_version to $version"
        ;;
    *.rpm) dnf install -y --setopt=install_weak_deps=False --setopt=tsflags='' "$package" ;;
esac
payload ""
service_test /usr/bin/loomterm /usr/bin/loomterm-updater /usr/bin/loomterm-service "$version"
gui_test /usr/bin/loomterm-desktop
case $package in
    *.deb)
        [ -s /var/lib/dpkg/info/loomterm.md5sums ] || fail "missing DEB file checksums"
        dpkg --verify loomterm > "$work/verify"
        [ ! -s "$work/verify" ] || fail "DEB file verification failed"
        ;;
    *.rpm) rpm -V loomterm ;;
esac
for program in git curl xdg-open; do command -v "$program" >/dev/null || fail "missing $program"; done
sha256sum -c "$work/settings.sha256"
case $package in
    *.deb) apt-get install -y --no-install-recommends --reinstall "$package" ;;
    *.rpm) dnf reinstall -y --setopt=install_weak_deps=False --setopt=tsflags='' "$package" ;;
esac
payload ""
sha256sum -c "$work/settings.sha256"
case $package in
    *.deb)
        apt-get remove -y loomterm
        if update-alternatives --list x-terminal-emulator 2>/dev/null | grep -Fxq /usr/bin/loomterm-desktop; then
            fail "terminal alternative remains after removal"
        fi
        ;;
    *.rpm) dnf remove -y loomterm ;;
esac
[ ! -e /usr/bin/loomterm ] || fail "executable remains after removal"
for executable in loomterm-desktop loomterm-service loomterm-updater; do
    [ ! -e "/usr/bin/$executable" ] || fail "executable remains after removal: $executable"
done
[ ! -e "/usr/share/applications/$app_id.desktop" ] || fail "desktop entry remains after removal"
[ ! -e "/usr/share/icons/hicolor/scalable/apps/$app_id.svg" ] || fail "icon remains after removal"
sha256sum -c "$work/settings.sha256"
echo "PASSED: metadata, payload, dependencies, install, same-version reinstall, removal and settings preservation"
case $package in
    *.deb) echo "NOT TESTED: upgrade from a previous application release and Wayland" ;;
    *.rpm) echo "NOT TESTED: cross-version upgrade and Wayland in this container" ;;
esac
[ "${LINUX_GUI_TEST:-0}" = 1 ] || echo "NOT TESTED: GUI launch"
