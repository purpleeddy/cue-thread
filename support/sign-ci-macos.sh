#!/bin/bash
# Use only on an ephemeral macOS runner with a protected signing environment.
set -euo pipefail
test "${GITHUB_ACTIONS:-}" = true
test "${GITHUB_REPOSITORY:-}" = purpleeddy/cue-thread
test "${GITHUB_REF:-}" = refs/heads/main
test "${GITHUB_REPOSITORY_OWNER:-}" = purpleeddy
test "$GITHUB_ACTOR" = "$GITHUB_REPOSITORY_OWNER"
test "$GITHUB_TRIGGERING_ACTOR" = "$GITHUB_REPOSITORY_OWNER"
case "${GITHUB_EVENT_NAME:-}" in
    workflow_dispatch) test -z "${CUETHREAD_RELEASE_TAG:-}" ;;
    workflow_run)
        # Recheck the event against the tag approved by the source job.
        (
            unset MACOS_CERTIFICATE_P12 MACOS_CERTIFICATE_PASSWORD
            target/debug/cue-release-tools verify-tag-run "${CUETHREAD_RELEASE_TAG:?Missing approved tag}"
        )
        ;;
    *) exit 1 ;;
esac
: "${MACOS_CERTIFICATE_P12:?Missing base64 Developer ID Application certificate}"
: "${MACOS_CERTIFICATE_PASSWORD:?Missing PKCS12 password}"

umask 077
dir=$(mktemp -d "$RUNNER_TEMP/sign.XXXXXXXX")
keychain="$dir/build.keychain-db"
password=$(openssl rand -hex 32)
original=()
while IFS= read -r line; do
    original+=("$line")
done < <(security list-keychains -d user | sed -E 's/^ *"//;s/"$//')
cleanup() {
    security list-keychains -d user -s "${original[@]}" || true
    security delete-keychain "$keychain" 2>/dev/null || true
    rm -f "$dir/identity.p12"
    if [[ -e "$keychain" || -e "$dir/identity.p12" ]]; then
        echo "Temporary signing credentials could not be removed." >&2
        exit 1
    fi
    rmdir "$dir" 2>/dev/null || true
}
trap cleanup EXIT
printf '%s' "$MACOS_CERTIFICATE_P12" | base64 -D > "$dir/identity.p12"
unset MACOS_CERTIFICATE_P12
security create-keychain -p "$password" "$keychain"
security unlock-keychain -p "$password" "$keychain"
security import "$dir/identity.p12" -x -k "$keychain" -P "$MACOS_CERTIFICATE_PASSWORD" -T /usr/bin/codesign >/dev/null
unset MACOS_CERTIFICATE_PASSWORD
rm "$dir/identity.p12"
security set-key-partition-list -S apple-tool:,apple: -s -k "$password" "$keychain" >/dev/null
security list-keychains -d user -s "$keychain"
bash support/sign-macos.sh "$@"
