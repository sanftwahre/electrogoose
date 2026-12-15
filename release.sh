#!/usr/bin/env bash
set -euo pipefail

usage() {
    echo 'Usage: ./release.sh (--major | --minor | --patch | --version [v]X.Y.Z) [--push]'
    echo 'An explicit version must exceed the package version and all release tags locally and on origin.'
    echo 'Commit the new version and create an annotated vX.Y.Z tag locally.'
    echo 'Use --push on main to push main and the new tag together to origin.'
}

fail() {
    echo "release.sh: $*" >&2
    exit 1
}

version_pattern='^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$'
mode=
push=false
while (( $# )); do
    case "$1" in
        --major|--minor|--patch|--version)
            [[ -z $mode ]] || fail 'Choose exactly one of --major, --minor, --patch or --version.'
            mode=$1
            if [[ $mode == --version ]]; then
                shift
                [[ $# -gt 0 ]] || fail '--version requires a value.'
                version=${1#v}
                [[ $version =~ $version_pattern ]] || fail 'Expected --version X.Y.Z or --version vX.Y.Z.'
            fi ;;
        --push) push=true ;;
        -h|--help) usage; exit 0 ;;
        *) usage >&2; fail "Unknown argument: $1" ;;
    esac
    shift
done
[[ -n $mode ]] || { usage >&2; exit 1; }

cd "$(dirname "$0")"
branch=$(git branch --show-current)
[[ -n $branch ]] || fail 'Check out a branch before creating a release.'
if $push && [[ $branch != main ]]; then
    fail '--push requires the main branch.'
fi
changes=$(git status --porcelain -- Cargo.toml Cargo.lock)
[[ -z $changes ]] || fail 'Commit or stash changes to Cargo.toml and Cargo.lock first.'

current=$(awk -F'"' '
    /^\[/ { package = ($0 == "[package]") }
    package && /^version *= *"/ { print $2 }
' Cargo.toml)
[[ $current =~ $version_pattern ]] ||
    fail 'Expected a numeric X.Y.Z package version in Cargo.toml.'
IFS=. read -r major minor patch <<< "$current"
case "$mode" in
    --major) version="$((major + 1)).0.0" ;;
    --minor) version="$major.$((minor + 1)).0" ;;
    --patch) version="$major.$minor.$((patch + 1))" ;;
esac
tag="v$version"

local_tags=$(git tag --list)
refs=
if $push || { [[ $mode == --version ]] && git remote get-url origin >/dev/null 2>&1; }; then
    refs=$(git ls-remote --refs origin refs/heads/main 'refs/tags/*') ||
        fail 'Could not check release tags on origin.'
fi

# Find the highest version at or above the target, comparing components numerically.
conflict=$(printf '%s\n' "$current" "$local_tags" "$refs" | awk -v target="$version" '
    BEGIN { split(target, highest, ".") }
    { sub(/^[[:xdigit:]]+[[:space:]]refs\/tags\//, "") }
    /^v?[0-9]+\.[0-9]+\.[0-9]+$/ {
        sub(/^v/, "")
        split($0, existing, ".")
        for (i = 1; i <= 3; i++) {
            if (existing[i] < highest[i]) next
            if (existing[i] > highest[i]) break
        }
        conflict = $0
        split(conflict, highest, ".")
    }
    END { print conflict }
')
[[ -z $conflict ]] || fail "Version $version must be greater than existing version $conflict."

if $push; then
    remote_main=$(awk '$2 == "refs/heads/main" { print $1 }' <<< "$refs")
    if [[ -n $remote_main ]] && ! git merge-base --is-ancestor "$remote_main" HEAD; then
        fail 'Update your local main from origin before releasing.'
    fi
fi

# Prepare both edits first. Only the app's own lockfile entry may change.
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
update_version() {
    awk -F'"' -v marker="$2" -v old="$current" -v new="$version" '
        /^\[/ { active = 0 }
        $0 == marker { active = 1 }
        active && /^version *= *"/ {
            if ($2 != old) exit 1
            sub(/"[^"]*"/, "\"" new "\"")
            count++
        }
        { print }
        END { if (count != 1) exit 1 }
    ' "$1" > "$work/$1" || fail "Expected one matching app version in $1."
}
update_version Cargo.toml '[package]'
update_version Cargo.lock 'name = "elgo"'

cp "$work/Cargo.toml" "$work/Cargo.lock" .
if ! git commit --only -m "Release $tag" -- Cargo.toml Cargo.lock; then
    # Preserve any edits made by a hook while trying to commit.
    for file in Cargo.toml Cargo.lock; do
        if cmp -s "$file" "$work/$file"; then
            git restore --worktree -- "$file"
        fi
    done
    fail 'Version commit failed. Check git status before retrying.'
fi
git tag -a "$tag" -m "elgo $version" ||
    fail "Version committed but tagging failed. Create $tag on this commit before pushing."
echo "Created $tag on $branch ($current -> $version)."

if $push; then
    git push --atomic --no-follow-tags origin refs/heads/main "refs/tags/$tag" ||
        fail "Release kept locally. After resolving the push error, retry: git push --atomic --no-follow-tags origin refs/heads/main refs/tags/$tag"
fi
