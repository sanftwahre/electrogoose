Name: elgo
Version: %{app_version}
Release: 1
Summary: Keyboard-first file explorer with split panes, SFTP and SSH terminals
License: MIT
URL: https://github.com/sanftwahre/electrogoose
# RPM detects linked libraries. GPUI loads these at runtime.
Requires: fontconfig, vulkan-loader, libwayland-client, libwayland-cursor, xdg-utils

%description
Browse local and remote files in independent workspaces with integrated SSH terminals.

%install
mkdir -p "%{buildroot}/usr"
cp -a "%{app_prefix}/." "%{buildroot}/usr/"

%files
/usr/bin/elgo
/usr/share/applications/io.github.sanftwahre.elgo.desktop
/usr/share/icons/hicolor/*/apps/io.github.sanftwahre.elgo.*
%license /usr/share/licenses/elgo
