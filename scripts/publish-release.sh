#!/usr/bin/env bash
# Publishes a build of Marathon as a release of this repository, on GitHub
# or Gitea (whichever is running the workflow), so that Obtainium can follow
# either one (docs/ANDROID.md "Releases and Obtainium").
#
# Usage: scripts/publish-release.sh <build-number> <commit-sha> <file>[#<asset-name>]...
#
# Each file becomes an asset, under the name after `#` if there is one. A
# SHA256SUMS asset covering them all is added. Environment (set by the
# workflow):
#   GITHUB_SERVER_URL   https://github.com, or the Gitea instance's URL
#   GITHUB_REPOSITORY   owner/name
#   RELEASE_TOKEN       a token that may create releases in this repository
#
# The release is tagged v0.1.<build-number>, matching the Android app's
# versionName (android/app/build.gradle.kts). Running it again for the same
# build replaces assets of the same name rather than failing.
set -euo pipefail

build=${1:?usage: $0 <build-number> <commit-sha> <file>[#name]...}
sha=${2:?commit sha}
shift 2
[ $# -gt 0 ] || { echo "no files to publish" >&2; exit 1; }
: "${GITHUB_SERVER_URL:?}" "${GITHUB_REPOSITORY:?}" "${RELEASE_TOKEN:?}"

tag="v0.1.$build"
notes="Build $build of $sha: the Android app (signed with Marathon's key, so it installs over the previous build), plus whichever of the Linux packages, the Windows zip, and the server this forge builds."

# Stage every asset under its final name, with checksums.
stage=$(mktemp -d)
for spec in "$@"; do
  file=${spec%%#*}
  name=${spec#*#}
  [ "$name" = "$spec" ] && name=$(basename "$file")
  cp "$file" "$stage/$name"
done
(cd "$stage" && sha256sum -- * > SHA256SUMS)

if [ "$GITHUB_SERVER_URL" = "https://github.com" ]; then
  export GH_TOKEN=$RELEASE_TOKEN
  if ! gh release view "$tag" --repo "$GITHUB_REPOSITORY" > /dev/null 2>&1; then
    gh release create "$tag" --repo "$GITHUB_REPOSITORY" --target "$sha" \
      --title "Marathon $tag" --notes "$notes" --latest=false
  fi
  gh release upload "$tag" "$stage"/* --clobber --repo "$GITHUB_REPOSITORY"
  # "Latest" is what Obtainium follows, and GitHub would give it to whichever
  # release was created last. Builds can finish out of order, so name the
  # highest build number explicitly.
  newest=$(gh release list --repo "$GITHUB_REPOSITORY" --limit 100 --json tagName -q '.[].tagName' |
    sed -n 's/^v0\.1\.\([0-9][0-9]*\)$/\1/p' | sort -n | tail -1)
  gh release edit "v0.1.$newest" --latest --repo "$GITHUB_REPOSITORY"
  exit 0
fi

# Gitea: repos/{owner}/{repo}/releases.
api="$GITHUB_SERVER_URL/api/v1/repos/$GITHUB_REPOSITORY"
auth=(-H "Authorization: token $RELEASE_TOKEN")
json=$stage.release.json

code=$(curl -sS "${auth[@]}" -o "$json" -w '%{http_code}' "$api/releases/tags/$tag")
if [ "$code" = 200 ]; then
  id=$(jq -r .id "$json")
else
  id=$(curl -sSf "${auth[@]}" -H 'Content-Type: application/json' -X POST "$api/releases" \
    -d "$(jq -n --arg t "$tag" --arg s "$sha" --arg n "Marathon $tag" --arg b "$notes" \
      '{tag_name: $t, target_commitish: $s, name: $n, body: $b, draft: false, prerelease: false}')" |
    jq -r .id)
  echo '{"assets":[]}' > "$json"
fi
for asset in "$stage"/*; do
  name=$(basename "$asset")
  # Drop an asset of this name left by an earlier attempt at this build.
  for old in $(jq -r --arg n "$name" '.assets[] | select(.name == $n) | .id' "$json"); do
    curl -sSf "${auth[@]}" -X DELETE "$api/releases/$id/assets/$old"
  done
  curl -sSf "${auth[@]}" -X POST "$api/releases/$id/assets?name=$name" \
    -F "attachment=@$asset" > /dev/null
  echo "Uploaded $name"
done
echo "Published $tag"
