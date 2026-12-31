# Apex DSU

A lightweight Windows x64 motion server for the Flydigi **Apex 4, Apex 5 and Apex 6 Pro**. It reads the vendor HID interface and publishes one Cemuhook UDP v1001 controller on **127.0.0.1:26760**. No virtual controller, driver installation, tray process or ApexSenseBridge installation is required.

**Hardware preview.** Simulated motion works with Cemu and Dolphin. All three models passed synthetic replay tests. Live USB and 2.4 GHz receiver support still needs [testing on physical controllers](VALIDATION.md).

![Apex DSU panel streaming simulated motion](docs/panel.png)

## Quick start on Windows

1. Download `apex-dsu-<version>-windows-x64.zip` from Releases or a [manual Windows build](#windows-workflows). Extract the entire ZIP and keep the three executables together.
2. Open **apex-dsu.exe**. Choose **Simulation** and **Motion only**, then **Start service**. The panel should show a changing pitch, yaw or roll and acceleration near 1 g.
3. Add the controller in your emulator as described below.
4. Stop the simulation. Connect one controller by USB or its receiver, follow the model notes below, select **Apex controller** and start again. The server detects the model automatically.
5. Close the panel to save resources. The server keeps running. To stop, reopen the panel and click **Stop service**, or run `apex-dsuctl.exe stop`.

| Model | Setup |
| --- | --- |
| Apex 4 | Use DInput mode and enable gyro in the active Flydigi Space Station profile. Close Space Station before starting. The service only requests identity and reads the existing stream. |
| Apex 5 | Wake the controller and close other apps that manage input routing. If the identity check times out in XInput mode, try DInput. The service preserves the ordinary gamepad setting when enabling motion. |
| Apex 6 Pro | The service checks the IMU capability and selects the gyro axes for the detected edition and firmware. |

**Motion only** keeps DSU buttons and triggers released and sticks centered. Use your ordinary gamepad bindings alongside it when the emulator supports combining devices. **Full pad** also sends the standard face buttons, D-pad, shoulders, stick clicks, menu, guide, analog triggers and sticks from the vendor report. Its mapping is provisional and may differ from your onboard remaps. Avoid binding the same controls twice. Simulation in this mode also exercises the left stick, A and right trigger. Rear controls, touch, vibration and haptics are outside this preview.

### Emulator setup

- **Cemu 2.6** — Open *Input settings*, choose *Wii U GamePad*, click **+**, select **DSUController**, open the controller list and select **Controller 1**. Click **Add**. With that entry selected, open **Settings**, check **Use motion** and press **OK**. Add your usual input device for buttons if using motion only.
- **Dolphin 2503** — In *Controllers → Alternate Input Sources*, enable the DSU client and add a server named `Apex` on `127.0.0.1`, port `26760`. Configure an emulated Wii Remote. Select **DSUClient/0/Apex** and check **Motion Input** for activity. Bind buttons separately if needed.

DSU slot 0 appears as Controller 1 in Cemu. Start the source before opening the emulator's controller list. If another DSU server uses this port, stop it or choose another port on the command line and in the emulator. Only local clients can connect. The desktop panel always uses port 26760.

## Programs

| Program | Role |
| --- | --- |
| `apex-dsu.exe` | Optional desktop panel. Starts the sibling server and monitors it over DSU. |
| `apex-dsud.exe` | Headless per-user server. Runs alone in the foreground by default. |
| `apex-dsuctl.exe` | Optional console monitor, bias estimator and Windows background launcher. |

From PowerShell in the extracted folder, with the panel's server stopped:

```powershell
.\apex-dsud.exe --list
.\apex-dsuctl.exe start --simulate
.\apex-dsuctl.exe status
.\apex-dsuctl.exe watch --seconds 5
.\apex-dsuctl.exe stop
```

For a physical controller, use `apex-dsuctl.exe start` or run one of these foreground sessions. Stop with **Ctrl+C**. Use the index from `--list` if multiple devices are present.

```powershell
.\apex-dsud.exe --live --device 0 --verbose
.\apex-dsud.exe --live --passive --seconds 10
.\apex-dsud.exe --live --full-pad --capture session.txt --seconds 30
.\apex-dsud.exe --replay session.txt --loop --port 26761
```

- `--list` queries identity. `--passive` leaves routing unchanged and waits for an existing stream. With gyro disabled or all sensor values zero the DSU slot remains disconnected.
- Live mode verifies the model before enabling raw reports. On Apex 5 and 6 Pro it checks for other apps controlling input and leaves existing streams alone. Normal shutdown attempts to restore routing that this session enabled. Power loss, unplugging and forced termination can prevent restoration. If input is stuck, exit the service and power-cycle the controller.
- `--capture` creates a **new** text file. It includes raw controller reports, including buttons and sticks even in motion-only mode. It omits device paths and serials. Review it before sharing.
- `--verbose` logs valid incoming requests at a limited rate and reports sample-to-send timing on exit. Background launch logs go to `%LOCALAPPDATA%\ApexDSU\service-26760.log` (the port changes with `--port`). The next background launch on that port replaces the log.
- Use `apex-dsud.exe --help` for all flags, including axis and scale overrides. `apex-dsuctl.exe bias` estimates the offset on a stationary, uncorrected stream and prints an option to pass on the next foreground launch. It does not write calibration to the controller.

## Windows workflows

**Windows tests** runs on branch pushes, pull requests and manual test runs. Pushes and manual tests on `master` run formatting, Clippy, the full workspace suite and DSU loopback checks. Other branches, including `dev`, and all pull requests run formatting, a workspace check and the controller and DSU protocol tests. Test runs produce no downloadable packages.

**Windows build** runs only on request or when a GitHub release is published.

- **Manual build** — Open **Actions → Windows build → Run workflow**, select a branch and run it. Download the Windows x64 ZIP from **Artifacts** on the completed run.
- **Release** — Publishing a release or pre-release builds the tagged revision and attaches the Windows ZIP, source ZIP and both SHA-256 files to that release. Package names use the version in `Cargo.toml`. A draft or a tag by itself does not start a build.

## Build and test

Use stable Rust with Cargo. The primary build is Windows x64 MSVC with Visual Studio C++ build tools and the Windows SDK. No files under `vendor/` are used. From the repository root:

```powershell
cargo +stable build --locked --workspace --all-features --release
cargo +stable test --locked --workspace --all-features
python tools/check_dsu.py --bin target/release
python tools/package_windows.py
```

The last two commands use Python 3.10+ with its standard library. The Windows ZIP, matching source ZIP and SHA-256 files go to `dist/`. To build just the service, use `cargo +stable build --locked --release -p apex-dsud`. For the panel alone, include the `panel` feature.

**Linux is tier 2 for development.** Live HID and Windows process control are intentionally unavailable. Use replay or simulation and the command-line monitor.

```sh
cargo +stable test --locked --workspace --no-default-features
cargo +stable build --locked --workspace --no-default-features
python3 tools/check_dsu.py
target/debug/apex-dsud --simulate demo
# In another terminal
target/debug/apex-dsuctl watch --seconds 5
```

## Credits

Thanks to [ReynArts](https://github.com/ReynArts) and the [ApexSenseBridge](https://github.com/ReynArts/ApexSenseBridge) contributors for decoding Apex motion reports and documenting how the gyro axes vary by model and firmware.

[Full credits and protocol references](CREDITS.md)

## License

[MIT](LICENSE)
