#!/usr/bin/env bash
set -euo pipefail

# Print only the numeric version. Empty output skips an ineligible tag.
if [[ ! $GITHUB_REF =~ ^refs/tags/v?([0-9]+\.[0-9]+\.[0-9]+)$ ]]; then
    echo "Skipping release: expected a tag like 0.1.0 or v0.1.0." >&2
    exit 0
fi
version=${BASH_REMATCH[1]}

# Peel annotated and lightweight tags to compare the commits they identify.
tagged=$(git rev-parse --verify "$GITHUB_REF^{commit}")
pushed=$(git rev-parse --verify "$GITHUB_SHA^{commit}")
if [[ $tagged != "$pushed" ]]; then
    echo "Release tag changed since the push." >&2
    exit 1
fi

if git merge-base --is-ancestor "$tagged" refs/remotes/origin/main; then
    echo "$version"
elif [[ $? == 1 ]]; then
    echo "Skipping release: tagged commit is outside main." >&2
else
    exit 1
fi
