#!/bin/sh
# dpkg-shlibdeps reads the release ELF, not the build dependency list.
set -eu
cd "$(dirname "$0")/.."
. scripts/linux-common.sh
linux_init x86_64
linux_require dpkg-deb dpkg-shlibdeps desktop-file-validate strip
package=$work/debian/loomterm
linux_stage "$package"
strip --strip-unneeded "$package/usr/bin/loomterm-desktop" "$package/usr/bin/loomterm-service" \
    "$package/usr/bin/loomterm" "$package/usr/bin/loomterm-updater"
desktop-file-validate "$package/usr/share/applications/$id.desktop"
install -Dm644 packaging/linux/loomterm.lintian-overrides \
    "$package/usr/share/lintian/overrides/loomterm"
mkdir -p "$package/DEBIAN"
cat > "$work/debian/control" <<EOF
Source: loomterm
Section: utils
Priority: optional
Maintainer: Loomterm contributors <noreply@github.com>
Build-Depends: debhelper-compat (= 13)

Package: loomterm
Architecture: amd64
Description: Terminal on GPUI and Ely
EOF
depends=$(cd "$work" && dpkg-shlibdeps -O -edebian/loomterm/usr/bin/loomterm-desktop \
    -edebian/loomterm/usr/bin/loomterm-service -edebian/loomterm/usr/bin/loomterm \
    -edebian/loomterm/usr/bin/loomterm-updater)
depends=${depends#shlibs:Depends=}
[ -n "$depends" ] || { echo "linux-deb: dpkg-shlibdeps returned no dependencies" >&2; exit 1; }
cat > "$work/changelog" <<EOF
loomterm ($version) unstable; urgency=medium

  * Package the upstream release for Debian and Ubuntu.

 -- Loomterm contributors <noreply@github.com>  $(date -R -u)
EOF
gzip -9 -n -c "$work/changelog" > "$package/usr/share/doc/loomterm/changelog.gz"
size=$(du -sk "$package/usr" | cut -f1)
cat > "$package/DEBIAN/control" <<EOF
Package: loomterm
Version: $version
Section: utils
Priority: optional
Architecture: amd64
Maintainer: Loomterm contributors <noreply@github.com>
Installed-Size: $size
Depends: $depends, libwayland-client0, libwayland-egl1, libegl1, libvulkan1, git, curl, xdg-utils
Homepage: https://github.com/Mahjong404/Loomterm
Description: Terminal on GPUI and Ely
 A GPU-rendered terminal with sessions, Git and file panels, shell integration
 and configurable appearance.
EOF
(cd "$package" && find usr -type f -exec md5sum {} +) > "$package/DEBIAN/md5sums"
cat > "$package/DEBIAN/postinst" <<'SCRIPT'
#!/bin/sh
set -e
case "$1" in
configure|abort-upgrade|abort-deconfigure|abort-remove)
    update-alternatives --install /usr/bin/x-terminal-emulator x-terminal-emulator /usr/bin/loomterm-desktop 20
    ;;
esac
SCRIPT
cat > "$package/DEBIAN/prerm" <<SCRIPT
#!/bin/sh
set -e
case "\$1" in
remove) update-alternatives --remove x-terminal-emulator /usr/bin/loomterm-desktop ;;
upgrade)
    if dpkg --compare-versions "\$2" lt "$version"; then
        update-alternatives --remove x-terminal-emulator /usr/bin/loomterm-desktop
    fi
    ;;
esac
SCRIPT
chmod 755 "$package/DEBIAN/postinst" "$package/DEBIAN/prerm"
dpkg-deb --root-owner-group --build "$package" "$out/loomterm_${version}_amd64.deb"
