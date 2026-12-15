#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")/../.."
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
git init -q --bare -b main "$work/remote.git"
git init -q -b main "$work/app"
cp release.sh "$work/app/"
cd "$work/app"
git config user.name 'Release test'
git config user.email 'ci@example.invalid'
git config commit.gpgsign false
git config tag.gpgSign false
git config push.followTags true
git remote add origin "$work/remote.git"

expect_failure() {
    local before
    before=$(git rev-parse HEAD)
    if ./release.sh "$@" > "$work/log" 2>&1; then
        echo "Unexpected success: $*" >&2
        exit 1
    fi
    [[ $(git rev-parse HEAD) == "$before" ]]
}

check_release() {
    local tag="v$1"
    [[ $(git cat-file -t "$tag") == tag ]]
    [[ $(git rev-parse "$tag^{commit}") == "$(git rev-parse HEAD)" ]]
    [[ $(git diff-tree --no-commit-id --name-only -r HEAD) == $'Cargo.lock\nCargo.toml' ]]
    [[ $(git diff HEAD^ HEAD -- Cargo.toml Cargo.lock | grep -Fxc "+version = \"$1\"") == 2 ]]
    git diff --quiet HEAD -- Cargo.toml Cargo.lock
}

# Use a fixed starting version so these tests also work after future releases.
cat > Cargo.toml <<'TOML'
[package]
name = "elgo"
version = "1.2.9"

[dependencies]
other = "1.2.9"
TOML
cat > Cargo.lock <<'TOML'
version = 4

[[package]]
name = "elgo"
version = "1.2.9"

[[package]]
name = "other"
version = "1.2.9"
TOML
git add Cargo.toml Cargo.lock release.sh
git commit -qm fixture
expect_failure
expect_failure --major --minor
expect_failure --push
expect_failure --unknown
expect_failure --version
expect_failure --version v1.3
expect_failure --version 1.03.0
expect_failure --version v1.3.0-rc1
expect_failure --version 1.3.0 --minor
expect_failure --version 1.3.0 --version 1.4.0
expect_failure --version v1.2.9
expect_failure --version 1.2.8
git diff --quiet HEAD -- Cargo.toml Cargo.lock

echo 'unrelated staged change' > notes
git add notes
./release.sh --patch
check_release 1.2.10
[[ $(git diff --cached --name-only) == notes ]]
[[ $(grep -c '^version = "1.2.9"$' Cargo.lock) == 1 ]]
[[ -z $(git ls-remote origin) ]]

./release.sh --minor
check_release 1.3.0
git checkout -qb feature
expect_failure --major --push
git checkout -q main
./release.sh --push --major
check_release 2.0.0
[[ $(git ls-remote --tags --refs origin | cut -f2) == refs/tags/v2.0.0 ]]
[[ $(git ls-remote origin refs/heads/main | cut -f1) == "$(git rev-parse HEAD)" ]]

git tag 2.0.1
expect_failure --patch
expect_failure --version v2.0.1
git diff --quiet HEAD -- Cargo.toml Cargo.lock

# A remote that refuses the tag must not receive the branch update either.
printf '#!/bin/sh\ncase "$1" in refs/tags/*) exit 1 ;; esac\n' > "$work/remote.git/hooks/update"
chmod +x "$work/remote.git/hooks/update"
if ./release.sh --minor --push > "$work/log" 2>&1; then
    echo 'Expected an atomic push rejection.' >&2
    exit 1
fi
check_release 2.1.0
[[ $(git ls-remote origin refs/heads/main | cut -f1) == "$(git rev-parse 'v2.0.0^{commit}')" ]]
[[ -z $(git ls-remote origin refs/tags/v2.1.0) ]]

# A higher tag may be local or only on origin. Compare 10 and 9 numerically.
mv "$work/remote.git/hooks/update" "$work/remote.git/hooks/update.disabled"
git tag v2.10.0
expect_failure --version 2.9.0
grep -Fq '2.10.0' "$work/log"
git -C "$work/remote.git" tag 2.12.0 main
expect_failure --version v2.11.0
grep -Fq '2.12.0' "$work/log"
expect_failure --version 2.12.0 --push
git diff --quiet HEAD -- Cargo.toml Cargo.lock

git tag v9.0.0-rc1
./release.sh --version v2.13.0
check_release 2.13.0
[[ -z $(git ls-remote origin refs/tags/v2.13.0) ]]
./release.sh --push --version 2.13.10
check_release 2.13.10
[[ $(git ls-remote origin refs/tags/v2.13.10 | cut -f1) == "$(git rev-parse v2.13.10)" ]]

git remote set-url origin "$work/unavailable.git"
expect_failure --version 2.14.0
grep -Fq 'Could not check release tags on origin' "$work/log"
git remote remove origin
./release.sh --version 2.14.0
check_release 2.14.0

echo '# user edit' >> Cargo.toml
expect_failure --minor
grep -qx '# user edit' Cargo.toml
