#!/usr/bin/env bash
# Adds a Flatpak bundle of the Marathon player to a hosted Flatpak (OSTree)
# repository, so that `flatpak update` can follow releases. See
# docs/PACKAGING.md "Installing from the Flatpak repository".
#
# Usage: scripts/publish-flatpak-repo.sh <bundle.flatpak> <site-dir> <base-url>
#
# <site-dir> is the tree served at <base-url> (the gh-pages branch, checked
# out; it may be empty). The script leaves it holding:
#
#   repo/                       the OSTree repository (objects, summary, ...)
#   marathon.flatpakrepo        `flatpak remote-add` reads this
#   io.github.sarahstreza.Marathon.flatpakref   `flatpak install` reads this
#   index.html, .nojekyll       instructions; and Pages must serve repo/ as is
#
# Environment:
#   FLATPAK_GPG_KEY        optional: ASCII-armoured private key (no
#                          passphrase) that signs the commit and the summary.
#                          Without it the repository is unsigned and users
#                          must add it with --no-gpg-verify.
#   FLATPAK_KEEP_COMMITS   how many commits of the app to keep (default 5);
#                          older ones are pruned so the site stays small.
set -euo pipefail

bundle=${1:?usage: $0 <bundle.flatpak> <site-dir> <base-url>}
site=${2:?site directory}
base=${3:?base url}
base=${base%/}
keep=${FLATPAK_KEEP_COMMITS:-5}
app_id=io.github.sarahstreza.Marathon
runtime_repo=https://dl.flathub.org/repo/flathub.flatpakrepo
homepage=https://github.com/sarahstreza/marathon

mkdir -p "$site"
site=$(cd "$site" && pwd)
repo="$site/repo"

gpg_args=()
gpg_key_b64=
if [ -n "${FLATPAK_GPG_KEY:-}" ]; then
    gnupg=$(mktemp -d)
    trap 'rm -rf "$gnupg"' EXIT
    chmod 700 "$gnupg"
    printf '%s\n' "$FLATPAK_GPG_KEY" | gpg --homedir "$gnupg" --batch --quiet --import
    # The first (and only) secret key's fingerprint.
    fpr=$(gpg --homedir "$gnupg" --batch --list-secret-keys --with-colons | awk -F: '$1 == "fpr" { print $10; exit }')
    [ -n "$fpr" ] || { echo "FLATPAK_GPG_KEY has no secret key" >&2; exit 1; }
    gpg_args=(--gpg-homedir="$gnupg" --gpg-sign="$fpr")
    gpg_key_b64=$(gpg --homedir "$gnupg" --export "$fpr" | base64 -w0)
else
    echo "warning: FLATPAK_GPG_KEY is not set; publishing an unsigned repository" >&2
fi

# archive-z2 is what Flatpak clients pull over HTTP.
[ -d "$repo/objects" ] || ostree init --mode=archive-z2 --repo="$repo"

flatpak build-import-bundle "${gpg_args[@]}" "$repo" "$bundle"
# Writes the summary (and its signature), appstream data, and prunes
# everything but the last $keep commits of each ref.
flatpak build-update-repo "${gpg_args[@]}" --prune --prune-depth="$keep" "$repo"

touch "$site/.nojekyll"

{
    echo "[Flatpak Repo]"
    echo "Title=Marathon"
    echo "Comment=Marathon, a TV-channel style video player"
    echo "Url=$base/repo"
    echo "Homepage=$homepage"
    echo "DefaultBranch=master"
    [ -z "$gpg_key_b64" ] || echo "GPGKey=$gpg_key_b64"
} > "$site/marathon.flatpakrepo"

{
    echo "[Flatpak Ref]"
    echo "Title=Marathon"
    echo "Name=$app_id"
    echo "Branch=master"
    echo "Url=$base/repo"
    echo "IsRuntime=false"
    echo "RuntimeRepo=$runtime_repo"
    echo "Homepage=$homepage"
    [ -z "$gpg_key_b64" ] || echo "GPGKey=$gpg_key_b64"
} > "$site/$app_id.flatpakref"

if [ -n "$gpg_key_b64" ]; then
    add="flatpak remote-add --user --if-not-exists marathon $base/marathon.flatpakrepo"
else
    add="flatpak remote-add --user --if-not-exists --no-gpg-verify marathon $base/repo"
fi
cat > "$site/index.html" <<HTML
<!doctype html>
<meta charset="utf-8">
<title>Marathon Flatpak repository</title>
<h1>Marathon Flatpak repository</h1>
<p>Updated by every <a href="$homepage/releases">release</a>.</p>
<pre>$add
flatpak install marathon $app_id
flatpak update</pre>
<p>Or install in one step: <a href="$app_id.flatpakref">$app_id.flatpakref</a>.</p>
HTML
echo "Published $(basename "$bundle") to $repo"
