#!/bin/sh
# Builds a deb from the checkout this file is in, into target/deb. It needs no
# Debian tools: a deb is two archives and a version number, packed with ar.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
repo=$(cd "$here/../../.." && pwd)

cd "$repo"
# The package is for other computers too, so nothing for only this processor.
unset RUSTFLAGS CFLAGS CXXFLAGS LDFLAGS
cargo build --release --locked -p impulse-linux

mkdir -p target/deb
work=$(mktemp -d "$repo/target/deb/work.XXXXXX")
trap 'rm -r -- "${work:?}"' EXIT
root=$work/root
"$here/../install.sh" "$root"
install -Dm644 "$here/copyright" "$root/usr/share/doc/impulse/copyright"
find "$root" -type d -exec chmod 755 {} +

mkdir "$work/control"
size=$(du -sk --apparent-size "$root" | cut -f1)
sed "/^Architecture:/a Installed-Size: $size" "$here/control" >"$work/control/control"
(cd "$root" && find . -type f -printf '%P\0' | sort -z | xargs -0 md5sum) >"$work/control/md5sums"
chmod 644 "$work/control"/*

pack() {
	tar --create --sort=name --owner=0 --group=0 --numeric-owner --format=gnu "$@" .
}
echo 2.0 >"$work/debian-binary"
pack --directory="$work/control" | gzip -9n >"$work/control.tar.gz"
pack --directory="$root" | xz -6 >"$work/data.tar.xz"

version=$(sed -n 's/^Version: //p' "$here/control")
deb=$repo/target/deb/impulse_${version}_amd64.deb
(
	cd "$work"
	# The order matters.
	ar rcD new.deb debian-binary control.tar.gz data.tar.xz
)
mv "$work/new.deb" "$deb"
echo "$deb"
