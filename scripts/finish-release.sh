#!/usr/bin/env bash
# Run on the maintainer's Arch machine, after building and testing the reviewed AUR pin. It uploads to the AUR, so only when
# the owner asked for that: finish-release.sh COMMIT --owner-asked. Everyday work goes through scripts/ship.sh.
set -euo pipefail
die() { printf 'Stopped. %s\n' "$*" >&2; exit 1; }
cd -- "$(dirname -- "$0")/.."
repo=TheAssFoundation/asscode
head=$(git rev-parse HEAD)
[[ $# == 2 && "$1" == "$head" && "$2" == --owner-asked ]] ||
    die "Pass the full approved packaging commit, here $head, and --owner-asked when the owner asked for an AUR upload."
[[ -z $(git status --porcelain) ]] || die 'Use a clean checkout.'
version=$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml)
[[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+-[0-9]+$ ]] || die 'Unexpected workspace version.'
tag="v$version"
[[ -s packaging/release-notes/$tag.md ]] || die "Missing notes for $tag."
source_commit=$(sed -n 's/^_commit=//p' packaging/aur/PKGBUILD)
[[ $(git rev-parse HEAD^) == "$source_commit" ]] || die 'Use a checkout with the reviewed source as the parent (depth >= 2).'
[[ -f "${AUR_KEY:-$HOME/.ssh/aur}" ]] || die 'Set AUR_KEY to your local maintainer key or use ~/.ssh/aur.'
gh auth status --hostname github.com --active >/dev/null
gh attestation verify --help | grep -q -- '--source-digest' || die 'Update github-cli to verify the release commit.'
api() { gh api --hostname github.com "repos/$repo/$1" "${@:2}"; }
# AUR must still hold the recipe of the last published release. The source commit's own copy already has the new version.
# The first match is picked inside jq: "| head -n1" ended the script with a broken pipe (exit 141).
previous=$(api releases --jq "[.[] | select(.draft | not) | .tag_name | select(. != \"$tag\")][0] // empty")
[[ -n $previous ]] || die 'No earlier release found to compare AUR with.'
export ASSCODE_AUR_BASE_TREE
ASSCODE_AUR_BASE_TREE=$(api "contents/packaging?ref=$previous" --jq '.[] | select(.name == "aur") | .sha')
[[ $ASSCODE_AUR_BASE_TREE =~ ^[0-9a-f]{40}$ ]] || die "Cannot read the recipe of $previous."
current() {
    [[ $(api commits/main --jq .sha) == "$head" ]] || die 'GitHub main differs from the approved commit.'
}
current
# The CI workflow was removed on 29 December 2026 (Arch-only scope); docs/releasing.md lists the checks to run here instead.
# If the commit has one again, it must have passed.
if git cat-file -e "$head:.github/workflows/ci.yml" 2>/dev/null; then
    ci=$(gh run list --repo "$repo" --workflow ci.yml --event push --branch main --commit "$head" \
        --limit 1 --json conclusion --jq '.[0].conclusion')
    [[ $ci == success ]] || die "Main CI has not passed for $head. Check Actions and rerun after success."
fi
scripts/aur-publish.sh --check
existing=$(api "git/matching-refs/tags/$tag" --jq ".[] | select(.ref == \"refs/tags/$tag\") | .object.sha")
if [[ -z $existing ]]; then
    current
    echo "Creating $tag at $head"
    existing=$(api git/refs -X POST -f ref="refs/tags/$tag" -f sha="$head" --jq .object.sha)
fi
[[ $existing == "$head" ]] || die "Existing $tag differs. No tag was moved."
echo "Checking the GitHub release build for $tag"
for i in {1..24}; do
    run=$(gh run list --repo "$repo" --workflow release.yml --event push --commit "$head" \
        --limit 1 --json databaseId --jq '.[0].databaseId // empty')
    [[ -z $run ]] || break
    sleep 5
done
[[ $run =~ ^[0-9]+$ ]] || die 'No release run yet. This command can be retried.'
gh run watch "$run" --repo "$repo" --interval 10 --exit-status
[[ $(gh run view "$run" --repo "$repo" --json conclusion --jq .conclusion) == success ]] || die 'Release workflow failed.'
out=$(mktemp -d)
trap 'rm -rf -- "$out"' EXIT
asset="asscode-$version-x86_64-linux.tar.gz"
gh release download "$tag" --repo "$repo" --dir "$out" -p "$asset" -p "$asset.sha256"
(
    cd "$out"
    sha256sum "$asset" | diff -u "$asset.sha256" -
    gh attestation verify "$asset" --repo "$repo" --signer-workflow "$repo/.github/workflows/release.yml" \
        --source-ref "refs/tags/$tag" --source-digest "$head"
)
current
scripts/aur-publish.sh --owner-asked
