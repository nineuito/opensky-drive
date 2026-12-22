#!/bin/bash
# Makes a code-signing identity for this Mac, once, so that a rebuilt app keeps its permissions.
#
# macOS ties Accessibility, Screen Recording and Microphone access to the app's signature. An
# ad hoc signature is different in every build; one made with this identity stays the same.
#
# The identity is self-signed and means nothing on another Mac. It lives in a keychain of its
# own, whose random password is kept in the login keychain, so that signing asks for nothing.
# An identity that is already there is left as it is: a new one would end the permissions.
#
# Usage: scripts/signing-identity.sh
set -euo pipefail

keychain="$HOME/Library/Keychains/openskydrive-signing.keychain-db"
item=(-s openskydrive.signing -a default)

if [ -f "$keychain" ]; then
    echo "The signing identity is already there, in $keychain."
    exit 0
fi

work="$(mktemp -d)"
is_done=false
cleanup() {
    rm -rf "$work"
    if [ "$is_done" = false ]; then
        security delete-keychain "$keychain" 2>/dev/null || true
    fi
}
trap cleanup EXIT

cat > "$work/request.cnf" <<'EOF'
[req]
distinguished_name = name
x509_extensions = extensions
prompt = no
[name]
CN = OpenSkyDrive on this Mac
[extensions]
basicConstraints = critical, CA:false
keyUsage = critical, digitalSignature
extendedKeyUsage = critical, codeSigning
EOF

# The system's own openssl: the keychain cannot read the archives that newer ones write.
openssl=/usr/bin/openssl
password="$("$openssl" rand -hex 24)"
"$openssl" req -x509 -newkey rsa:2048 -nodes -days 7300 -config "$work/request.cnf" \
    -keyout "$work/key.pem" -out "$work/certificate.pem" 2>/dev/null
"$openssl" pkcs12 -export -inkey "$work/key.pem" -in "$work/certificate.pem" \
    -passout "pass:$password" -out "$work/identity.p12"

security create-keychain -p "$password" "$keychain"
# Without a time limit, so that it does not lock itself in the middle of a long build.
security set-keychain-settings "$keychain"
security unlock-keychain -p "$password" "$keychain"
security import "$work/identity.p12" -k "$keychain" -P "$password" -T /usr/bin/codesign >/dev/null
security set-key-partition-list -S apple-tool:,apple: -s -k "$password" "$keychain" >/dev/null
security add-generic-password -U "${item[@]}" -l "OpenSkyDrive signing keychain" -w "$password"
is_done=true

# Permissions given to an earlier build belong to its signature, yet System Settings goes on
# showing them switched on. Clearing them lets the app ask again cleanly, for the last time.
tccutil reset All dev.openskydrive.app >/dev/null 2>&1 || true
echo "Made a signing identity in $keychain."
echo "Build the app again and give it its permissions once more. Later builds keep them."
