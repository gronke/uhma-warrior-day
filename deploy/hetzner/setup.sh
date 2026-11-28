#!/usr/bin/env bash
# Applies firewall.json as the Hetzner Cloud Firewall "uhma", attaches it to every server labelled
# role=uhma, and labels the servers given as arguments. The file holds the complete rules, so changes
# made in the console are reverted on the next run.
# Runs from a workstation with the hcloud CLI, jq and a Hetzner Cloud API token in HCLOUD_TOKEN (or
# HETZNER_API_KEY); the token never goes to CI or a server.
set -euo pipefail

export HCLOUD_TOKEN="${HCLOUD_TOKEN:-${HETZNER_API_KEY:?set HCLOUD_TOKEN or HETZNER_API_KEY to a Hetzner Cloud API token}}"
cd "$(dirname "$0")"

firewall=uhma
selector=role=uhma

for server in "$@"; do
  hcloud server add-label --overwrite "$server" "$selector" > /dev/null
  echo "server $server: labelled $selector"
done

if hcloud firewall describe "$firewall" > /dev/null 2>&1; then
  hcloud firewall replace-rules --rules-file firewall.json "$firewall" > /dev/null
  echo "firewall $firewall: rules replaced"
else
  hcloud firewall create --name "$firewall" --rules-file firewall.json > /dev/null
  echo "firewall $firewall: created"
fi

# Attached by label, so every server labelled role=uhma is covered, new ones from their first boot.
# shellcheck disable=SC2016 # $selector is a jq variable, bound with --arg
applied='.applied_to[] | select(.type == "label_selector" and .label_selector.selector == $selector)'
if ! hcloud firewall describe "$firewall" --output json | jq -e --arg selector "$selector" "$applied" > /dev/null; then
  hcloud firewall apply-to-resource --type label_selector --label-selector "$selector" "$firewall" > /dev/null
fi

hcloud firewall describe "$firewall" --output json | jq -r --arg selector "$selector" \
  '"firewall \(.name): \(.rules | length) rules, applied to \($selector): \([.applied_to[].applied_to_resources[]? | .server.id] | length) server(s)"'
