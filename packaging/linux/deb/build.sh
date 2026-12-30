#!/bin/sh
# Builds a deb from the checkout this file is in, into target/deb. It needs no
# Debian tools: a deb is two archives and a version number, packed with ar.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
repo=$(cd "$here/../../.." && pwd)

version=$(sed -n 's/^version = "\(.*\)"/\1/p' "$repo/crates/impulse-linux/Cargo.toml")-1

"$here/../build.sh"
cd "$repo"
mkdir -p target/deb
work=$(mktemp -d "$repo/target/deb/work.XXXXXX")
trap 'rm -r -- "${work:?}"' EXIT
root=$work/root
doc=/usr/share/doc/impulse
"$here/../install.sh" "$root" $doc
# Debian wants the whole license in this one file, indented.
rm "$root$doc/LICENSE"
{
	cat "$here/copyright"
	printf '\nLicense: MIT\n'
	sed -n '/^Permission/,$ { s/^$/./; s/^/ /; p }' LICENSE
} >"$root$doc/copyright"
chmod 644 "$root$doc/copyright"
find "$root" -type d -exec chmod 755 {} +

mkdir "$work/control"
size=$(du -sk --apparent-size "$root" | cut -f1)
sed "s/@VERSION@/$version/; /^Architecture:/a Installed-Size: $size" "$here/control" >"$work/control/control"
(cd "$root" && find . -type f -printf '%P\0' | sort -z | xargs -0 md5sum) >"$work/control/md5sums"
chmod 644 "$work/control"/*

pack() {
	tar --create --sort=name --owner=0 --group=0 --numeric-owner --format=gnu "$@" .
}
echo 2.0 >"$work/debian-binary"
pack --directory="$work/control" | gzip -9n >"$work/control.tar.gz"
pack --directory="$root" | xz -6 >"$work/data.tar.xz"

deb=$repo/target/deb/impulse_${version}_amd64.deb
(
	cd "$work"
	# The order matters.
	ar rcD new.deb debian-binary control.tar.gz data.tar.xz
)
mv "$work/new.deb" "$deb"
echo "$deb"
