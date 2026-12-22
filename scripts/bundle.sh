#!/bin/bash
# Builds target/OpenSkyDrive.app and signs it.
#
# macOS grants Accessibility, Screen Recording and Microphone access to an app, identified by
# its signature. Running the bare binary would attach those grants to whichever terminal
# launched it, and an unsigned build would lose them on every rebuild.
#
# Usage: scripts/bundle.sh [debug|release]
# Signing identity: $OSD_SIGN_IDENTITY, else the one scripts/signing-identity.sh made for this
# Mac, else the first code-signing identity in the keychain, else an ad hoc signature (grants
# then reset on every rebuild). `-` asks for ad hoc.
# $OSD_BINARY: a binary that is already built (a universal one, for a release) to bundle
# instead of building one here.
set -euo pipefail

profile="${1:-debug}"
case "$profile" in
    debug|release) ;;
    *)
        echo "Usage: scripts/bundle.sh [debug|release]" >&2
        exit 1
        ;;
esac
root="$(cd "$(dirname "$0")/.." && pwd)"
target_dir="${CARGO_TARGET_DIR:-$root/target}"
app="$root/target/OpenSkyDrive.app"

# Settled first, so that a build that cannot be signed leaves the app as it was.
identity="${OSD_SIGN_IDENTITY:-}"
own_keychain="$HOME/Library/Keychains/openskydrive-signing.keychain-db"
keychain=()
if [ -z "$identity" ] && [ -f "$own_keychain" ]; then
    password="$(security find-generic-password -s openskydrive.signing -a default -w)"
    security unlock-keychain -p "$password" "$own_keychain"
    # Without -v: a self-signed identity signs well, but is not listed as a valid one.
    identity="$(security find-identity -p codesigning "$own_keychain" | awk '!found && $2 ~ /^[0-9A-F]{40}$/ {print $2; found = 1}')"
    # Any other signature would cost the app its permissions, so there is no falling back.
    [ -n "$identity" ] || { echo "No signing identity in $own_keychain." >&2; exit 1; }
    keychain=(--keychain "$own_keychain")
elif [ -z "$identity" ]; then
    identity="$(security find-identity -v -p codesigning | awk 'NR==1 && $2 ~ /^[0-9A-F]{40}$/ {print $2}')"
fi
if [ -z "$identity" ]; then
    echo "No signing identity found; using an ad hoc signature. scripts/signing-identity.sh makes an identity that keeps the permissions." >&2
    identity="-"
fi

binary="${OSD_BINARY:-}"
if [ -z "$binary" ]; then
    if [ "$profile" = release ]; then
        cargo build --manifest-path "$root/Cargo.toml" --release --locked -p openskydrive
    else
        cargo build --manifest-path "$root/Cargo.toml" -p openskydrive
    fi
    binary="${target_dir%/}/$profile/openskydrive"
fi

# Start clean, so nothing from an earlier build stays inside the signed bundle.
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "$root/packaging/Info.plist" "$app/Contents/Info.plist"
cp "$root/packaging/AppIcon.icns" "$app/Contents/Resources/AppIcon.icns"
cp "$binary" "$app/Contents/MacOS/openskydrive"
# The teaching board's page and the libraries it uses, all loaded from the bundle, never the
# network.
cp -R "$root/crates/osd-board/web" "$app/Contents/Resources/board"

# The app's version is the workspace's.
version="$(awk -F'"' '/^\[workspace.package\]/ {found = 1} found && /^version/ {print $2; exit}' "$root/Cargo.toml")"
[ -n "$version" ] || { echo "No version found in Cargo.toml." >&2; exit 1; }
/usr/libexec/PlistBuddy -c "Set :CFBundleShortVersionString $version" "$app/Contents/Info.plist"

# Notarisation needs a secure timestamp, which asks Apple's server. Only a named identity
# given for a release gets one, so everyday builds stay offline and fast; an ad hoc
# signature cannot have one at all.
timestamp="--timestamp=none"
if [ -n "${OSD_SIGN_IDENTITY:-}" ] && [ "$identity" != "-" ]; then
    timestamp="--timestamp"
fi
codesign --force --options runtime --entitlements "$root/packaging/entitlements.plist" \
    "$timestamp" ${keychain[@]+"${keychain[@]}"} --sign "$identity" "$app"
echo "$app"
