#!/bin/sh
# One build on Ubuntu 22.04, which every Linux format uses.
set -eu
cd "$(dirname "$0")/.."
. scripts/linux-common.sh
case $(uname -m) in
    x86_64|aarch64|arm64) ;;
    *) echo "linux-build: only native x86_64 and ARM64 builds are supported" >&2; exit 1 ;;
esac
docker build --network "${LINUX_DOCKER_NETWORK:-default}" \
    --build-arg http_proxy --build-arg https_proxy --build-arg no_proxy \
    --build-arg HTTP_PROXY --build-arg HTTPS_PROXY --build-arg NO_PROXY \
    -t loomterm-release packaging/linux
mkdir -p target/release target/linux-cargo target/linux-build
# The host triple is read from the compiler inside the build container.
# shellcheck disable=SC2016
linux_run \
    -e CARGO_HOME=/src/target/linux-cargo -e CARGO_TARGET_DIR=/src/target/linux-build \
    -e CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-2}" \
    loomterm-release sh -eu -c '
        cargo build --release --locked -p loomterm-desktop -p loomterm-service -p loomterm-cli -p loomterm-updater
        install -m755 target/linux-build/release/loomterm-desktop target/linux-build/release/loomterm-service \
            target/linux-build/release/loomterm-cli target/linux-build/release/loomterm-updater target/release/
        host=$(rustc -vV | sed -n "s/^host: //p")
        python3 scripts/release-licenses.py "$host" target/release/THIRD-PARTY-LICENSES.txt
    '
