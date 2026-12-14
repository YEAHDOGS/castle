#!/usr/bin/env bash
# sign-release.sh: signs a release's SHA256SUMS with the Castle releases key (notes/self-host.md,
# "Signed releases"). Run by the release workflows; the key comes only from the
# CASTLE_RELEASE_KEY secret (an Ed25519 private key in PEM), never from a file in the repo.
#
#   CASTLE_RELEASE_KEY=... bash scripts/sign-release.sh SHA256SUMS castled/src/release-key.pub
#
# Writes SHA256SUMS.sig (64 bytes, openssl's raw Ed25519 signature) and exits 0. With no key it
# writes nothing, warns, and exits 1: the release is published unsigned and no castle installs it.
# A key that is not the one in release-key.pub (the one castled and the app check against) stops
# the release (exit 2), so a wrong secret can never ship builds hosts would refuse.
set -euo pipefail
sums="${1:?SHA256SUMS}"
pub="${2:?release-key.pub}"
if [ -z "${CASTLE_RELEASE_KEY:-}" ]; then
  echo "::warning::No CASTLE_RELEASE_KEY secret: this build is not signed, so no castle will install it."
  exit 1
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
openssl pkeyutl -sign -inkey "$key" -rawin -in "$sums" -out "$sums.sig"
echo "Signed $sums with the Castle releases key."
