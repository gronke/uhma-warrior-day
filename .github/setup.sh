#!/usr/bin/env bash
# Applies the repository settings and every ruleset in .github/rulesets/ to the GitHub repository
# of this checkout (or $GH_REPO), creating or updating each ruleset by its name.
# Needs the gh CLI, jq and a GITHUB_TOKEN with administration rights on the repository.
set -euo pipefail

: "${GITHUB_TOKEN:?set GITHUB_TOKEN to a token with administration rights on the repository}"
# gh prefers GH_TOKEN over GITHUB_TOKEN; pin it, so an unrelated GH_TOKEN cannot take over.
export GH_TOKEN="$GITHUB_TOKEN"

cd "$(dirname "$0")/.."
repo="${GH_REPO:-$(gh repo view --json nameWithOwner --jq .nameWithOwner)}"
echo "Configuring $repo"

# A linear history has no merge commits, so offer only squash and rebase merges.
gh api --method PATCH "repos/$repo" \
  -F allow_merge_commit=false \
  -F allow_squash_merge=false \
  -F allow_rebase_merge=true \
  -F delete_branch_on_merge=true \
  --silent
echo "rebase merge allowed, branches deleted after merge"

for file in .github/rulesets/*.json; do
  name=$(jq -er .name "$file")
  id=$(gh api --paginate "repos/$repo/rulesets" --jq ".[] | select(.name == \"$name\") | .id")
  if [ -n "$id" ]; then
    gh api --method PUT "repos/$repo/rulesets/$id" --input "$file" --silent
    echo "ruleset $name: updated ($id)"
  else
    gh api --method POST "repos/$repo/rulesets" --input "$file" --silent
    echo "ruleset $name: created"
  fi
done
