#!/usr/bin/env bash
# sign-release.sh: signs a release's SHA256SUMS with the Castle releases key (notes/self-host.md,
# "Signed releases"). Run by the release workflows; the key comes only from the
# CASTLE_RELEASE_KEY secret (an Ed25519 private key in PEM), never from a file in the repo.
#
#   CASTLE_RELEASE_KEY=... bash scripts/sign-release.sh SHA256SUMS castled/src/release-key.pub box-12
#
# Adds the line `tag: <tag>` to SHA256SUMS (the release it is: a castle installs a build only under
# the tag its signed list names, so an old build published again under a newer tag is refused),
# writes SHA256SUMS.sig (64 bytes, openssl's raw Ed25519 signature) and exits 0. With no key it
# changes nothing, writes nothing, warns, and exits 1: the release is published unsigned, as
# before, and no castle installs it.
# A key that is not the one in release-key.pub (the one castled and the app check against) stops
# the release (exit 2), so a wrong secret can never ship builds hosts would refuse.
set -euo pipefail
sums="${1:?SHA256SUMS}"
pub="${2:?release-key.pub}"
tag="${3:-}"
if [ -z "${CASTLE_RELEASE_KEY:-}" ]; then
  echo "::warning::No CASTLE_RELEASE_KEY secret: this build is not signed, so no castle will install it."
  exit 1
fi
if ! printf '%s' "$tag" | grep -Eq '^[a-z]+-[0-9]{1,9}$'; then
  echo "::error::No release tag (like box-12) to sign SHA256SUMS for. Nothing was signed."
  exit 2
fi
key=$(mktemp)
trap 'rm -f "$key"' EXIT
umask 077
printf '%s\n' "$CASTLE_RELEASE_KEY" > "$key"
want=$(grep -v '^#' "$pub" | tr -d ' \r\n' | tr 'A-F' 'a-f')
have=$(openssl pkey -in "$key" -pubout -outform DER | tail -c 32 | od -An -tx1 | tr -d ' \n')
if [ -z "$want" ] || [ "$want" != "$have" ]; then
  echo "::error::CASTLE_RELEASE_KEY is not the key in $pub. Nothing was signed."
  exit 2
fi
if grep -q '^tag:' "$sums"; then
  echo "::error::$sums already names a release. Nothing was signed."
  exit 2
fi
printf 'tag: %s\n' "$tag" >> "$sums"
openssl pkeyutl -sign -inkey "$key" -rawin -in "$sums" -out "$sums.sig"
echo "Signed $sums for $tag with the Castle releases key."
