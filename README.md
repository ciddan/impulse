# Impulse

AutoEq for your Windows system audio — a Wavelet-style frontend. Pick your headphones, hit
Apply. No config editing.

<img src="docs/screenshot.png" alt="Impulse" width="520">

## How it works

Impulse requires [Equalizer APO](https://sourceforge.net/projects/equalizerapo/) and drives it
by writing config files; all audio processing is Equalizer APO's. Installing and enabling it on
a playback device is a prerequisite (the Impulse installer offers to fetch it).

Impulse manages its own file at `<EqualizerAPO>\config\Impulse\Impulse.txt`, pulled in via a
single `Include:` line appended to `config.txt`. An existing Equalizer APO / Peace setup is
left untouched. If it changes the sound on top of your profile, Impulse tells you and offers to
turn it off; that comments its lines out in `config.txt`, after saving a copy of the file, and
can be undone from Impulse.

Per device, Impulse writes a `Device:`-scoped section applying AutoEq's minimum-phase impulse
response with `Convolution:`, plus an optional post-convolver bass shelf and a pre-gain
assembled from the headroom setting and automatic shelf compensation.

Impulse is convolution-only. Equalizer APO requires the impulse response to match the
device's mix rate exactly, and AutoEq publishes 44.1 and 48 kHz IRs — for any other rate, such
as 96 or 192 kHz, Impulse converts one of those.

Headphone data comes from the AutoEq results database (~6,000 models across oratory1990,
crinacle, Rtings and more), indexed via `results/INDEX.md` in one request and cached locally
for a week.

## Features

- Search across the full AutoEq database (~6,000 profiles), best measurement source
  ranked first, alternative sources one click away
- Per-device profiles — assignments follow the endpoint GUID and survive unplug/replug
- Response chart with raw / target / corrected curves — the correction is **measured from the
  actual convolver IR on disk**, not the published curve; smoothed and per-series toggles
- Bass shelf (post-convolver) with automatic pre-gain compensation so boosts can never clip
- Custom convolver WAVs — bring your own impulse response, at any sample rate; it gets the
  same measured-response chart, bass shelf, and gain handling
- Native Windows controls (WinUI 3): Mica backdrop (solid without Windows 11 or transparency
  effects), system accent color, light, dark and contrast themes, keyboard and screen reader
- Small when it isn't used: the window is a process of its own, which ends when it closes
- Master EQ on/off from the window or the system tray; close-to-tray; start-with-Windows
- Self-healing: a wiped Equalizer APO config is restored automatically on launch
- Updates from GitHub Releases, signed, and installed only when you say so

This describes the Windows app. The Linux app is separate, built on PipeWire instead of
Equalizer APO, and adds surround sound for films over headphones. It shares the AutoEq
database, profiles and settings code with this one. To install it, see
[Packages for Linux](packaging/linux/README.md).

## Development

Prerequisites: Rust (MSVC toolchain), Node.js, pnpm. On Windows 11, Smart App Control must be
off — it blocks the unsigned build scripts cargo compiles and runs, with no exclusion
mechanism.

```sh
pnpm install
git config core.hooksPath .githooks   # one-time: enable the pre-commit hook
cargo run -p impulse-winui --features bundled   # run the app; quit the installed one first
cargo test -p impulse-core -p impulse-windows -p impulse-winui
node packaging/windows/package.mjs              # make the installer
```

The pre-commit hook runs oxlint, `oxfmt --check`, and `cargo fmt --check`.

The app is Rust. `windows-reactor` puts WinUI 3 on the screen, and Tauri's installer builder
makes the installer. That's what Node.js and pnpm are for.

The Windows app up to 1.1.0 had a web page for a window, made with Tauri and Svelte. It is
still in `src-tauri` and `src`, and goes once the native one has proved itself.

| Area | Where |
| --- | --- |
| Audio endpoint enumeration (WASAPI) | `crates/impulse-windows/src/devices.rs` |
| Equalizer APO detection & its files | `crates/impulse-windows/src/eapo.rs` |
| The config Impulse writes for Equalizer APO | `crates/impulse-windows/src/managed_config.rs` |
| Equalizer APO's own `config.txt` | `crates/impulse-windows/src/config_txt.rs` |
| AutoEq index & profile downloads | `crates/impulse-core/src/autoeq.rs` |
| Persisted state (`%APPDATA%`) | `crates/impulse-core/src/state.rs` |
| IR analysis & response curves | `crates/impulse-core/src/curves.rs` |
| Settings, and everything the Windows app can do | `crates/impulse-windows/src/engine.rs` |
| Impulse responses for other sample rates | `crates/impulse-windows/src/irs.rs` |
| Hearing about device changes, start with Windows | `crates/impulse-windows/src/device_watch.rs`, `autostart.rs` |
| Finding and checking updates | `crates/impulse-windows/src/updates.rs` |
| Tray icon, and the work behind the window | `crates/impulse-winui/src/tray.rs`, `worker.rs` |
| Window | `crates/impulse-winui/src/ui` |
| Linux app | `crates/impulse-linux` |
| Windows installer, and a rehearsal of the update from 1.1.0 | `packaging/windows` |
| Release workflow (tag → signed installer + `latest.json`, Linux packages) | `.github/workflows/release.yml` |
| Tests and builds for every push | `.github/workflows/ci.yml` |
| Linux packages | `packaging/linux` |

### Releasing

1. Add the repo secret `TAURI_SIGNING_PRIVATE_KEY` (contents of the private key generated with
   `pnpm tauri signer generate`; the public key lives in `tauri.conf.json`).
2. Bump the version in `src-tauri/tauri.conf.json`, `src-tauri/Cargo.toml`,
   all `crates/*/Cargo.toml` and `package.json` (keep them aligned), commit, and push
   a `v*` tag.
3. The workflow builds and signs the installer of the Windows app, rehearses the update
   from 1.1.0 to it, builds the Linux packages, and then publishes a GitHub Release with
   `latest.json`. Running apps see the update within a day, and 1.1.0 at its next start.
   A tag with a `-`, like `v1.3.0-beta.1`, becomes a pre-release, which apps don't look at.
   The Linux packages (see `packaging/linux`) don't update themselves.

## Roadmap

- 2.0.0: surround sound over headphones on Windows too, as the Linux app has it
- Standalone convolution engine (virtual audio device + WASAPI) to drop the Equalizer APO
  dependency entirely
- Correction strength slider (requires generating minimum-phase FIRs locally)

## License

[MIT](LICENSE). The measured heads in `crates/impulse-core/heads` have
[their own](crates/impulse-core/heads/README.md) (CC BY 4.0).
