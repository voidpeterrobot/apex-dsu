# Validation record

## What has passed

Tests used stable Rust 1.96.1, x86-64 Linux and a Windows GNU x64 cross-build under Wine. The MSVC target passed compilation checks and Clippy. The Windows CI job is configured to build, test and package on a native Windows runner. A native Windows run has not been observed here.

| Check | Evidence |
| --- | --- |
| Wire format | Rust tests reproduce six independently calculated packets, including Cemu's padded version response. Python validates length, CRC, IDs, metadata, counters and motion in a separate process. |
| HID protocol | The [ApexSenseBridge reference revision](CREDITS.md#controller-protocol) passed its protocol, IMU and motion guard tests. A temporary C++ comparison program generated 18,000 operator frames across types 96/98/99 hex and firmware 0000/9050/9068/9075/9076/9086 hex. The Rust axis permutations before DSU conversion, primary, secondary, system and trigger fields matched. All four output commands matched byte for byte. |
| Routing | A scripted transport exercises lost replies, ignored writes, failed completion, invalid identity, unavailable IMU, takeover, pre-existing streams, passive startup and bounded cleanup. No controller is attached to these tests. |
| Windows I/O | Under Wine, a local message pipe exercised overlapped read cancellation, handle reuse, 64-byte output padding, input with and without report ID, rejection of a truncated frame and peer disconnect. This test bypasses HID enumeration and the physical driver. |
| UDP interoperability | Independent Python clients checked subscription renewal, expiry, invalid traffic, registration while disconnected, automatic resumption on reattach, replay with full-pad output, bias estimation and background lifecycle. |
| Cemu 2.6 | Linux client on a private display sent version, discovery and registration requests, listed Controller 1 and retained Use motion when settings were reopened. |
| Dolphin 2503 | Linux client registered slot 0. DSUClient/0/Apex showed 1.00 g and changing acceleration and rotation indicators in Motion Input. |
| Windows UI | Under Wine, the panel started simulation, closed and reopened with the same service ID, displayed 170 Hz and stopped the process. Discovery without hardware and a passive two-second wait also completed. |
| Sustained streaming | In one 60-second Wine run the two receivers got 10,195 and 10,194 simulated packets with no counter gaps. One renewed per packet, the other once per second. The daemon measured p50 below 130 µs, p95 below 210 µs and p99 below 270 µs from sample time through UDP sends using 10 µs bins. |

These measurements exclude HID transport and emulator processing. CPU, resident memory, USB behavior, receiver behavior and end-to-end latency on physical Windows systems remain unmeasured. No game was required or tested.

## First hardware session

Use a standard Windows user account and one connection at a time. Record Windows version, cable or receiver, device type, firmware, app version and other software accessing the controller. Repeat on each connection before marking it supported.

1. **Baseline.** Check that sticks, face buttons and both triggers work normally in the OS. Stop other DSU servers. Run `apex-dsud.exe --list`. Confirm type `0x96`, `0x98` or `0x99`. If the receiver is visible but unverified, wake the pad.
2. **Observe.** Run `apex-dsud.exe --passive --seconds 10 --verbose`. Record whether motion existed before the service. No existing stream is a valid result.
3. **Activate.** Run `apex-dsud.exe --live --verbose --capture wired.txt`. Use a fresh filename each time. Confirm it reports an existing stream or a temporary enable. In another terminal run `apex-dsuctl.exe watch`. Check the rate and verify ordinary gamepad input still works.
4. **Gravity.** Place the controller face up, then face down. The Y reading should be near −1 g then +1 g. Hold it on each side and at each end. Each axis should dominate in two opposing poses. The three-axis magnitude should stay near 1 g at rest. Report deviations before tuning. The acceleration default is 4,757 raw counts/g.
5. **Direction and gain.** Raise the USB edge for positive pitch, turn right flat on the table for positive yaw and lower the right grip for positive roll. Repeat in reverse. Confirm the same axes move in the emulator. Use `--gyro-map` and `--accel-map` only when evidence shows an incorrect direction or order. Each is a signed permutation of raw x,y,z.
6. **Bias.** With the controller still, run `apex-dsuctl.exe bias --seconds 10` on a stream without an existing bias override. Restart the foreground daemon with its suggested `--gyro-bias` and compare drift. A slow steady turn may look like bias, so keep the pad still.
7. **Full pad.** Start with `--full-pad`. Test centered sticks, all four endpoints of both sticks, D-pad diagonals, A/B/X/Y, guide, back, menu, bumpers, stick clicks and both triggers simultaneously. Check that mapped inputs are not doubled.
8. **Recovery.** Turn the pad off, unplug it, reconnect, and put the computer to sleep and resume. Check that samples stop on loss, discovery reports disconnected, and valid data is required to reconnect. Confirm no routing change if another program owns transport. Stop by Ctrl+C or the panel and check that the initial passive behavior and ordinary gamepad input return. A USB disconnect can prevent a cleanup write.
9. **Performance.** Compare task manager CPU and working set with the panel closed for a missing controller, an active controller without subscribers and a stream with two subscribers. Record the daemon's verbose exit statistics and any send failures.

### Interpreting a measured rotation

Start and end at rest. For one known turn, subtract stationary bias and sum angular speed times the difference between adjacent sample timestamps in seconds. Use `new_counts_per_dps = old_counts_per_dps × measured_angle / physical_angle` with same-sign angles. Repeat several times on each axis. The default 16.4 comes from a single controller's full-turn measurements in the reference changelog. Calibration overrides apply only to that invocation.

## Reproducing tests without hardware

From the project root, build with the commands in [README.md](README.md). Then run the following against the binaries in the chosen release folder.

```sh
python tools/check_dsu.py --bin target/release
python tools/check_dsu.py --bin target/release --soak 60
```

Use Python 3 without optimization so assertions are active. Linux can test Windows binaries with `--wine` and the path to a Windows build. The standard tests use temporary loopback ports. They neither access hardware nor run the emulator applications.

Capture files are text. Each line starts with elapsed microseconds and contains one event. A segment begins with `info` plus hexadecimal device type and main firmware, continues with one 32-byte frame or 33-byte HID report in contiguous hex per sample and can end with `disconnect`. Timestamps never decrease. The replay decoder rejects bad checksums and unsupported models, and ignores all-zero IMU values. The Python probe generates a synthetic file independently. Use `--replay FILE --loop` to retain a short recording for emulator setup.
