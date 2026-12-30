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
- Native Windows 11 look: Mica backdrop (solid fallback pre-Win11 or with transparency
  effects disabled), Fluent controls, system accent color, light/dark theme
- Master EQ on/off from the window or the system tray; close-to-tray; start-with-Windows
- Self-healing: a wiped Equalizer APO config is restored automatically on launch
- Auto-updates from GitHub Releases (signed, via the Tauri updater)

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
pnpm tauri dev    # run the app with hot reload
pnpm tauri build  # produce the NSIS installer + updater artifacts
pnpm run check    # svelte-check / TypeScript
pnpm run lint     # oxlint
pnpm run format   # oxfmt (tabs, double quotes; .svelte files not covered)
```

The pre-commit hook runs oxlint, `oxfmt --check`, and `cargo fmt --check`.

Stack: Tauri v2 (Rust) + SvelteKit (Svelte 5, static adapter, SPA mode) + TypeScript.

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
| Window, tray, updater | `src-tauri/src/lib.rs` |
| The native Windows app that will replace it | `crates/impulse-winui` |
| Linux app | `crates/impulse-linux` |
| UI | `src/routes/+page.svelte`, `src/lib/Curve.svelte`, `src/lib/api.ts` |
| Installer hook (Equalizer APO bootstrap) | `src-tauri/windows/hooks.nsh` |
| The native app's installer, and a rehearsal of the update from 1.1.0 | `packaging/windows` |
| Release workflow (tag → signed installer + `latest.json`, Linux packages) | `.github/workflows/release.yml` |
| Tests and builds for every push | `.github/workflows/ci.yml` |
| Linux packages | `packaging/linux` |

### Releasing

1. Add the repo secret `TAURI_SIGNING_PRIVATE_KEY` (contents of the private key generated with
   `pnpm tauri signer generate`; the public key lives in `tauri.conf.json`).
2. Bump the version in `src-tauri/tauri.conf.json`, `src-tauri/Cargo.toml`,
   all `crates/*/Cargo.toml` and `package.json` (keep them aligned), commit, and push
   a `v*` tag.
3. The workflow builds and signs the installer of the native Windows app, rehearses the update
   from 1.1.0 to it, builds the Linux packages, and then publishes a GitHub Release with
   `latest.json`. Running apps see the update at the next start, and the native app within a
   day. A tag with a `-`, like `v2.0.0-beta.1`, becomes a pre-release, which apps don't look
   at. The Linux packages (see `packaging/linux`) don't update themselves.

## Roadmap

- Standalone convolution engine (virtual audio device + WASAPI) to drop the Equalizer APO
  dependency entirely
- Correction strength slider (requires generating minimum-phase FIRs locally)

## License

[MIT](LICENSE). The measured heads in `crates/impulse-core/heads` have
[their own](crates/impulse-core/heads/README.md) (CC BY 4.0).
