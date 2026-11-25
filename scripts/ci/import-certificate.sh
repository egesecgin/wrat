#!/bin/sh
# CI only: put the Developer ID certificate from the repository secrets into a
# keychain of its own, so codesign can use it without a prompt.
#
# MACOS_CERTIFICATE_P12       the certificate and its private key, exported
#                             from Keychain Access as .p12, then base64
# MACOS_CERTIFICATE_PASSWORD  the password chosen at that export
set -eu
: "${MACOS_CERTIFICATE_P12:?}" "${MACOS_CERTIFICATE_PASSWORD:?}" "${RUNNER_TEMP:?}"

keychain="$RUNNER_TEMP/signing.keychain-db"
pass=$(openssl rand -hex 24)
p12="$RUNNER_TEMP/certificate.p12"

printf '%s' "$MACOS_CERTIFICATE_P12" | base64 --decode > "$p12"
security create-keychain -p "$pass" "$keychain"
security set-keychain-settings -lut 21600 "$keychain"
security unlock-keychain -p "$pass" "$keychain"
security import "$p12" -k "$keychain" -P "$MACOS_CERTIFICATE_PASSWORD" -T /usr/bin/codesign -T /usr/bin/security
security set-key-partition-list -S apple-tool:,apple:,codesign: -s -k "$pass" "$keychain" >/dev/null
# Search this keychain as well as the login one.
security list-keychains -d user -s "$keychain" $(security list-keychains -d user | tr -d '"')
rm -f "$p12"
security find-identity -v -p codesigning "$keychain"
