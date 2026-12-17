#!/usr/bin/env bash
set -euo pipefail

fail() {
    echo "build-linux.sh: $*" >&2
    exit 1
}

usage() {
    echo 'Usage: ./scripts/build-linux.sh [--docker amd64|arm64|both] [all|deb|rpm|nix]'
    echo 'Build Linux packages in target/dist (default: all formats on native Linux).'
}

platforms=()
if [[ ${1:-} == --docker ]]; then
    case ${2:-} in
        amd64|arm64) platforms=("$2") ;;
        both) platforms=(amd64 arm64) ;;
        *) usage >&2; exit 1 ;;
    esac
    shift 2
fi

format=${1:-all}
(( $# <= 1 )) || { usage >&2; exit 1; }
case "$format" in
    all|deb|rpm|nix) ;;
    -h|--help) usage; exit 0 ;;
    *) usage >&2; exit 1 ;;
esac
cd "$(dirname "$0")/.."
if (( ${#platforms[@]} )); then
    for platform in "${platforms[@]}"; do
        docker build --platform "linux/$platform" -f scripts/linux/Dockerfile \
            --build-arg "FORMAT=$format" --build-arg "EG_RELEASE_VERSION=${EG_RELEASE_VERSION:-}" \
            --output type=local,dest=target/dist .
    done
    exit 0
fi
[[ $(uname -s) == Linux ]] || fail 'Run on Linux or use --docker amd64, arm64 or both.'

want() { [[ $format == all || $format == "$1" ]]; }
require() {
    for tool in "$@"; do
        command -v "$tool" >/dev/null || fail "Missing $tool. See docs/guides/development.md."
    done
}
require cargo rustc desktop-file-validate
if want deb; then require dpkg-deb dpkg-shlibdeps; fi
if want rpm; then require rpmbuild rpm; fi
if want nix; then require nix-build; fi

host=$(rustc -vV | awk '$1 == "host:" { print $2 }')
case "$host" in
    x86_64-unknown-linux-gnu) deb_arch=amd64 ;;
    aarch64-unknown-linux-gnu) deb_arch=arm64 ;;
    *) fail "Unsupported Rust host: $host" ;;
esac
arch=${host%%-*}
version=${EG_RELEASE_VERSION:-}
if [[ -z $version ]]; then
    unset EG_RELEASE_VERSION
    version=$(awk -F'"' '
        /^\[/ { package = ($0 == "[package]") }
        package && /^version *= *"/ { print $2 }
    ' Cargo.toml)
fi
[[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || fail 'Expected a numeric X.Y.Z release version.'

cargo build --locked --release --bin elgo --target "$host" --target-dir target
mkdir -p target/dist
work=$(mktemp -d "$PWD/target/linux.XXXXXXXX")
trap 'rm -rf "$work"' EXIT
prefix="$work/debian/elgo/usr"
install -Dm755 "target/$host/release/elgo" "$prefix/bin/elgo"
XDG_DATA_HOME="$prefix/share" ./scripts/install-linux-launcher.sh
desktop-file-validate "$prefix"/share/applications/*.desktop
licenses="$prefix/share/licenses/elgo"
install -Dm644 LICENSE "$licenses/LICENSE"
install -m644 assets/fonts/OFL.txt "$licenses/"
install -m644 assets/icons/phosphor/LICENSE "$licenses/Phosphor-LICENSE.txt"

mkdir "$work/dist"
if want rpm; then
    rpmbuild -bb --define "_topdir $work/rpm" --define "_rpmdir $work/dist" \
        --define '_rpmfilename %{NAME}-%{VERSION}-%{RELEASE}.%{ARCH}.rpm' \
        --define "app_version $version" --define "app_prefix $prefix" scripts/linux/elgo.spec
    rpm -K "$work/dist/elgo-$version-1.$arch.rpm"
fi

if want nix; then
    name="elgo-$version-nixos-$arch"
    mkdir "$work/$name"
    sed -e "s/@version@/$version/g" -e "s/@arch@/$arch/g" \
        scripts/linux/default.nix.in > "$work/$name/default.nix"
    cp -a "$prefix" "$work/$name/usr"
    nix-build "$work/$name" --no-out-link
    tar -C "$work" --owner=0 --group=0 -czf "$work/dist/$name.tar.gz" "$name"
fi

if want deb; then
    # dpkg-shlibdeps reads debian/control and the host's installed symbols files.
    touch "$work/debian/control"
    mkdir "$work/debian/elgo/DEBIAN"
    deps=$(cd "$work" && dpkg-shlibdeps -O debian/elgo/usr/bin/elgo)
    [[ $deps == shlibs:Depends=?* ]] || fail 'Could not determine Debian runtime dependencies.'
    cat > "$work/debian/elgo/DEBIAN/control" <<CONTROL
Package: elgo
Version: $version-1
Section: utils
Priority: optional
Architecture: $deb_arch
Maintainer: Elgo maintainers <sanftwahre@users.noreply.github.com>
Homepage: https://github.com/sanftwahre/electrogoose
Depends: ${deps#shlibs:Depends=}, libfontconfig1, libvulkan1, libwayland-client0, libwayland-cursor0, xdg-utils
Description: Keyboard-first file explorer with split panes, SFTP and SSH terminals
CONTROL
    install -Dm644 LICENSE "$prefix/share/doc/elgo/copyright"
    deb="$work/dist/elgo_${version}-1_${deb_arch}.deb"
    dpkg-deb --root-owner-group --build "$work/debian/elgo" "$deb"
    dpkg-deb --info "$deb"
fi

if [[ $format == all ]]; then
    (cd "$work/dist" && sha256sum elgo* > "SHA256SUMS-linux-$arch")
fi
for package in "$work"/dist/*; do
    mv -f "$package" target/dist/
    echo "Built target/dist/${package##*/}"
done
