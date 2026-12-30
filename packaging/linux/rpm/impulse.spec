# Builds the checkout this file is in. From the top of the repository:
#
#     rpmbuild -bb --define "repo $PWD" packaging/linux/rpm/impulse.spec
%global debug_package %{nil}
# Or the name of the computer that built it would be in the package.
%global _buildhost localhost

Name:           impulse
Version:        %(sed -n 's/^version = "\(.*\)"/\1/p' %{repo}/crates/impulse-linux/Cargo.toml)
Release:        1%{?dist}
Summary:        EQ for your headphones, and surround for films
License:        MIT AND CC-BY-4.0
URL:            https://github.com/ciddan/impulse
ExclusiveArch:  x86_64

BuildRequires:  cargo
BuildRequires:  gcc
BuildRequires:  python3
BuildRequires:  pkgconfig(gtk4) >= 4.22
BuildRequires:  pkgconfig(libadwaita-1) >= 1.9
Requires:       gtk4 >= 4.22
Requires:       libadwaita >= 1.9
Requires:       hicolor-icon-theme
# The names of the packages with these differ between distributions.
Requires:       /usr/bin/pipewire
Requires:       /usr/bin/pw-cat
Requires:       /usr/bin/pw-dump
Requires:       /usr/bin/systemd-run
Requires:       /usr/bin/wireplumber

%description
Impulse corrects the sound of your headphones with measurements from AutoEq, and
plays films with 5.1 or 7.1 sound all around you. It works with PipeWire, for
everything you listen to.

%build
%{repo}/packaging/linux/build.sh

%install
%{repo}/packaging/linux/install.sh %{buildroot} %{_defaultlicensedir}/%{name}

%files
%license %{_defaultlicensedir}/%{name}/LICENSE
%license %{_defaultlicensedir}/%{name}/CREDITS
%license %{_defaultlicensedir}/%{name}/heads.md
%{_bindir}/impulse
%{_datadir}/applications/com.ciddan.impulse.desktop
%{_datadir}/icons/hicolor/*/apps/com.ciddan.impulse.*
%dir %{_datadir}/wireplumber
%dir %{_datadir}/wireplumber/scripts
%dir %{_datadir}/wireplumber/wireplumber.conf.d
%{_datadir}/wireplumber/scripts/impulse-guard.lua
%{_datadir}/wireplumber/wireplumber.conf.d/90-impulse-guard.conf
