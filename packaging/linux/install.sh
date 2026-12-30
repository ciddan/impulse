#!/bin/sh
# Puts what build.sh made where a package wants it. Used by all packages.
#
#     install.sh ROOT [FOLDER FOR LICENSES]
set -eu
root=$1
licenses=$root${2:-/usr/share/licenses/impulse}
repo=$(cd "$(dirname "$0")/../.." && pwd)
app=com.ciddan.impulse
share=$root/usr/share

install -Dm755 "$repo/target/release/impulse-linux" "$root/usr/bin/impulse"
strip "$root/usr/bin/impulse"
install -Dm644 "$repo/packaging/linux/$app.desktop" "$share/applications/$app.desktop"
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

install -Dm644 "$repo/LICENSE" "$licenses/LICENSE"
install -Dm644 "$repo/target/release/CREDITS" "$licenses/CREDITS"
install -Dm644 "$repo/crates/impulse-core/heads/README.md" "$licenses/heads.md"
