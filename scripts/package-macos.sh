#!/bin/sh
# Package Leanote for macOS: arch-specific .app + .dmg.
#
# Usage: package-macos.sh <arch> [output-dir] [version]
#   arch    aarch64 | x86_64 (build target triple suffix)
#   version defaults to Cargo.toml workspace version
#
# Env override for CI: VERSION (3rd arg wins), used for release naming.
# The GUI exe is `Leanote`; the CLI ships as `leanote-cli` because the
# default APFS/NTFS volumes are case-insensitive (`Leanote` == `leanote`).
# ~/bin/leanote shim points at the packaged CLI.
set -eu

ARCH=${1:?usage: package-macos.sh <aarch64|x86_64> [output-dir] [version]}
ROOT=$(cd "$(dirname "$0")/.." && pwd)
OUT=${2:-"$ROOT/dist"}
VERSION=${3:-$(grep -A1 '^version' "$ROOT/Cargo.toml" | grep -m1 '"' | sed 's/.*"\(.*\)".*/\1/')}
TARGET="$ARCH-apple-darwin"
APP_NAME=Leanote
# Notarization requires numeric CFBundleVersion; tag prefix "v" is stripped.
PLIST_VERSION=${VERSION#v}
BUNDLE_ID=site.stanzhai.leanote.client
APP="$OUT/$APP_NAME.app"
DMG="$OUT/Leanote_${VERSION}_macos_${ARCH}.dmg"

# CI disk readouts go out as workflow annotations, not plain log lines: the
# check-run annotations API serves them without a token, the job log does
# not. $1 = title, $2 = any text (flattened to one line).
disk_note() {
  printf '::notice title=%s::%s\n' "$1" "$(printf '%s' "$2" | tr -s ' \n' ' ')"
}

# The command that fails goes out the same way — line and text — so the
# cause is readable without a login: v3.1.25's macos-x64 run died after
# the last disk readout with nothing but "exit code 1". ERR traps are a
# bash feature; macOS /bin/sh is bash, so this is a no-op elsewhere. No
# errtrace: a failing subshell then reports once, from its caller.
if [ -n "${BASH_VERSION:-}" ]; then
  trap 'code=$?; line=$LINENO; cmd=$BASH_COMMAND; printf "::error title=package-macos.sh (%s) failed::line %s: %s (exit %s)\n" "$ARCH" "$line" "$(printf '%s' "$cmd" | tr -s "\n" " " | cut -c1-400)" "$code"' ERR
fi

echo "==> cargo build --release --target $TARGET"
(cd "$ROOT" && cargo build --release --workspace --target "$TARGET")

BIN_DIR="$ROOT/target/$TARGET/release"
echo "==> assembling $APP"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$BIN_DIR/Leanote"     "$APP/Contents/MacOS/$APP_NAME"
cp "$BIN_DIR/leanote-cli" "$APP/Contents/MacOS/leanote-cli"

# CI macOS runners have ~14GB free; the cargo target dir can exceed that,
# starving hdiutil (which needs scratch for the UDZO image). The binaries
# are already copied into the .app, so drop target/ before imaging. Locally
# the var is unset and nothing is deleted. The df readouts bracket the
# cleanup: v3.1.20..v3.1.22 arm64 runs still hit ENOSPC at hdiutil after it.
if [ -n "${LEANOTE_CI_CLEAN:-}" ]; then
  disk_note "disk after cargo build" "$(df -h / | tail -1)"
  rm -rf "$ROOT/target" "${CARGO_HOME:-$HOME/.cargo}/registry"
  disk_note "disk after rm target" "$(df -h / | tail -1)"
fi
cp "$ROOT/packaging/icon.icns" "$APP/Contents/Resources/app.icns"

cat > "$APP/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleExecutable</key><string>$APP_NAME</string>
    <key>CFBundleIdentifier</key><string>$BUNDLE_ID</string>
    <key>CFBundleName</key><string>$APP_NAME</string>
    <key>CFBundleDisplayName</key><string>$APP_NAME</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleShortVersionString</key><string>$PLIST_VERSION</string>
    <key>CFBundleVersion</key><string>$PLIST_VERSION</string>
    <key>CFBundleIconFile</key><string>app.icns</string>
    <key>LSMinimumSystemVersion</key><string>12.0</string>
    <key>NSHighResolutionCapable</key><true/>
    <key>NSSupportsAutomaticGraphicsSwitching</key><true/>
</dict>
</plist>
EOF

# Signing (ADR-0012). Local builds: ad-hoc (launches fine without the
# quarantine flag). CI with Developer ID + notary creds: full
# sign → notarize → staple so downloaded builds pass Gatekeeper with the
# benign "downloaded from the internet" prompt instead of "damaged".
IDENTITY=""
KC=""
if [ -n "${MACOS_CERT_P12_BASE64:-}" ]; then
  if [ -z "${APPLE_ID:-}" ] || [ -z "${APPLE_APP_SPECIFIC_PASSWORD:-}" ] || [ -z "${APPLE_TEAM_ID:-}" ]; then
    echo "error: MACOS_CERT_P12_BASE64 set but APPLE_ID/APPLE_APP_SPECIFIC_PASSWORD/APPLE_TEAM_ID missing" >&2
    exit 1
  fi
  KC_PASS=$(openssl rand -hex 16)
  KC=leanote-build.keychain-db
  # security import parses by file extension — a bare mktemp path fails
  # with "Unknown format in import" even for a valid p12.
  CERT=$(mktemp).p12
  printf '%s' "$MACOS_CERT_P12_BASE64" | base64 --decode >"$CERT"
  # Idempotent: a previous failed run may have left the keychain behind.
  security delete-keychain "$KC" >/dev/null 2>&1 || true
  security create-keychain -p "$KC_PASS" "$KC"
  security list-keychains -d user -s "$KC" $(security list-keychains -d user | sed 's/^ *"//;s/" *$//' | tr '\n' ' ')
  # Fail with a diagnosis instead of bare SecKeychainItemImport errors:
  # "Unknown format" = secret isn't base64 of a real .p12; "MAC verification
  # failed" = wrong password, or p12 built by openssl with default (non-legacy)
  # algorithms that macOS keychains reject.
  if ! security import "$CERT" -k "$KC" -P "${MACOS_CERT_PASSWORD:-}" -T /usr/bin/codesign; then
    echo "error: cert import failed —" >&2
    echo "  Unknown format: MACOS_CERT_P12_BASE64 不是 .p12 的 base64（钥匙串访问导出的「证书+私钥」.p12，README「发布签名」）" >&2
    echo "  MAC verification failed: MACOS_CERT_PASSWORD 不符，或 openssl 默认参数生成的 p12（需 -macalg sha1 -certpbe PBE-SHA1-3DES -keypbe PBE-SHA1-3DES）" >&2
    exit 1
  fi
  security set-key-partition-list -S apple-tool:,apple: -k "$KC_PASS" "$KC"
  rm -f "$CERT"
  IDENTITY=$(security find-identity -v -p codesigning "$KC" | sed -n 's/.*"\(Developer ID Application:[^"]*\)".*/\1/p' | head -1)
  if [ -z "$IDENTITY" ]; then
    echo "error: no Developer ID Application identity in keychain" >&2
    exit 1
  fi
  echo "==> codesign (Developer ID, hardened runtime): $IDENTITY"
  # Helper executables must be signed before the bundle: signing the main
  # executable makes codesign validate all sibling code in Contents/MacOS,
  # and glob order puts "Leanote" first (fails on unsigned leanote-cli).
  # Bundle signing below signs the main executable itself.
  for BIN in "$APP/Contents/MacOS/"*; do
    [ "$BIN" = "$APP/Contents/MacOS/$APP_NAME" ] && continue
    codesign --force --timestamp --options runtime --sign "$IDENTITY" "$BIN"
  done
  codesign --force --timestamp --options runtime --sign "$IDENTITY" "$APP"
  codesign --verify --deep --strict "$APP"
  xcrun notarytool store-credentials leanote-notary \
    --apple-id "$APPLE_ID" --password "$APPLE_APP_SPECIFIC_PASSWORD" --team-id "$APPLE_TEAM_ID"
  NOTARY_ZIP="$OUT/.notary.zip"
  ditto -c -k --keepParent "$APP" "$NOTARY_ZIP"
  xcrun notarytool submit "$NOTARY_ZIP" --keychain-profile leanote-notary --wait
  rm -f "$NOTARY_ZIP"
  xcrun stapler staple "$APP"
else
  codesign --force --deep --sign - "$APP" >/dev/null 2>&1 || echo "    (codesign skipped)"
fi

echo "==> $DMG"
rm -f "$DMG"

# ADR-0011: drag-to-Install layout — read-write staging volume with an
# /Applications symlink, background PNG and icon positions applied via
# AppleScript, then flattened to a compressed UDZO. Pillow renders the
# background (a solid + arrow text); skip silently when unavailable
# (plain UDZO still installs fine, just without the layout).
STAGING="$OUT/.dmg-staging"
rm -rf "$STAGING"
mkdir -p "$STAGING"
cp -R "$APP" "$STAGING/"
ln -s /Applications "$STAGING/Applications"

BG_SRC="$ROOT/logo/icon-black-white.png"
BG="$STAGING/.background.png"
python3 - "$BG_SRC" "$BG" 660 <<'PY' 2>/dev/null || true
import sys
from PIL import Image, ImageDraw
src, dst, size = sys.argv[1], sys.argv[2], int(sys.argv[3])
bg = Image.new("RGB", (size, size), (245, 245, 248))
icon = Image.open(src).convert("RGBA")
icon.thumbnail((size // 3, size // 3))
bg.paste(icon, (size // 8, (size - icon.height) // 2), icon)
d = ImageDraw.Draw(bg)
d.text((size // 8 + icon.width + 24, size // 2 + 44), "拖到 Applications 安装",
       fill=(120, 120, 130))
bg.save(dst, "PNG")
PY
if [ -f "$BG" ]; then
  mkdir -p "$STAGING/.background"
  mv "$BG" "$STAGING/.background/background.png"
fi

# Disk readout at the moment hdiutil needs scratch: free space, swap files,
# APFS local snapshots and the directories that can grow during a job. The
# v3.1.20..v3.1.22 arm64 runs all died here although target/ and the
# registry were already gone; nothing in the log said what held the space.
if [ -n "${LEANOTE_CI_CLEAN:-}" ]; then
  disk_note "disk before hdiutil" "$(df -h / | tail -1)"
  disk_note "swap" "$(sysctl -n vm.swapusage); $(sudo ls -lh /private/var/vm 2>&1)"
  disk_note "snapshots" "$(sudo tmutil listlocalsnapshots / 2>&1)"
  disk_note "du hot spots" "$(sudo du -xsh /private/var/vm /private/var/folders \
    /System/Library/AssetsV2 /Library/Developer/CoreSimulator "$HOME/Library" \
    "$ROOT/dist" 2>/dev/null | sort -h)"
  disk_note "du data volume top level" "$(sudo du -xsh /System/Volumes/Data/* \
    2>/dev/null | sort -h | tail -8)"
fi
# Hosted runners reject hdiutil now and then ("No child processes",
# "Resource busy"); retry before giving up on an otherwise finished build.
attempt=0
until hdiutil create -volname "$APP_NAME" -srcfolder "$STAGING" -ov -format UDZO "$DMG" >/dev/null; do
  attempt=$((attempt + 1))
  if [ "$attempt" -ge 3 ]; then
    printf '::error title=hdiutil::create failed %s times\n' "$attempt"
    exit 1
  fi
  echo "==> hdiutil create failed (attempt $attempt), retrying"
  sleep 5
done
rm -rf "$STAGING"

# Re-apply icon positions + background on the finished image (Symlink and
# view options survive UDZO; positions need the AppleScript pass).
if command -v osascript >/dev/null 2>&1; then
  MOUNT=$(hdiutil attach -readwrite -nobrowse -mountpoint /tmp/leanote-dmg "$DMG" 2>/dev/null | head -1) || MOUNT=""
  if [ -n "$MOUNT" ]; then
    osascript <<OSA 2>/dev/null || true
tell application "Finder"
  tell disk "$APP_NAME"
    open
    set current view of container window to icon view
    set toolbar visible of container window to false
    set statusbar visible of container window to false
    set the bounds of container window to {0, 0, 660, 660}
    set arrangement of icon view options of container window to not arranged
    set icon size of icon view options of container window to 128
    set background picture of icon view options of container window to file ".background:background.png"
    set position of item "$APP_NAME" of container window to {180, 330}
    set position of item "Applications" of container window to {480, 330}
    update container window
    close
  end tell
end tell
OSA
    hdiutil detach /tmp/leanote-dmg >/dev/null 2>&1 || true
  fi
fi

# Sign + notarize the finished DMG (ADR-0012). The stapled .app inside
# covers launch-after-copy; the DMG needs its own ticket for first mount.
if [ -n "${IDENTITY:-}" ]; then
  echo "==> sign + notarize $DMG"
  codesign --force --timestamp --sign "$IDENTITY" "$DMG"
  xcrun notarytool submit "$DMG" --keychain-profile leanote-notary --wait
  xcrun stapler staple "$DMG"
  security delete-keychain "$KC" >/dev/null 2>&1 || true
fi

# Local convenience only (not part of CI output): point the shim at the
# packaged CLI so `leanote` keeps working after target/ cleanups.
if [ -d "$HOME/bin" ] && [ "${LEANOTE_SKIP_SHIM:-0}" != "1" ]; then
  printf '#!/bin/sh\nexec "%s/Contents/MacOS/leanote-cli" "$@"\n' "$APP" > "$HOME/bin/leanote"
  chmod +x "$HOME/bin/leanote"
fi

echo "done:"
echo "  $APP"
echo "  $DMG"
