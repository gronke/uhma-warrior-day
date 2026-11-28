#!/usr/bin/env bash
# Brings the compose stack on this host up to date with main; uhma-deploy.service runs it every ten
# minutes, right after `git pull --ff-only` in /opt/uhma.
#
# 1. Renders a Traefik router, and with it a Let's Encrypt certificate, for every domain in DOMAINS
#    (comma-separated, in /opt/uhma/.env) whose A and AAAA records all name this host. Without
#    DOMAINS, it uses the reverse DNS name of the public IPv4 address.
# 2. Pulls the images, verifies the keyless cosign signature of the app image, and recreates what
#    changed.
set -euo pipefail
cd "$(dirname "$0")/.."

app_image=ghcr.io/gronke/uhma-warrior-day:main
cosign=ghcr.io/sigstore/cosign/cosign:v3.1.6@sha256:7d08ec40d6f6fd9ced81a498c367ee6d4dd90d73218f58a791f78661bdbef769
identity=https://github.com/gronke/uhma-warrior-day/.github/workflows/image.yml@refs/heads/main
issuer=https://token.actions.githubusercontent.com
routes=/var/lib/uhma/traefik

log() { echo "deploy: $*" >&2; }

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

domains=""
if [ -f .env ]; then
  domains=$(sed -n -E "s/^DOMAINS=[\"']?([^\"']*)[\"']?[[:space:]]*$/\1/p" .env | tail -n 1)
fi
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

compose=(docker compose --file compose.yaml)
"${compose[@]}" pull --quiet

# Fail closed: an image without a valid signature from the image workflow on main never starts.
digest=$(docker image inspect --format '{{index .RepoDigests 0}}' "$app_image")
docker run --rm --quiet "$cosign" verify "$digest" \
  --certificate-identity "$identity" --certificate-oidc-issuer "$issuer" > /dev/null

"${compose[@]}" up --detach --remove-orphans
docker image prune --force > /dev/null
