#!/usr/bin/env bash
# Brings the compose stack on this host up to date with main; uhma-deploy.service runs it every ten
# minutes, right after `git pull --ff-only` in /opt/uhma.
#
# 1. Renders a Traefik router, and with it a Let's Encrypt certificate, for every domain in DOMAINS
#    (comma-separated, in /opt/uhma/.env) whose A and AAAA records all name this host. Without
#    DOMAINS, it uses the reverse DNS name of the public IPv4 address.
# 2. Pulls the images, logging in to GHCR first where GHCR_USER and GHCR_TOKEN in .env allow a
#    private image, verifies the keyless cosign signature of the app image, and recreates what
#    changed; the app keeps its database in /var/lib/uhma/data.
set -euo pipefail
cd "$(dirname "$0")/.."

app_image=ghcr.io/gronke/uhma-warrior-day:main
cosign=ghcr.io/sigstore/cosign/cosign:v3.1.6@sha256:7d08ec40d6f6fd9ced81a498c367ee6d4dd90d73218f58a791f78661bdbef769
identity=https://github.com/gronke/uhma-warrior-day/.github/workflows/image.yml@refs/heads/main
issuer=https://token.actions.githubusercontent.com
routes=/var/lib/uhma/traefik
data=/var/lib/uhma/data

log() { echo "deploy: $*" >&2; }

# A variable of the host's .env, without quotes; empty when .env or the variable is missing.
env_value() {
  [ -f .env ] || return 0
  sed -n -E "s/^$1=[\"']?([^\"']*)[\"']?[[:space:]]*$/\1/p" .env | tail -n 1
}

# The A and AAAA records of a domain, without CNAME targets; fails when DNS does not answer.
records() {
  local answer
  answer=$(dig +short +time=3 +tries=2 A "$1" && dig +short +time=3 +tries=2 AAAA "$1") || return 1
  grep -E '^[0-9]+(\.[0-9]+){3}$|^[0-9a-f:]+$' <<<"$answer" || true
}

render_routers() {
  echo "# Rendered by deploy/deploy.sh for the domains that resolve to this host; every run replaces it."
  echo "http:"
  echo "  routers:"
  local domain
  for domain in "$@"; do
    cat <<EOF
    ${domain//./-}:
      rule: Host(\`${domain}\`)
      entryPoints: [websecure]
      service: app
      tls:
        certResolver: letsencrypt
EOF
  done
}

# DNS has to point at the addresses of the interface that carries the default route.
uplink=$(ip -o route get 1.1.1.1 | sed -E 's/.* dev ([^ ]+) .*/\1/')
mapfile -t addresses < <(ip -o addr show dev "$uplink" scope global | awk '{ sub(/\/.*/, "", $4); print $4 }')

domains=$(env_value DOMAINS)
if [ -z "$domains" ]; then
  ipv4=$(ip -4 -o route get 1.1.1.1 | sed -E 's/.* src ([0-9.]+) .*/\1/')
  domains=$(dig +short -x "$ipv4" | sed -n 's/\.$//p' | head -n 1)
fi

served=()
dns_down=""
IFS=',' read -r -a requested <<<"${domains,,}"
for domain in "${requested[@]}"; do
  domain=${domain//[[:space:]]/}
  [ -n "$domain" ] || continue
  if ! [[ $domain =~ ^([a-z0-9]([a-z0-9-]*[a-z0-9])?\.)+[a-z]([a-z0-9-]*[a-z0-9])?$ ]]; then
    log "$domain is no valid domain name, skipped"
    continue
  fi
  if ! found=$(records "$domain"); then
    log "DNS did not answer for $domain, so the routes stay as they are"
    dns_down=1
    break
  fi
  if [ -z "$found" ]; then
    log "$domain has no A or AAAA record, skipped"
    continue
  fi
  for record in $found; do
    if ! printf '%s\n' "${addresses[@]}" | grep -qxF -- "$record"; then
      log "$domain resolves to $record, which is no address of this host, skipped"
      continue 2
    fi
  done
  served+=("$domain")
done

install -d -m 0755 "$routes"
install -m 0644 deploy/traefik/services.yaml "$routes/services.yaml.tmp"
mv "$routes/services.yaml.tmp" "$routes/services.yaml"
if [ -z "$dns_down" ]; then
  log "serving ${served[*]:-no domain}"
  if [ "${#served[@]}" -gt 0 ]; then
    render_routers "${served[@]}" > "$routes/routers.yaml.tmp"
    mv "$routes/routers.yaml.tmp" "$routes/routers.yaml"
  else
    # Traefik refuses an empty routers map, so serving no domain means having no routers file.
    rm -f "$routes/routers.yaml"
  fi
fi

# The app's CSRF secret belongs to the host: generated once into .env, which compose reads.
if [ -z "$(env_value UHMA_CSRF_SECRET)" ]; then
  (umask 077 && printf 'UHMA_CSRF_SECRET=%s\n' "$(od -An -N32 -tx1 /dev/urandom | tr -d ' \n')" >> .env)
  log "generated UHMA_CSRF_SECRET in .env"
fi

# Registry credentials live in a Docker configuration of their own, which the pull and the
# signature check read; without GHCR_USER and GHCR_TOKEN, the image is pulled anonymously.
export DOCKER_CONFIG=/var/lib/uhma/docker
install -d -m 0700 "$DOCKER_CONFIG"
ghcr_user=$(env_value GHCR_USER)
ghcr_token=$(env_value GHCR_TOKEN)
if [ -n "$ghcr_user" ] && [ -n "$ghcr_token" ]; then
  if ! out=$(printf '%s' "$ghcr_token" | docker login ghcr.io --username "$ghcr_user" --password-stdin 2>&1); then
    log "logging in to ghcr.io failed: $out"
    exit 1
  fi
fi

compose=(docker compose --file compose.yaml)
"${compose[@]}" pull --quiet

# Fail closed: an image without a valid signature from the image workflow on main never starts.
# cosign runs as root with every capability dropped, so it can read the root-only credentials.
digest=$(docker image inspect --format '{{index .RepoDigests 0}}' "$app_image")
docker run --rm --quiet --user 0:0 --cap-drop ALL --security-opt no-new-privileges:true \
  --env DOCKER_CONFIG=/docker --volume "$DOCKER_CONFIG:/docker:ro" \
  "$cosign" verify "$digest" \
  --certificate-identity "$identity" --certificate-oidc-issuer "$issuer" > /dev/null

# The app runs as distroless' nonroot user (65532) and keeps its SQLite database here.
install -d -m 0700 -o 65532 -g 65532 "$data"
"${compose[@]}" up --detach --remove-orphans
docker image prune --force > /dev/null
