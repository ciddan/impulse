# Packages for Linux

All of them build the checkout they are in, and need [Rust](https://rustup.rs) and Python.

For Arch and its relatives:

```sh
cd packaging/linux/arch
makepkg -df
sudo pacman -U impulse-*.pkg.tar.zst
```

For Fedora 44 or later, and others with rpm, GTK 4.22 and libadwaita 1.9:

```sh
rpmbuild -bb --define "repo $PWD" packaging/linux/rpm/impulse.spec
```

For Debian 14, Ubuntu 26.04 or later, and their relatives. This builds on any system, and
the result is in `target/deb`:

```sh
packaging/linux/deb/build.sh
sudo apt install ./target/deb/impulse_*.deb
```

`build.sh` and `install.sh` build and put the files in place for all of them. `ci.sh` is what
the CI runs: it tests Impulse and builds, installs and starts the package in a fresh system. The desktop file and the icon are named
after the app's ID, `com.ciddan.impulse`, which is how GNOME and KDE find the icon for
the window.

The crash guard for WirePlumber is part of the package. Impulse only puts a copy in the
user's own folders when there is no package, because a guard that outlives Impulse means
silence.
