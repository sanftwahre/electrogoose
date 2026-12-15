#!/usr/bin/env bash
set -euo pipefail

script="$(cd "$(dirname "$0")" && pwd)/release-version.sh"
repo=$(mktemp -d)
trap 'rm -rf "$repo"' EXIT
cd "$repo"
git init -q -b main
git config user.name 'Release test'
git config user.email 'ci@example.invalid'
git config commit.gpgsign false
git config tag.gpgSign false

git commit -qm first --allow-empty
git tag 0.1.0
git commit -qm second --allow-empty
git tag -a v12.34.56 -m release
git update-ref refs/remotes/origin/main HEAD
git checkout -qb feature
git commit -qm unmerged --allow-empty
git tag v0.2.0

check_version() {
    local actual
    actual=$(GITHUB_REF="$1" GITHUB_SHA="$(git rev-parse "$2")" bash "$script")
    if [[ $actual != "$3" ]]; then
        echo "Unexpected version for $1: '$actual', expected '$3'" >&2
        exit 1
    fi
}

check_version refs/tags/0.1.0 0.1.0 0.1.0
check_version refs/tags/v12.34.56 main 12.34.56
check_version refs/tags/v12.34.56 v12.34.56 12.34.56
check_version refs/tags/v0.2.0 feature ''
check_version refs/heads/v0.1.0 main ''
for tag in v1.0 v0.1.0-rc1 V0.1.0 1x2x3 1.2.3.4; do
    check_version "refs/tags/$tag" main ''
done

if GITHUB_REF=refs/tags/0.1.0 GITHUB_SHA=$(git rev-parse main) bash "$script"; then
    echo 'Expected a moved tag to fail.' >&2
    exit 1
fi
