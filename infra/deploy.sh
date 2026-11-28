#!/usr/bin/env bash
# Brings the compose stack on this host up to date with main: pulls the images, verifies the keyless
# cosign signature of the app image, and recreates what changed. uhma-deploy.service runs it every
# ten minutes, right after `git pull --ff-only` in /opt/uhma.
set -euo pipefail
cd "$(dirname "$0")/.."

app_image=ghcr.io/gronke/uhma-warrior-day:main
cosign=ghcr.io/sigstore/cosign/cosign:v3.1.6@sha256:7d08ec40d6f6fd9ced81a498c367ee6d4dd90d73218f58a791f78661bdbef769
identity=https://github.com/gronke/uhma-warrior-day/.github/workflows/image.yml@refs/heads/main
issuer=https://token.actions.githubusercontent.com

if [ -z "${UHMA_HOST:-}" ]; then
  # Without a configured name, use the reverse DNS name of the public address, which Hetzner points back.
  address=$(ip -4 -o route get 1.1.1.1 | sed -E 's/.* src ([0-9.]+) .*/\1/')
  UHMA_HOST=$(getent hosts "$address" | awk '{ print $2; exit }')
fi
export UHMA_HOST="${UHMA_HOST:?no UHMA_HOST configured and no reverse DNS name found}"

compose=(docker compose --file compose.yaml)
"${compose[@]}" pull --quiet

# Fail closed: an image without a valid signature from the image workflow on main never starts.
digest=$(docker image inspect --format '{{index .RepoDigests 0}}' "$app_image")
docker run --rm "$cosign" verify "$digest" \
  --certificate-identity "$identity" --certificate-oidc-issuer "$issuer" > /dev/null

"${compose[@]}" up --detach --remove-orphans
docker image prune --force > /dev/null
