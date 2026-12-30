# Plan: a native Windows app

Replace the Windows app's web interface (Tauri and Svelte) with native Windows controls
(WinUI 3, through Microsoft's `windows-reactor`). Equalizer APO stays, and the Linux app isn't
affected.

## What changes for the user

|  | 1.1.0 | Native |
| --- | --- | --- |
| Memory in the tray | not measured | 1.4 MB in the trial, somewhat more with everything in it |
| Memory with the window open | 105–142 MB | about 107 MB |
| Processes | 7 | 1 in the tray, 2 with the window open |
| Download | 4 MB | 17 MB |
| Installed | 15 MB | 66 MB |

Settings, profiles, start with Windows, the Start menu entry and updates carry over. Every
feature of 1.1.0 is in the first native release, and nothing is redesigned along the way.

## How it's built

One program, `impulse.exe`, that runs as two processes:

- **The tray process** always runs. It has the tray icon and does all the work: settings,
  Equalizer APO's files, downloads, devices and updates. It never loads WinUI.
- **The window process** starts when the window opens and ends when it closes, which gives back
  all its memory. It only shows things and asks the tray process to change them.

They talk over the window process's own input and output, one JSON message per line. No other
program can connect to that, and when one of them ends, the other notices.

If the window crashes, the sound and the tray icon aren't affected. An update can still be
installed from the tray menu, so a broken window can be repaired by an update.

## How 1.1.0 updates

1.1.0 downloads `latest.json` from the latest GitHub release, checks the installer's signature,
runs the installer with `/P /UPDATE /R`, and quits. The native version has to fit that exactly.

| Must stay the same | Why |
| --- | --- |
| The key that signs updates | 1.1.0 refuses anything else |
| `latest.json`, its address and its `windows-x86_64` entries | It's where 1.1.0 looks |
| The product name, publisher and `%LOCALAPPDATA%\Impulse\impulse.exe` | The new version replaces the old one, and start with Windows keeps working |
| `com.ciddan.impulse` in `%APPDATA%`, and the format of `state.json` | Settings are kept, also when going back to 1.1.0 |

**Tauri's installer builder stays, only for the installer.** It can package a program that isn't
a Tauri app. Tried with the trial: it built and signed a 17 MB installer, with the same install,
update and uninstall steps as today. That installer has not been run yet.

The new app checks for updates itself: the same file, signature check and installer options. It
checks once a day, where 1.1.0 only checks when it starts. It still never installs without a
click.

Details to get right:

- When 1.1.0 was started by Windows, it passes `--minimized` on, and the new version would start
  without a window after the update. The first start of a new version opens the window.
- The installer never removes files that a newer version no longer has. With about 200 runtime
  files, old and new ones could mix, so the installer gets a step that cleans up.
- The installer asks to install Equalizer APO when it's missing. During an update it shouldn't.
- 1.1.0 leaves about 33 MB of web data in `%LOCALAPPDATA%\com.ciddan.impulse\EBWebView`. The new
  version removes that folder.

## Steps

Each step ends with a review before anything is committed. Until step 6, users notice nothing.

1. **Separate the work from Tauri.** Move devices, Equalizer APO and the commands in
   `src-tauri/src/lib.rs` to a new `crates/impulse-windows`, which the current app then uses. Add
   tests for the exact Equalizer APO config it writes. *Done when* the current app works as
   before and writes the same files. This can go to `main` by itself.
2. **The tray process.** Tray menu with EQ on/off, settings, repair at start, start with Windows,
   one running copy. New: it notices when a device or its sample rate changes, also without a
   window. *Done when* the EQ can be used from the tray alone.
3. **The window.** Everything 1.1.0 shows, checked off against the list below. *Done when* the
   list is complete, in light and dark mode.
4. **Updates and the installer.** The update check, the installer and the cleanup steps.
5. **Rehearse the update, on GitHub's Windows machines.** Install the real 1.1.0, then run the
   new installer the way 1.1.0 does. Also build a 1.1.0 with a test key and test address, and let
   it update itself. Check settings, start with Windows, the files left behind, uninstalling, and
   updating from the native version to a newer one. This then runs for every release.
6. **The release.** Release 1.2.0, and let the laptop's Impulse update itself.
7. **Remove the old interface.** Svelte, the Tauri app and most of the JavaScript tools. Wait
   until 1.2.0 has proved itself.

### The window's list

- [x] EQ on/off, output device, sample rate, Equalizer APO status, link to its Device Selector
- [x] Headphone search, other measurement sources, apply and remove a profile
- [x] Your own WAV file
- [x] Response graph with raw, target, corrected and smoothed
- [x] Bass gain and corner, prevent distortion from bass boost, headroom
- [x] Profiles on other and disconnected devices
- [x] Warning when a profile's impulse response is missing or can't be read
- [x] Equalizer APO missing or not set up, other EQ active, turned off, turn back on
- [x] Start with Windows, database date and refresh, version, AutoEq link
- [x] Update available, errors
- [ ] Keyboard and screen reader names (done), high contrast and text size (built, not seen yet)
- [ ] Solid background when Mica isn't available (built, not seen yet)

## Release workflow

- **A beta must not reach everyone.** Today every `v*` tag becomes a normal release, so
  `v1.2.0-beta.1` would be offered to all users. Tags with a `-` must become pre-releases, which
  1.1.0 doesn't look at. This has to be in place before the first beta.
- The workflow writes `latest.json` itself, as the Tauri action only builds Tauri apps.
- A release stays a draft until all its files are there.

## Risks

| Risk | What we do |
| --- | --- |
| The library is a preview | Pin the exact version, and upgrade only on purpose |
| [A refused value ends the process](https://github.com/microsoft/windows-rs/issues/5551) | Check values first. Only the window would close, not the sound |
| [Dialogs crash with this title bar](https://github.com/microsoft/windows-rs/issues/5440) | No dialogs. Confirm inside the page, as today |
| [Closed windows leak memory](https://github.com/microsoft/microsoft-ui-xaml/issues/12210) | Solved by the separate window process |
| Windows 10 | WinUI says it supports 1809 and later, but we've only tried Windows 11. Test it before release, or say it's untested |
| The update goes wrong for someone | Installing 1.1.0 by hand still works, with the same settings. The old app can be released again as 1.2.1 until step 7 |

## Decided unless you say otherwise

- The version is **1.2.0**. The Linux app shares the number, so it becomes 1.2.0 too. 2.0.0 is for
  surround on Windows.
- The Windows App Runtime comes with the app, rather than being a separate download.
- The first native release has no new features, apart from noticing device changes and checking
  for updates daily.
