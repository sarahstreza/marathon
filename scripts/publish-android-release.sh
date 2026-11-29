#!/usr/bin/env bash
# Publishes the release APK as a release of this repository, on GitHub or
# Gitea (whichever is running the workflow), so that Obtainium can follow
# either one (docs/ANDROID.md "Releases and Obtainium").
#
# Usage: scripts/publish-android-release.sh <apk> <build-number> <commit-sha>
#
# Environment (set by the workflow):
#   GITHUB_SERVER_URL   https://github.com, or the Gitea instance's URL
#   GITHUB_REPOSITORY   owner/name
#   RELEASE_TOKEN       a token that may create releases in this repository
#
# The release is tagged v0.1.<build-number>, matching the APK's versionName
# (android/app/build.gradle.kts), and carries that one APK as its only
# asset, named Marathon-<versionName>.apk. Running it again for the same
# build replaces the asset rather than failing.
set -euo pipefail

apk=${1:?usage: $0 <apk> <build-number> <commit-sha>}
build=${2:?build number}
sha=${3:?commit sha}
: "${GITHUB_SERVER_URL:?}" "${GITHUB_REPOSITORY:?}" "${RELEASE_TOKEN:?}"

tag="v0.1.$build"
name="Marathon-0.1.$build.apk"
notes="Android build $build of $sha. Signed with Marathon's key, so it installs over the previous build."

if [ "$GITHUB_SERVER_URL" = "https://github.com" ]; then
  export GH_TOKEN=$RELEASE_TOKEN
  staged=$(mktemp -d)/$name
  cp "$apk" "$staged"
  if gh release view "$tag" --repo "$GITHUB_REPOSITORY" > /dev/null 2>&1; then
    gh release upload "$tag" "$staged" --clobber --repo "$GITHUB_REPOSITORY"
  else
    gh release create "$tag" "$staged" --repo "$GITHUB_REPOSITORY" \
      --target "$sha" --title "Android $tag" --notes "$notes" --latest
  fi
  exit 0
fi

# Gitea: https://docs.gitea.com/api (repos/{owner}/{repo}/releases).
api="$GITHUB_SERVER_URL/api/v1/repos/$GITHUB_REPOSITORY"
auth=(-H "Authorization: token $RELEASE_TOKEN")

release=$(curl -sS "${auth[@]}" -o /tmp/release.json -w '%{http_code}' "$api/releases/tags/$tag")
if [ "$release" = 200 ]; then
  id=$(jq -r .id /tmp/release.json)
  # Drop an asset left by an earlier attempt at this build.
  for asset in $(jq -r --arg n "$name" '.assets[] | select(.name == $n) | .id' /tmp/release.json); do
    curl -sSf "${auth[@]}" -X DELETE "$api/releases/$id/assets/$asset"
  done
else
  id=$(curl -sSf "${auth[@]}" -H 'Content-Type: application/json' -X POST "$api/releases" \
    -d "$(jq -n --arg t "$tag" --arg s "$sha" --arg n "Android $tag" --arg b "$notes" \
      '{tag_name: $t, target_commitish: $s, name: $n, body: $b, draft: false, prerelease: false}')" |
    jq -r .id)
fi
curl -sSf "${auth[@]}" -X POST "$api/releases/$id/assets?name=$name" \
  -F "attachment=@$apk" > /dev/null
echo "Published $name as $tag"
