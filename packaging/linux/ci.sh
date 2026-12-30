#!/bin/sh
# Tests Impulse and builds, installs and starts its package, in a fresh system:
#
#     ci.sh SYSTEM [prepare] [test] [package]
#
# It does all three when none is named. The CI runs this in containers. To do the
# same here, with a copy of the checkout, because it runs as root and leaves its
# files behind:
#
#     podman run --rm -v COPY:/impulse:Z -w /impulse docker.io/library/ubuntu:26.04 \
#         packaging/linux/ci.sh ubuntu
#
# The package ends up in dist.
set -eu
system=$1
shift
[ $# -gt 0 ] || set -- prepare test package
repo=$(cd "$(dirname "$0")/../.." && pwd)
cd "$repo"
export CARGO_HOME="${CARGO_HOME:-/opt/cargo}" RUSTUP_HOME="${RUSTUP_HOME:-/opt/rustup}"
export PATH="$CARGO_HOME/bin:$PATH" DEBIAN_FRONTEND=noninteractive

prepare() {
	case $system in
	arch)
		pacman -Syu --noconfirm --needed base-devel curl dbus desktop-file-utils gtk4 \
			hicolor-icon-theme libadwaita pipewire pipewire-audio procps-ng python \
			wireplumber xorg-server-xvfb
		;;
	fedora)
		dnf install -y curl dbus-daemon desktop-file-utils gcc gtk4-devel libadwaita-devel \
			pipewire pipewire-utils procps-ng python3 rpm-build tar wireplumber \
			xorg-x11-server-Xvfb zstd
		;;
	ubuntu)
		apt-get update
		apt-get install -y --no-install-recommends build-essential ca-certificates curl dbus \
			desktop-file-utils libadwaita-1-dev libgtk-4-dev pipewire pipewire-bin procps \
			python3 wireplumber xvfb zstd
		;;
	*)
		echo "Unknown system: $system" >&2
		exit 1
		;;
	esac
	curl --proto '=https' -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal --no-modify-path
}

run_tests() {
	# The tests skip what they have no tools for. Here that would hide a mistake.
	for tool in dbus-daemon pipewire wireplumber wpctl pw-cat pw-cli pw-dump pw-link pkill; do
		command -v $tool >/dev/null || { echo "$tool is missing" >&2 && exit 1; }
	done
	cargo test --locked -p impulse-core -p impulse-linux
}

package() {
	# The cache may bring back packages of an older version.
	rm -rf dist target/deb target/rpm
	mkdir dist
	case $system in
	arch)
		# makepkg refuses to run as root.
		useradd --create-home builder
		chown -R builder "$repo" "$CARGO_HOME"
		(cd packaging/linux/arch && runuser -u builder -- env PATH="$PATH" \
			CARGO_HOME="$CARGO_HOME" RUSTUP_HOME="$RUSTUP_HOME" makepkg -df)
		cp packaging/linux/arch/*.pkg.tar.zst dist
		pacman -U --noconfirm dist/*.pkg.tar.zst
		;;
	fedora)
		# Rust comes from rustup instead of a package, so rpm can't see it.
		rpmbuild -bb --nodeps --define "repo $repo" --define "_topdir $repo/target/rpm" \
			packaging/linux/rpm/impulse.spec
		cp target/rpm/RPMS/x86_64/*.rpm dist
		dnf install -y dist/*.rpm
		;;
	ubuntu)
		packaging/linux/deb/build.sh
		cp target/deb/*.deb dist
		apt-get install -y --no-install-recommends ./dist/*.deb
		;;
	esac
	ls -l dist
}

start() {
	desktop-file-validate /usr/share/applications/com.ciddan.impulse.desktop
	export XDG_RUNTIME_DIR="$repo/target/run"
	mkdir -p "$XDG_RUNTIME_DIR"
	chmod 700 "$XDG_RUNTIME_DIR"
	# It should still be there after a while, which timeout reports as 124.
	status=0
	timeout 10 dbus-run-session -- xvfb-run -a impulse || status=$?
	[ $status = 124 ] || { echo "Impulse stopped with $status" >&2 && exit 1; }
}

for step in "$@"; do
	echo "::group::$step"
	case $step in
	prepare) prepare ;;
	test) run_tests ;;
	package)
		package
		start
		;;
	*) echo "Unknown step: $step" >&2 && exit 1 ;;
	esac
	echo "::endgroup::"
done
