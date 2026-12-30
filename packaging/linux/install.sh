#!/bin/sh
# Puts a built Impulse where a package wants it. Used by all packages.
#
#     install.sh ROOT [BINARY]
set -eu
root=$1
here=$(cd "$(dirname "$0")" && pwd)
repo=$here/../..
binary=${2:-$repo/target/release/impulse-linux}
app=com.ciddan.impulse
share=$root/usr/share

install -Dm755 "$binary" "$root/usr/bin/impulse"
strip "$root/usr/bin/impulse"
install -Dm644 "$here/$app.desktop" "$share/applications/$app.desktop"
# Without the byte order mark, which not every icon loader understands.
install -d "$share/icons/hicolor/scalable/apps"
sed '1s/^\xef\xbb\xbf//' "$repo/src-tauri/icons/source.svg" \
	>"$share/icons/hicolor/scalable/apps/$app.svg"
chmod 644 "$share/icons/hicolor/scalable/apps/$app.svg"
for size in 32 64 128; do
	install -Dm644 "$repo/src-tauri/icons/${size}x${size}.png" \
		"$share/icons/hicolor/${size}x${size}/apps/$app.png"
done

# The crash guard comes with the package, so it is gone when Impulse is.
guard=$repo/crates/impulse-linux/src
install -Dm644 "$guard/guard.lua" "$share/wireplumber/scripts/impulse-guard.lua"
install -Dm644 "$guard/guard.conf" "$share/wireplumber/wireplumber.conf.d/90-impulse-guard.conf"

install -Dm644 "$repo/crates/impulse-core/heads/README.md" "$share/doc/impulse/heads.md"
