#!/bin/sh
# Package the R6 native Desktop, Service, CLI and updater as Loomterm.app.
set -eu
cd "$(dirname "$0")/.."
sign=${SIGN_IDENTITY:-}
if [ -n "$sign" ]; then
  [ -s "${NOTARY_KEY:-}" ] && [ -n "${NOTARY_KEY_ID:-}" ] && [ -n "${NOTARY_ISSUER:-}" ] || {
    echo "mac-app: SIGN_IDENTITY needs NOTARY_KEY (a .p8 file), NOTARY_KEY_ID and NOTARY_ISSUER" >&2
    exit 1
  }
  security find-identity -v -p codesigning | grep -q -F "\"$sign\"" || {
    echo "mac-app: no valid identity \"$sign\" in the keychains" >&2
    exit 1
  }
fi
cargo build --release --locked -p loomterm-desktop -p loomterm-service -p loomterm-cli -p loomterm-updater
version=$(cargo pkgid --locked -p loomterm-desktop)
version=${version##*[#@]}
case $version in [0-9]*) ;; *) echo "mac-app: package metadata names no version" >&2; exit 1 ;; esac
out=${CARGO_TARGET_DIR:-target}/release
for executable in loomterm-desktop loomterm-service loomterm-cli loomterm-updater; do
  [ -x "$out/$executable" ] || { echo "mac-app: missing $out/$executable" >&2; exit 1; }
done
app=$out/Loomterm.app
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
trap 'exit 1' HUP INT TERM
cargo run --release --locked --quiet --example icons -- \
  iconset assets/icons/loomterm-macos.svg "$work/Loomterm.iconset"
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
install -m755 "$out/loomterm-desktop" "$app/Contents/MacOS/loomterm-desktop"
install -m755 "$out/loomterm-service" "$app/Contents/MacOS/loomterm-service"
install -m755 "$out/loomterm-cli" "$app/Contents/MacOS/loomterm"
install -m755 "$out/loomterm-updater" "$app/Contents/MacOS/loomterm-updater"
install -m644 LICENSE "$app/Contents/Resources/LICENSE"
host=$(rustc -vV | sed -n 's/^host: //p')
python3 scripts/release-licenses.py "$host" "$app/Contents/Resources/THIRD-PARTY-LICENSES.txt"
iconutil -c icns "$work/Loomterm.iconset" -o "$app/Contents/Resources/Loomterm.icns"
cat > "$app/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleDevelopmentRegion</key><string>en</string>
  <key>CFBundleDisplayName</key><string>Loomterm</string>
  <key>CFBundleExecutable</key><string>loomterm-desktop</string>
  <key>CFBundleIconFile</key><string>Loomterm</string>
  <key>CFBundleIdentifier</key><string>io.loomterm.Loomterm</string>
  <key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
  <key>CFBundleName</key><string>Loomterm</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$version</string>
  <key>CFBundleVersion</key><string>$version</string>
  <key>LSApplicationCategoryType</key><string>public.app-category.developer-tools</string>
  <key>LSMinimumSystemVersion</key><string>11.0</string>
  <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
EOF
plutil -lint -s "$app/Contents/Info.plist"
if [ -n "$sign" ]; then
  for executable in "$app/Contents/MacOS/"*; do
    codesign --force --options runtime --timestamp --sign "$sign" "$executable"
  done
  codesign --force --options runtime --timestamp --sign "$sign" "$app"
else
  for executable in "$app/Contents/MacOS/"*; do codesign --force --sign - "$executable"; done
  codesign --force --sign - "$app"
fi
codesign --verify --deep --strict "$app"
for executable in "$app/Contents/MacOS/"*; do codesign --verify --strict "$executable"; done
mkdir "$work/disk"
ditto "$app" "$work/disk/Loomterm.app"
ln -s /Applications "$work/disk/Applications"
dmg=$out/Loomterm-$version.dmg
hdiutil create -quiet -volname Loomterm -srcfolder "$work/disk" -ov -format UDZO "$dmg"
if [ -n "$sign" ]; then
  codesign --force --timestamp --sign "$sign" "$dmg"
  notary() { xcrun notarytool "$@" --key "$NOTARY_KEY" --key-id "$NOTARY_KEY_ID" --issuer "$NOTARY_ISSUER"; }
  notary submit "$dmg" --wait --output-format json > "$work/notary.json" || true
  status=$(plutil -extract status raw -o - "$work/notary.json" 2>/dev/null || echo none)
  echo "mac-app: notarization $status"
  if [ "$status" != Accepted ]; then
    cat "$work/notary.json" >&2
    id=$(plutil -extract id raw -o - "$work/notary.json" 2>/dev/null) && notary log "$id" >&2
    exit 1
  fi
  xcrun stapler staple "$dmg"
  spctl --assess --type open --context context:primary-signature --verbose "$dmg"
fi
shasum -a 256 "$dmg" > "$dmg.sha256"
echo "mac-app: $app"
echo "mac-app: $dmg"
