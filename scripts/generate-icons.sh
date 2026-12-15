#!/bin/bash
# Rebuild the checked-in native icons on macOS with resvg and ImageMagick 7.
set -euo pipefail
cd "$(dirname "$0")/../assets/app"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
setdir="$work/AppIcon.iconset"
mkdir "$setdir"

mark=linux/io.github.sanftwahre.elgo.svg

# Supersample the facets, especially at fractional display scales.
render() {
    local size=$1 source=$mark
    if (( size <= 40 )); then source=small.svg; fi
    resvg -w "$((size * 2))" "$source" "$work/goose.png"
    magick "$work/goose.png" -resize "${size}x${size}" -strip "PNG32:$2"
}

frames=()
for size in 16 20 24 32 40 48 64 96 128 256; do
    render "$size" "$work/$size.png"
    frames+=("$work/$size.png")
done
magick "${frames[@]}" "$work/app.ico"

resvg macos/tile.svg "$work/tile.png"
for size in 16 32 64 128 256 512 1024; do
    render "$((size * 72 / 100))" "$work/mark.png"
    magick "$work/tile.png" -resize "${size}x${size}" "$work/mark.png" \
        -gravity center -composite -strip "PNG32:$work/mac-$size.png"
done
for size in 16 32 128 256 512; do
    cp "$work/mac-$size.png" "$setdir/icon_${size}x${size}.png"
    cp "$work/mac-$((size * 2)).png" "$setdir/icon_${size}x${size}@2x.png"
done
iconutil -c icns "$setdir" -o "$work/AppIcon.icns"
render 512 "$work/electro-goose.png"
cp "$mark" ../electro-goose.svg
cp "$work/electro-goose.png" ../
cp "$work/AppIcon.icns" macos/
cp "$work/app.ico" windows/electro-goose.ico
for size in 16 24 32; do
    cp "$work/$size.png" linux/
done
