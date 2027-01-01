#!/usr/bin/env bash
# With --check, verify without loading AUR credentials or uploading.
# The owner's rule (1 January 2027): the AUR is not touched unless they ask for it. --owner-asked says they did, and publishes.
set -euo pipefail
case "$*" in
    --owner-asked|--check) ;;
    *) echo 'usage: aur-publish.sh --check | --owner-asked (only when the owner asked for an AUR upload)' >&2; exit 2 ;;
esac
repo_root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd -P)"
work="$(mktemp -d)"
trap 'rm -rf -- "$work"' EXIT
mkdir "$work/source" "$work/build" "$work/recipe"
cp "$repo_root"/packaging/aur/{PKGBUILD,.SRCINFO,asscode.install} "$work/recipe/"
cd "$work/recipe"
makepkg --printsrcinfo > "$work/metadata"
diff -u .SRCINFO "$work/metadata" || { echo 'Regenerate .SRCINFO before publishing.' >&2; exit 1; }
field() { awk -v k="$1" '$1 == k { print $3 }' .SRCINFO; }
version="$(field pkgver)"
revision="$(field pkgrel)"
sha="$(field sha256sums)"
archive="$(field source)"
commit="${archive##*/}"
[[ "$commit" =~ ^[0-9a-f]{40}$ && "$sha" =~ ^[0-9a-f]{64}$ &&
   "$archive" == "asscode-$commit.tar.gz::https://codeload.github.com/TheAssFoundation/asscode/tar.gz/$commit" ]] || {
    echo 'Expected an immutable AssCode source revision and a SHA-256 digest.' >&2; exit 1;
}
SRCDEST="$work/source" BUILDDIR="$work/build" makepkg --verifysource -f
file="$work/source/asscode-$commit.tar.gz"
printf '%s  %s\n' "$sha" "$file" | sha256sum --strict --check
source_version=$(tar -xOzf "$file" "asscode-$commit/Cargo.toml" | sed -n 's/^version = "\(.*\)"$/\1/p')
[[ -n "$version" && -n "$revision" && "$source_version" == "$version-$revision" ]] || {
    echo "Archive version $source_version differs from recipe $version-$revision" >&2; exit 1;
}
if [[ $1 == --check ]]; then
    echo "Verified AssCode $version-$revision source at $commit. No upload."
    exit 0
fi

# A push to main alone is not a published GitHub release.
latest="$(gh release view --repo TheAssFoundation/asscode --json tagName,name --jq '[.tagName,.name] | join(" ")')"
[[ "$latest" == "v$source_version AssCode $source_version" ]] || {
    echo "Latest GitHub release ($latest) does not match AssCode $source_version" >&2; exit 1;
}

# AUR transport authentication is separate from archive integrity.
key="${AUR_KEY:-$HOME/.ssh/aur}"
[[ -f "$key" ]] || { echo "no AUR key at $key" >&2; exit 1; }
export GIT_SSH_COMMAND="ssh -i $key -o IdentitiesOnly=yes -o StrictHostKeyChecking=accept-new"

git clone -q ssh://aur@aur.archlinux.org/asscode.git "$work/asscode"
cp PKGBUILD .SRCINFO asscode.install "$work/asscode/"
cd "$work/asscode"
git add PKGBUILD .SRCINFO asscode.install
if git diff --cached --quiet; then echo "AUR already up to date"; exit 0; fi
if [[ -n "${ASSCODE_AUR_BASE_TREE:-}" && "$(git rev-parse 'HEAD^{tree}')" != "$ASSCODE_AUR_BASE_TREE" ]]; then
    echo 'AUR has changed since the source was reviewed. Inspect the new recipe before publishing.' >&2
    exit 1
fi
git -c user.name="TheAssFoundation" -c user.email="356856693+TheAssFoundation@users.noreply.github.com" commit -q -m "asscode $version-$revision"
git push -q origin HEAD:master
published=$(git ls-remote --exit-code origin refs/heads/master)
[[ "${published%%[[:space:]]*}" == "$(git rev-parse HEAD)" ]] || {
    echo 'AUR HEAD differs after the push. Check the remote before retrying.' >&2
    exit 1
}
echo "published: https://aur.archlinux.org/packages/asscode ($version-$revision)"
