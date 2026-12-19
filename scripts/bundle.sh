#!/bin/bash
# Builds dist/Letmedive.app and signs it, so macOS grants Accessibility,
# Screen Recording, and the microphone to Letmedive itself instead of to
# whichever terminal launched it.
#
# Signing identity, first match wins:
#   1. $LETMEDIVE_SIGN_IDENTITY, a name or hash from `security find-identity`.
#   2. A "Developer ID Application" certificate in your keychains: the app
#      can then be notarized and shared (set $LETMEDIVE_NOTARY_PROFILE to a
#      profile saved with `xcrun notarytool store-credentials`).
#   3. "Letmedive Local Signing", a self-signed certificate this script
#      creates once in its own keychain. Good for this Mac only.
#
# Never ad-hoc: macOS keys permissions to the signing certificate, and an
# ad-hoc signature changes with every build, so each rebuild would lose
# them. Rebuilding with the same certificate keeps them.
#
# Usage: scripts/bundle.sh [--universal] [--open]
#   --universal  one app for both Apple silicon and Intel Macs, as dist/Letmedive.zip
#   --open       launch it when done
set -euo pipefail
cd "$(dirname "$0")/.."

NAME=Letmedive
BUNDLE_ID=${LETMEDIVE_BUNDLE_ID:-dev.letmedive.Letmedive}
VERSION=${LETMEDIVE_VERSION:-$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)}
BUILD=$(git rev-list --count HEAD 2>/dev/null || echo 1)
APP=dist/$NAME.app
LOCAL_NAME="Letmedive Local Signing"
LOCAL_KEYCHAIN=$HOME/Library/Keychains/letmedive-signing.keychain-db
LOCAL_PASSWORD_FILE=$HOME/.config/letmedive/signing-keychain-password

UNIVERSAL=false
OPEN=false
for arg in "$@"; do
  case $arg in
    --universal) UNIVERSAL=true ;;
    --open) OPEN=true ;;
    *) echo "usage: $0 [--universal] [--open]" >&2; exit 2 ;;
  esac
done

# The app reads its own version from this, to compare with new releases.
export LETMEDIVE_VERSION=$VERSION

rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
if $UNIVERSAL; then
  for target in aarch64-apple-darwin x86_64-apple-darwin; do
    rustup target add "$target" >/dev/null
    cargo build --release --target "$target"
  done
  lipo -create -output "$APP/Contents/MacOS/letmedive" \
    target/aarch64-apple-darwin/release/letmedive target/x86_64-apple-darwin/release/letmedive
else
  cargo build --release
  cp target/release/letmedive "$APP/Contents/MacOS/letmedive"
fi

# Icon: every size macOS asks for, from the 1024 px master.
ICONSET=$(mktemp -d)/AppIcon.iconset
mkdir -p "$ICONSET"
for size in 16 32 128 256 512; do
  sips -z $size $size assets/AppIcon.png --out "$ICONSET/icon_${size}x${size}.png" >/dev/null
  sips -z $((size * 2)) $((size * 2)) assets/AppIcon.png --out "$ICONSET/icon_${size}x${size}@2x.png" >/dev/null
done
iconutil -c icns "$ICONSET" -o "$APP/Contents/Resources/AppIcon.icns"

cat > "$APP/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>$NAME</string>
  <key>CFBundleDisplayName</key><string>$NAME</string>
  <key>CFBundleIdentifier</key><string>$BUNDLE_ID</string>
  <key>CFBundleExecutable</key><string>letmedive</string>
  <key>CFBundleIconFile</key><string>AppIcon</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$VERSION</string>
  <key>CFBundleVersion</key><string>$BUILD</string>
  <key>LSMinimumSystemVersion</key><string>14.0</string>
  <key>LSApplicationCategoryType</key><string>public.app-category.productivity</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSMicrophoneUsageDescription</key>
  <string>Letmedive listens so you can tell it what to do by talking.</string>
  <key>NSSpeechRecognitionUsageDescription</key>
  <string>Letmedive turns what you say into requests on this Mac.</string>
</dict>
</plist>
EOF

ENTITLEMENTS=$(mktemp)
cat > "$ENTITLEMENTS" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>com.apple.security.device.audio-input</key><true/>
</dict>
</plist>
EOF

# Creates the self-signed certificate in a keychain of its own, which needs
# no password prompt and works even when the login keychain is locked.
local_identity() {
  if [[ ! -f $LOCAL_KEYCHAIN ]]; then
    echo "Creating the '$LOCAL_NAME' certificate (once)…" >&2
    mkdir -p "$(dirname "$LOCAL_PASSWORD_FILE")"
    (umask 077 && openssl rand -hex 24 > "$LOCAL_PASSWORD_FILE")
    local tmp
    tmp=$(mktemp -d)
    cat > "$tmp/cert.cnf" <<EOF
[req]
distinguished_name = dn
x509_extensions = ext
prompt = no
[dn]
CN = $LOCAL_NAME
[ext]
basicConstraints = critical,CA:false
keyUsage = critical,digitalSignature
extendedKeyUsage = critical,codeSigning
EOF
    openssl req -x509 -newkey rsa:2048 -nodes -days 3650 -config "$tmp/cert.cnf" \
      -keyout "$tmp/key.pem" -out "$tmp/cert.pem" 2>/dev/null
    # -legacy: macOS can't read the newer PKCS#12 encryption.
    local p12_flags=()
    openssl pkcs12 -help 2>&1 | grep -q -- -legacy && p12_flags=(-legacy)
    openssl pkcs12 -export "${p12_flags[@]}" -name "$LOCAL_NAME" -inkey "$tmp/key.pem" \
      -in "$tmp/cert.pem" -out "$tmp/id.p12" -passout pass:import
    security create-keychain -p "$(cat "$LOCAL_PASSWORD_FILE")" "$LOCAL_KEYCHAIN"
    security set-keychain-settings "$LOCAL_KEYCHAIN" # no auto-lock
    security unlock-keychain -p "$(cat "$LOCAL_PASSWORD_FILE")" "$LOCAL_KEYCHAIN"
    security import "$tmp/id.p12" -k "$LOCAL_KEYCHAIN" -P import -T /usr/bin/codesign >/dev/null
    security set-key-partition-list -S apple-tool:,apple:,codesign: -s \
      -k "$(cat "$LOCAL_PASSWORD_FILE")" "$LOCAL_KEYCHAIN" >/dev/null
    rm -rf "$tmp"
  fi
  security unlock-keychain -p "$(cat "$LOCAL_PASSWORD_FILE")" "$LOCAL_KEYCHAIN"
  # codesign only searches keychains on the list.
  local list
  list=$(security list-keychains -d user | tr -d '"')
  grep -qF "$LOCAL_KEYCHAIN" <<<"$list" ||
    security list-keychains -d user -s "$LOCAL_KEYCHAIN" $list
  echo "$LOCAL_NAME"
}

IDENTITY=${LETMEDIVE_SIGN_IDENTITY:-}
if [[ -z $IDENTITY ]]; then
  IDENTITY=$(security find-identity -v -p codesigning |
    sed -n 's/.*"\(Developer ID Application: .*\)"/\1/p' | head -1)
fi
[[ -n $IDENTITY ]] || IDENTITY=$(local_identity)

SIGN=(codesign --force --options runtime --entitlements "$ENTITLEMENTS" --sign "$IDENTITY")
[[ $IDENTITY == "Developer ID Application:"* ]] && SIGN+=(--timestamp)
"${SIGN[@]}" "$APP"
codesign --verify --strict "$APP"
echo "Signed $APP with \"$IDENTITY\""
codesign -d -r- "$APP" 2>&1 | sed -n 's/^designated => /  identity macOS remembers: /p'

ZIP=dist/$NAME.zip
if [[ -n ${LETMEDIVE_NOTARY_PROFILE:-} && $IDENTITY == "Developer ID Application:"* ]]; then
  ditto -c -k --keepParent "$APP" "$ZIP"
  xcrun notarytool submit "$ZIP" --keychain-profile "$LETMEDIVE_NOTARY_PROFILE" --wait
  xcrun stapler staple "$APP"
  ditto -c -k --keepParent "$APP" "$ZIP"
  echo "Notarized: $ZIP"
elif $UNIVERSAL; then
  ditto -c -k --keepParent "$APP" "$ZIP"
  echo "Zipped: $ZIP ($(lipo -archs "$APP/Contents/MacOS/letmedive"))"
fi

if $OPEN; then open "$APP"; fi
exit 0
