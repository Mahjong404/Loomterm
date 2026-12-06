#!/bin/sh
# Shared metadata and payload for Linux packages.
set -eu
export LC_ALL=C
umask 022

linux_run() {
    docker run --rm --user "$(id -u):$(id -g)" \
        --network "${LINUX_DOCKER_NETWORK:-bridge}" -v "$PWD:/src" -w /src \
        -e http_proxy -e https_proxy -e no_proxy -e HTTP_PROXY -e HTTPS_PROXY -e NO_PROXY "$@"
}

linux_require() {
    for tool do
        command -v "$tool" >/dev/null 2>&1 || {
            echo "linux-packaging: missing $tool; see packaging/linux/README.md" >&2
            exit 1
        }
    done
}

linux_version() {
    version=$(sed -n '/^\[workspace\.package\]/,/^\[/s/^version = "\([^"]*\)"$/\1/p' Cargo.toml)
    case $version in
        ''|*[!0-9.]*) echo "linux-packaging: unsupported Cargo version $version" >&2; exit 1 ;;
    esac
}

linux_init() {
    if [ -z "${LINUX_BINARY:-}" ]; then
        if [ -n "${1:-}" ] && [ "$(uname -m)" != "$1" ]; then
            echo "linux-packaging: this format supports $1 only; use linux-tar.sh for ARM64" >&2
            exit 1
        fi
        scripts/linux-build.sh
        linux_run \
            -e LINUX_BINARY=/src/target/release/loomterm \
            -e LINUX_HOST_ARCH="$(uname -m)" \
            loomterm-release "scripts/$(basename "$0")"
        exit
    fi
    linux_require readelf objdump
    linux_version
    out=${LINUX_OUT_DIR:-"$PWD/target/release"}
    mkdir -p "$out"
    out=$(cd "$out" && pwd)
    binary=${LINUX_BINARY:-"$PWD/target/release/loomterm"}
    [ -x "$binary" ] || { echo "linux-packaging: no executable at $binary" >&2; exit 1; }
    binary=$(cd "$(dirname "$binary")" && pwd)/$(basename "$binary")
    daemon="$(dirname "$binary")/loomterm-daemon"
    [ -x "$daemon" ] || { echo "linux-packaging: no executable at $daemon" >&2; exit 1; }
    machine=$(linux_machine "$binary")
    daemon_machine=$(linux_machine "$daemon")
    [ "$machine" = "$daemon_machine" ] || {
        echo "linux-packaging: $binary uses $machine while $daemon uses $daemon_machine" >&2; exit 1
    }
    case $machine in
        *X86-64*) arch=x86_64 ;;
        AArch64) arch=aarch64 ;;
        *) echo "linux-packaging: unsupported ELF machine $machine" >&2; exit 1 ;;
    esac
    if [ -n "${1:-}" ] && [ "$arch" != "$1" ]; then
        echo "linux-packaging: this format requires $1, found $arch" >&2
        exit 1
    fi
    client_glibc=$(linux_glibc "$binary")
    daemon_glibc=$(linux_glibc "$daemon")
    glibc=$(printf '%s\n' "$client_glibc" "$daemon_glibc" | sort -V | tail -n 1)
    newest=$(printf '%s\n' 2.35 "$glibc" | sort -V | tail -n 1)
    [ "$newest" = 2.35 ] || {
        echo "linux-packaging: binary requires glibc $glibc, above the 2.35 baseline" >&2; exit 1
    }
    id=io.loomterm.Loomterm
    work=$(mktemp -d)
    trap 'rm -rf "$work"' EXIT
    trap 'exit 1' HUP INT TERM
    echo "linux-packaging: $version $arch, glibc $glibc or later"
}

linux_machine() {
    readelf -h "$1" | sed -n 's/.*Machine: *//p'
}

linux_glibc() {
    requirements=$(objdump -T "$1" | sed -n 's/.*GLIBC_\([0-9][0-9.]*\).*/\1/p' | sort -Vu | tail -n 1)
    [ -n "$requirements" ] || { echo "linux-packaging: $1 has no ELF glibc requirements" >&2; return 1; }
    printf '%s\n' "$requirements"
}

linux_stage() {
    dest=$1
    install -Dm755 "$binary" "$dest/usr/bin/loomterm"
    install -Dm755 "$daemon" "$dest/usr/bin/loomterm-daemon"
    install -Dm644 "packaging/linux/$id.desktop" "$dest/usr/share/applications/$id.desktop"
    install -Dm644 assets/icons/loomterm.svg "$dest/usr/share/icons/hicolor/scalable/apps/$id.svg"
    docs=$dest/usr/share/doc/loomterm
    install -Dm644 LICENSE "$docs/copyright"
    install -m644 LICENSE-GHOSTTY "$docs/"
    install -m644 packaging/linux/FreeType-LICENSE.txt "$docs/"
    install -m644 vendor/xim-ctext/tables/LICENSE "$docs/libX11-lcUniConv"
    install -m644 assets/fonts/*LICENSE.txt "$docs/"
    install -m644 assets/themes/LICENSE "$docs/themes-LICENSE"
    install -m644 "$(dirname "$binary")/THIRD-PARTY-LICENSES.txt" "$docs/"
    install -d "$dest/usr/share/man/man1"
    gzip -9 -n -c packaging/linux/loomterm.1 > "$dest/usr/share/man/man1/loomterm.1.gz"
}
