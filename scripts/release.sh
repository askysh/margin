#!/usr/bin/env bash
#
# release.sh: build Margin.app with a Developer ID signature, notarize it with
# Apple, staple the tickets, and package a zip and a DMG for a GitHub release.
#
#   scripts/release.sh 0.0.1              sign, notarize, staple, package
#   scripts/release.sh 0.0.1 --sign-only  sign and package, no notarization
#   scripts/release.sh --check            check the tools and settings only
#
# Settings, from the environment or from $MARGIN_SIGNING_ENV
# (default ~/keys/margin-signing.env, a file of `export NAME=value` lines):
#   MARGIN_SIGN_IDENTITY  "Developer ID Application: Name (TEAMID)", in the keychain
#   NOTARY_KEY_PATH       App Store Connect API key (.p8)
#   NOTARY_KEY_ID         the key's ID
#   NOTARY_ISSUER_ID      the issuer ID from App Store Connect, Users and Access, Integrations
#   MARGIN_UPDATER_KEY_PATH           the updater's private key (tauri signer generate)
#   MARGIN_UPDATER_KEY_PASSWORD_PATH  a file that holds that key's password
#
# Output in release/: Margin-<version>.zip, Margin-<version>.dmg, the in-app update
# (Margin.app.tar.gz, its .sig, and latest.json, which the app reads to find it) and
# SHA256SUMS. RELEASE_NOTES sets the notes the app shows with an update.
# The version must match package.json, src-tauri/tauri.conf.json and
# src-tauri/Cargo.toml.

set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
DIST="${ROOT}/release"
# CARGO_TARGET_DIR builds somewhere else, e.g. to leave a running copy of the app alone.
APP="${CARGO_TARGET_DIR:-${ROOT}/src-tauri/target}/release/bundle/macos/Margin.app"
VERSION=""
NOTARIZE=1
CHECK_ONLY=0

die() { printf '[FAIL] %s\n' "$1" >&2; [[ -n "${2:-}" ]] && printf '  fix: %s\n' "$2" >&2; exit 1; }
step() { printf '\n==> %s\n' "$1"; }
ok() { printf '  [OK] %s\n' "$1"; }

for arg in "$@"; do
  case "$arg" in
    --sign-only) NOTARIZE=0 ;;
    --check) CHECK_ONLY=1 ;;
    -h|--help) sed -n '2,24p' "$0"; exit 0 ;;
    -*) die "unknown option: $arg" ;;
    *) VERSION="$arg" ;;
  esac
done

SIGNING_ENV="${MARGIN_SIGNING_ENV:-$HOME/keys/margin-signing.env}"
# shellcheck disable=SC1090
[[ -f "$SIGNING_ENV" ]] && source "$SIGNING_ENV"

# ------------------------------------------------------------------ checks
step "tools and settings"
for tool in xcrun codesign ditto hdiutil shasum bun; do
  command -v "$tool" >/dev/null || die "missing tool: $tool"
done
missing=()
need=(MARGIN_SIGN_IDENTITY MARGIN_UPDATER_KEY_PATH MARGIN_UPDATER_KEY_PASSWORD_PATH)
[[ "$NOTARIZE" == "1" ]] && need+=(NOTARY_KEY_PATH NOTARY_KEY_ID NOTARY_ISSUER_ID)
for var in "${need[@]}"; do
  [[ -n "${!var:-}" ]] || missing+=("$var")
done
[[ "${#missing[@]}" == "0" ]] || die "missing settings: ${missing[*]}" "set them in $SIGNING_ENV (see the header of this script)"
identities="$(security find-identity -v -p codesigning)"
grep -qF "$MARGIN_SIGN_IDENTITY" <<<"$identities" \
  || die "signing identity not in the keychain: $MARGIN_SIGN_IDENTITY" "import the Developer ID .p12 into the login keychain"
[[ "$NOTARIZE" == "0" || -f "$NOTARY_KEY_PATH" ]] || die "no API key at $NOTARY_KEY_PATH"
ok "signing identity present"

pkg_version="$(sed -n 's/^  "version": "\([^"]*\)".*/\1/p' "$ROOT/package.json" | head -n 1)"
conf_version="$(sed -n 's/^  "version": "\([^"]*\)".*/\1/p' "$ROOT/src-tauri/tauri.conf.json" | head -n 1)"
cargo_version="$(sed -n 's/^version = "\([^"]*\)"$/\1/p' "$ROOT/src-tauri/Cargo.toml" | head -n 1)"
[[ -n "$VERSION" ]] || VERSION="$conf_version"
for v in "$pkg_version" "$conf_version" "$cargo_version"; do
  [[ "$v" == "$VERSION" ]] || die "version mismatch: asked for $VERSION; package.json $pkg_version, tauri.conf.json $conf_version, Cargo.toml $cargo_version" \
    "set the same version in all three files and commit"
done
ok "version $VERSION"
[[ "$CHECK_ONLY" == "1" ]] && { printf '\n[OK] ready to release %s\n' "$VERSION"; exit 0; }

# notarytool exits 0 when Apple answers Invalid, so the status line decides.
notarize() {
  local out id
  out="$(xcrun notarytool submit "$1" --key "$NOTARY_KEY_PATH" --key-id "$NOTARY_KEY_ID" \
    --issuer "$NOTARY_ISSUER_ID" --wait --timeout "${NOTARY_TIMEOUT:-50m}" 2>&1 | tee /dev/stderr)" \
    || die "notarytool failed for $1" "if it timed out: xcrun notarytool wait ID, then run this again"
  if ! grep -q '^[[:space:]]*status: Accepted' <<<"$out"; then
    id="$(sed -n 's/^[[:space:]]*id: //p' <<<"$out" | head -n 1)"
    [[ -n "$id" ]] && xcrun notarytool log "$id" --key "$NOTARY_KEY_PATH" --key-id "$NOTARY_KEY_ID" --issuer "$NOTARY_ISSUER_ID" || true
    die "Apple did not accept $1" "read the log above; each issue names a binary"
  fi
}

# ------------------------------------------------------------------- build
step "build and sign (hardened runtime)"
export PATH="$HOME/.cargo/bin:$PATH"
sdk="$(xcrun --show-sdk-path)"
export CXXFLAGS="-I${sdk}/usr/include/c++/v1" MACOSX_DEPLOYMENT_TARGET=14.4
# The Tauri bundler signs every binary with the hardened runtime and
# src-tauri/entitlements.plist when APPLE_SIGNING_IDENTITY is set. The notary
# variables are left unset here so that this script, not the bundler, notarizes.
(
  cd "$ROOT"
  unset APPLE_API_KEY APPLE_API_ISSUER APPLE_API_KEY_PATH APPLE_ID APPLE_PASSWORD
  bun install --frozen-lockfile
  APPLE_SIGNING_IDENTITY="$MARGIN_SIGN_IDENTITY" bunx tauri build --bundles app
)
codesign --verify --deep --strict --verbose=2 "$APP"
# Read each listing into a variable first: grep -q would close the pipe early, and
# pipefail would count that as a failure.
entitlements="$(codesign -d --entitlements - "$APP" 2>/dev/null)"
grep -q "com.apple.security.device.audio-input" <<<"$entitlements" \
  || die "the app is signed without the microphone entitlement"
grep -q "com.apple.security.personal-information.calendars" <<<"$entitlements" \
  || die "the app is signed without the Calendars entitlement"
# The Calendar helper (D67) is an externalBin. The bundler signs it with the app's identity.
# Core finds it beside the app binary, so it must exist, verify, and keep the runtime flag
# and the Calendars entitlement, as the app does.
HELPER="$APP/Contents/MacOS/calendar-events"
[[ -x "$HELPER" ]] || die "the app has no Contents/MacOS/calendar-events helper"
codesign --verify --strict --verbose=2 "$HELPER" || die "the Calendar helper is not signed"
helper_entitlements="$(codesign -d --entitlements - "$HELPER" 2>/dev/null)"
# Not a failure: it is not known yet whether macOS needs the entitlement on the helper or
# only on the app that starts it. The first signed build with the switch on tells (D67).
grep -q "com.apple.security.personal-information.calendars" <<<"$helper_entitlements" \
  || printf '[WARN] %s\n' "the Calendar helper is signed without the Calendars entitlement. Test 'Start notes from my calendar' on this build before you publish." >&2
helper_details="$(codesign -d --verbose=2 "$HELPER" 2>&1)"
grep -q "flags=.*runtime" <<<"$helper_details" || die "the Calendar helper is signed without the hardened runtime"
details="$(codesign -d --verbose=2 "$APP" 2>&1)"
grep -q "flags=.*runtime" <<<"$details" || die "the app is signed without the hardened runtime"
ok "signed: $(sed -n 's/^Authority=//p' <<<"$details" | head -n 1)"

rm -rf "$DIST"
mkdir -p "$DIST"
ZIP="${DIST}/Margin-${VERSION}.zip"
DMG="${DIST}/Margin-${VERSION}.dmg"

# --------------------------------------------------------- notarize the app
if [[ "$NOTARIZE" == "1" ]]; then
  step "notarize the app"
  ditto -c -k --keepParent "$APP" "$ZIP"
  notarize "$ZIP"
  xcrun stapler staple "$APP"
  rm -f "$ZIP"
  spctl --assess --type execute --verbose=2 "$APP"
  ok "app notarized and stapled"
fi
ditto -c -k --keepParent "$APP" "$ZIP"

# ------------------------------------------------------------------- DMG
# ------------------------------------------------------------ in-app update
# Packed after stapling, so the update carries the ticket too. The app checks the
# signature against the public key in tauri.conf.json before it installs.
step "in-app update"
UPDATE="${DIST}/Margin.app.tar.gz"
# No AppleDouble (._) files or extended attributes in the archive.
COPYFILE_DISABLE=1 tar --no-mac-metadata -czf "$UPDATE" -C "$(dirname "$APP")" Margin.app
(cd "$ROOT" && bunx tauri signer sign -f "$MARGIN_UPDATER_KEY_PATH" -p "$(cat "$MARGIN_UPDATER_KEY_PASSWORD_PATH")" "$UPDATE" >/dev/null)
[[ -s "${UPDATE}.sig" ]] || die "the update was not signed"
export VERSION
NOTES="${RELEASE_NOTES:-Release notes: https://github.com/askysh/margin/releases/tag/v${VERSION}}" \
  SIG="$(cat "${UPDATE}.sig")" python3 -I -c '
import json, os, datetime
v = os.environ["VERSION"]
print(json.dumps({
    "version": v,
    "notes": os.environ["NOTES"],
    "pub_date": datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
    "platforms": {"darwin-aarch64": {
        "signature": os.environ["SIG"],
        "url": f"https://github.com/askysh/margin/releases/download/v{v}/Margin.app.tar.gz",
    }},
}, indent=2))' > "${DIST}/latest.json"
ok "Margin.app.tar.gz, its signature and latest.json"

step "disk image"
stage="$(mktemp -d)"
trap 'rm -rf "$stage"' EXIT
ditto "$APP" "${stage}/Margin.app"
ln -s /Applications "${stage}/Applications"
hdiutil create -volname "Margin ${VERSION}" -srcfolder "$stage" -ov -format UDZO "$DMG" >/dev/null
codesign --sign "$MARGIN_SIGN_IDENTITY" --timestamp "$DMG"
if [[ "$NOTARIZE" == "1" ]]; then
  notarize "$DMG"
  xcrun stapler staple "$DMG"
fi
ok "dmg ready"

(cd "$DIST" && shasum -a 256 "Margin-${VERSION}.zip" "Margin-${VERSION}.dmg" Margin.app.tar.gz latest.json > SHA256SUMS)
step "done"
ls -lh "$DIST"
cat "$DIST/SHA256SUMS"
