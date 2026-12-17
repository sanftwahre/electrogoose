#!/bin/bash
set -euo pipefail

if [[ $(uname -s) != Darwin ]]; then
    echo "Building the Elgo disk image requires macOS." >&2
    exit 1
fi

cd "$(dirname "$0")/.."
if [[ -n ${EG_RELEASE_VERSION:-} ]]; then
    if [[ ! $EG_RELEASE_VERSION =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]; then
        echo "EG_RELEASE_VERSION must have the form 0.2.0" >&2
        exit 1
    fi
    version=$EG_RELEASE_VERSION
else
    unset EG_RELEASE_VERSION
    version=$(cargo metadata --locked --no-deps --format-version 1 | plutil -extract packages.0.version raw -)
fi

cargo build --release --locked --bin elgo --target-dir target
binary=target/release/elgo
arch=$(lipo -archs "$binary")
bundle_version=${version%%[-+]*}

mkdir -p target/dist
work=$(mktemp -d "$PWD/target/macos.XXXXXXXX")
trap 'rm -rf "$work"' EXIT
app="$work/image/Elgo.app"
resources="$app/Contents/Resources"
mkdir -p "$app/Contents/MacOS" "$resources"
cp "$binary" "$app/Contents/MacOS/"
cp assets/fonts/OFL.txt "$resources/"
cp assets/icons/phosphor/LICENSE "$resources/Phosphor-LICENSE.txt"

cp assets/app/macos/AppIcon.icns "$resources/"

cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key><string>Elgo</string>
    <key>CFBundleDisplayName</key><string>Elgo</string>
    <key>CFBundleIdentifier</key><string>io.github.sanftwahre.elgo</string>
    <key>CFBundleExecutable</key><string>elgo</string>
    <key>CFBundleIconFile</key><string>AppIcon.icns</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleShortVersionString</key><string>$bundle_version</string>
    <key>CFBundleVersion</key><string>$bundle_version</string>
    <key>NSHighResolutionCapable</key><true/>
    <key>NSLocalNetworkUsageDescription</key>
    <string>Elgo uses SSH and SFTP to browse and transfer files on local servers you choose.</string>
</dict>
</plist>
PLIST
plutil -lint "$app/Contents/Info.plist"
# Reuse the same identity across releases so Keychain can recognize updates.
codesign --force --sign "${EG_CODESIGN_IDENTITY:--}" "$app"
codesign --verify --strict "$app"

ln -s /Applications "$work/image/Applications"
dmg="target/dist/elgo-$version-macos-$arch.dmg"
hdiutil create -volname "Elgo" -srcfolder "$work/image" -format UDZO "$work/app.dmg"
hdiutil verify "$work/app.dmg"
mv -f "$work/app.dmg" "$dmg"
echo "Built $dmg"
