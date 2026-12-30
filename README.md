# Nothing Desktop

An unofficial Windows desktop companion for the Nothing Headphone (1). The app is written in Rust and ships as a native Windows x64 executable. It uses no .NET runtime and makes no network requests while running.

## Screenshots

Headphone (1) connected in dark and light mode. Device identifiers are redacted.

### Dark mode

![Headphone (1) connected in dark mode, showing battery, noise cancellation, settings and equaliser](docs/screenshots/connected-dark.png)

### Light mode

![Headphone (1) connected in light mode, showing battery, noise cancellation, settings and equaliser](docs/screenshots/connected-light.png)

## Device support

| Device | Current status |
| --- | --- |
| Nothing Headphone (1) | Implemented; telemetry and a same-mode ANC write were verified on real hardware with firmware 1.0.1.81. |
| Other Nothing headphones and earbuds | Not enabled; each model needs its own protocol and hardware validation. |
| CMF devices and other device categories | No compatibility has been validated. |

The app filters discovery to Headphone (1). Removing that filter does not add support for other devices: transport, commands, battery layout, equalizer format, and supported features may differ.

## Features

- Discover and connect to a Windows-paired Headphone (1) through its Bluetooth Classic RFCOMM NT LINK service, resolved through SDP.
- Display battery and charging state, preferring valid Windows battery telemetry over a potentially stale headphone reading. Keep both readings in diagnostics.
- Read firmware, ANC mode, EQ preset and stored custom EQ, spatial audio state, low-latency mode, multipoint state, and codec preference.
- Change ANC and Balanced EQ, and edit an eight-band custom EQ draft. Custom EQ writes retain the device’s frequencies, filter types, Q values, and preamp.
- Model the EQ response with the W3C RBJ biquad formulas, switch and persist dark or light theme, and export diagnostics locally.
- Save the selected device list atomically under `%LOCALAPPDATA%\NothingDesktop\devices.json`. First run imports paired Headphone (1) devices once. Removing an entry from the app does not unpair it from Windows.
- Embed the Space Grotesk fonts and product image. No runtime font, image, or telemetry downloads occur.

### Safety and limitations

- Custom EQ and optional setting writes are experimental and have not been hardware-validated. Low-latency and multipoint controls stay locked until **Experimental controls** is enabled.
- EQ changes are blocked if spatial audio is enabled or its state is unknown.
- The EQ graph is a modeled 48 kHz filter response, not an audio spectrum or measured acoustic response.
- Codec preference is read-only and does not report the codec negotiated by Windows.
- Firmware updates, loud find-device playback, and codec writes are not implemented.

## Build and run

### Requirements

- Windows x64, Rust 1.100.0 or newer, and a paired Headphone (1) for device controls.
- Bluetooth support for discovery and RFCOMM connections.

From PowerShell in the repository root:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File .\build.ps1
.\run.cmd
```

The build creates `artifacts/Nothing.Desktop/Nothing.Desktop.exe`. `run.cmd` launches it with `--connect`; launch the executable directly to open without connecting automatically.

On this machine, `build.ps1` sends Cargo registry traffic through `socks5h://127.0.0.1:10808`. The script uses a direct registry connection on GitHub Actions runners, where that local proxy does not exist. You can also set `CARGO_HTTP_PROXY=socks5h://127.0.0.1:10808` before invoking Cargo manually.

The app uses the MIT-licensed protocol reference at [Nothing X for macOS](https://github.com/Senooy/nothing-x-mac/blob/main/Protocol.md) as a specification. This is an independent implementation; no upstream source files were copied.

## Hardware checks

With a paired Headphone (1), this runs read-only telemetry checks:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File .\build.ps1 -HardwareTest
```

The executable’s `--hardware` option also runs the read-only check. `--verify-anc-write` is **not read-only**: it re-applies the currently selected ANC mode and verifies the acknowledgement and read-back. Run it only when you intend to write to the headphone:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File .\build.ps1 -VerifyAncWrite
```

## UI smoke mode

`--smoke-test` opens the real window with isolated per-process device-list storage under `.agent_tmp`. It shows a local sample device and disables headphone writes. EQ sliders and reset remain local to the preview.

```powershell
Start-Process .\artifacts\Nothing.Desktop\Nothing.Desktop.exe -ArgumentList '--smoke-test'
```

To connect read-only to a paired device while keeping the isolated test library, add `--hardware-ui`. That mode allows local EQ draft/reset and prevents listening-setting writes:

```powershell
Start-Process .\artifacts\Nothing.Desktop\Nothing.Desktop.exe -ArgumentList '--smoke-test --hardware-ui'
```

## Automatic releases

Pushes to `main` run semantic-release. Conventional commits such as `fix: ...` create patch releases, `feat: ...` create minor releases, and a `BREAKING CHANGE:` footer creates a major release. The generated release notes summarize those commits. Each GitHub release includes the standalone Windows x64 executable and a zip containing the executable, README, MIT license, and bundled-font license.

To make a local versioned zip:

```powershell
pwsh -NoProfile -File .\scripts\prepare-release.ps1 -Version 0.3.0
```

The archive is created as `artifacts/Nothing.Desktop-0.3.0-win-x64.zip` and includes the executable, README, MIT license, and bundled-font license.

## Repository layout

```text
src/                    Rust app, protocol, Windows Bluetooth and worker code
assets/                 Embedded headphone render and Space Grotesk fonts
tests/                  Release tooling regression checks
docs/screenshots/       Curated dark and light showcase images
Cargo.toml              Rust dependencies and release profile
Cargo.lock              Locked registry dependencies
build.ps1               Release build and optional hardware checks
run.cmd                 Build-if-needed launcher
```

The bundled Headphone (1) render comes from Nothing’s official product artwork. Nothing and CMF names, trademarks, and artwork belong to their owners. This is an unofficial app and is not affiliated with or endorsed by Nothing or CMF.
