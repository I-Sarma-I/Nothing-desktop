# Nothing Desktop

Native Windows x64 desktop companion for Nothing Headphone (1), implemented in Rust with eframe. Keep the release executable self-contained and avoid adding runtime network access.

## Build and run

- Rust toolchain is pinned in `rust-toolchain.toml`.
- Build with `powershell -NoProfile -File build.ps1`.
- `build.ps1` routes Cargo registry traffic through `socks5h://127.0.0.1:10808` on this machine. GitHub Actions uses its normal network because that local proxy is unavailable there.
- The executable is `artifacts/Nothing.Desktop/Nothing.Desktop.exe`; `run.cmd` launches it.
- Keep `Cargo.toml` and `Cargo.lock` together. Release tooling remains in `package.json`, `package-lock.json`, and `tests/release-tools.test.mjs`.

## Bluetooth protocol

- Headphone (1) uses Bluetooth Classic RFCOMM NT LINK UUID `AEAC4A03-DFF5-498F-843A-34487CF133EB`. Resolve the RFCOMM channel through SDP; do not hard-code channel 15 or use the generic serial COM service.
- Frame: `55 60 01` + command LE16 + payload length LE16 + operation byte + payload + Modbus CRC16 LE16. Replies clear command bit 15; match both operation and command. Alternate event control bytes exist.
- Native `SOCKADDR_BTH` uses `Pack=1` (30 bytes). `BLUETOOTH_DEVICE_INFO` is 560 bytes with native alignment; do not pack it.
- Windows battery property is `{104EA319-6EE2-4701-BD47-8DDBF425BBE5}`, pid 2, matching selected device MAC. Prefer a valid Windows value, retain protocol value as fallback, and expose both values in diagnostics.
- Poll battery every 10 seconds, full settings every 30 seconds, and consume E001 notifications.

## Device behavior and safety

- Preserve saved devices and selected address atomically under `%LOCALAPPDATA%/NothingDesktop/devices.json`. First-run pairing import occurs once; app removal must not unpair Windows devices and removed entries must not reappear during scanning.
- Keep all listening settings and EQ on Overview. Device contains firmware, control-link, and diagnostics details.
- ANC level appears only for actual modes 1 through 4. Same-mode ANC writes require acknowledgement and read-back verification.
- Preserve custom EQ frequencies, filter types, Q values, and preamp. Lock EQ writes when spatial state is true or unknown.
- The EQ graph is a modeled 48 kHz cascaded RBJ biquad response with log frequency, using actual filter type, Q, frequency, gain, and preamp. It is not an audio spectrum or measured acoustic response. Keep an unsaved red custom draft distinct from a dashed active Balanced curve.
- Spatial state and codec preference are read-only; codec preference is not the codec negotiated by Windows. Do not implement loud find-device, firmware updates, or codec writes without explicit scope.
- Custom EQ and optional-setting writes remain experimental until validated on real hardware.

## UI and assets

- Match `docs/screenshots/connected-dark.png` and `connected-light.png` for the established layout and visual design.
- Persist the theme choice to `%LOCALAPPDATA%/NothingDesktop/theme.txt`. Keep the embedded Space Grotesk fonts and local headphone image; never fetch assets at runtime.
- Keep the custom title bar hit testing, window actions, device selection/removal rules, dirty EQ protection, modal polling pause, and empty-library state working.
- Smoke UI uses per-process `.agent_tmp` storage only. It must not alter a user's library or headphone listening settings.

## Hardware checks

- `--hardware` is read-only.
- `--verify-anc-write` deliberately reapplies the current ANC mode and verifies read-back; use it only when that device write is intended.
- `--smoke-test` uses an isolated fake device, disables listening-setting writes, and keeps EQ draft/reset local.
- `--hardware-ui` can be combined with `--smoke-test` for read-only telemetry with isolated test storage.

The protocol reference is the MIT-licensed [Nothing X for macOS Protocol.md](https://github.com/Senooy/nothing-x-mac/blob/main/Protocol.md). This is an independent implementation; do not copy upstream source files.
