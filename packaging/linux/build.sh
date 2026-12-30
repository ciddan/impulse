#!/bin/sh
# Builds what goes into every package.
set -eu
cd "$(dirname "$0")/../.."
# Packages are for other computers too, so nothing may be built for only this
# one's processor, as some systems set.
unset RUSTFLAGS CFLAGS CXXFLAGS LDFLAGS
cargo build --release --locked -p impulse-linux
python3 packaging/linux/credits.py >target/release/CREDITS
