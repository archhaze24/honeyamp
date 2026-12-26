#!/bin/sh
# Bundle the Linux release binary and notices produced by package.sh.
set -eu
cd "$(dirname "$0")/../.."
target=${CARGO_TARGET_DIR:-target}
out=${1:-$target/dist}
id=io.github.archhaze24.honeyamp
arch=$(flatpak --default-arch)
pkg=$(cargo pkgid -p honeyamp)
version=${pkg##*#}
version=${version##*@}
mkdir -p "$out"
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
app=$stage/build
install -Dm755 "$target/release/honeyamp" "$app/files/bin/honeyamp"
share=$app/files/share
install -Dm644 "packaging/linux/$id.desktop" -t "$share/applications"
install -Dm644 "packaging/linux/$id.xml" -t "$share/mime/packages"
mkdir -p "$share/icons"
cp -R packaging/linux/icons/hicolor "$share/icons/"
install -Dm644 LICENSE "$target/release/THIRD-PARTY.txt" -t "$share/licenses/$id"

# The binary is already built. Only the runtime is needed on the user's machine.
printf '[Application]\nname=%s\nruntime=org.freedesktop.Platform/%s/25.08\nsdk=org.freedesktop.Sdk/%s/25.08\n' \
    "$id" "$arch" "$arch" > "$app/metadata"
flatpak build-finish --command=honeyamp --socket=wayland --socket=fallback-x11 \
    --device=dri --socket=pulseaudio --share=network \
    --talk-name=org.kde.StatusNotifierWatcher "$app"
flatpak build-export "$stage/repo" "$app" stable
flatpak build-bundle --runtime-repo=https://dl.flathub.org/repo/flathub.flatpakrepo \
    "$stage/repo" "$out/honeyamp-$version-linux-$arch.flatpak" "$id" stable
