#!/bin/sh
# The executable must be on the desktop session's PATH.
set -eu
cd "$(dirname "$0")/../assets/app"
data=${XDG_DATA_HOME:-"$HOME/.local/share"}
id=io.github.sanftwahre.elgo
theme="$data/icons/hicolor"
install -d "$data/applications" "$theme/scalable/apps"
install -m 644 "linux/$id.svg" "$theme/scalable/apps/$id.svg"
for size in 16 24 32; do
    dir="$theme/${size}x${size}/apps"
    install -d "$dir"
    install -m 644 "linux/$size.png" "$dir/$id.png"
done
install -m 644 "linux/$id.desktop" "$data/applications/"
