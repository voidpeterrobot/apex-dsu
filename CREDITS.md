# Credits

## Controller protocol

[ApexSenseBridge](https://github.com/ReynArts/ApexSenseBridge) by ReynArts and contributors was the main reference for identifying Apex controllers, enabling motion and decoding HID reports.

- The Apex 4 decoder uses their [measurements of the three gyro channels](https://github.com/ReynArts/ApexSenseBridge/blob/5bcfd7bc739703890d8167542609d0b899e715c5/src/flydigi/Apex4Input.cpp#L45-L78). [MuhannadYT](https://github.com/ReynArts/ApexSenseBridge/pull/56) helped establish the receiver's identity query timing.
- The [Apex 5 receiver notes](https://github.com/ReynArts/ApexSenseBridge/blob/5bcfd7bc739703890d8167542609d0b899e715c5/CHANGELOG.md#L1460-L1469) explain the unusual transport status on firmware REV_0800.
- The Apex 6 Pro gyro scale comes from their [full-turn measurements](https://github.com/ReynArts/ApexSenseBridge/blob/5bcfd7bc739703890d8167542609d0b899e715c5/CHANGELOG.md#L935-L940).
- [leef627](https://github.com/ReynArts/ApexSenseBridge/pull/112) tracked the change in gyro axis order on newer firmware.
- [Cormor](https://github.com/ReynArts/ApexSenseBridge/pull/113) added support for Apex 6 Pro editions that report device type `0x99`.
- Mikalai Kaliaha’s [OpenFlydigi](https://github.com/mkaliaha/openflydigi) documented the device identification protocol used by ApexSenseBridge.

Reference build for [protocol tests](VALIDATION.md) — [ApexSenseBridge `5bcfd7b`](https://github.com/ReynArts/ApexSenseBridge/tree/5bcfd7bc739703890d8167542609d0b899e715c5) ([GPL-3.0-or-later](https://github.com/ReynArts/ApexSenseBridge/blob/5bcfd7bc739703890d8167542609d0b899e715c5/LICENSE)).

## Cemuhook UDP and motion

- [v1993's Cemuhook protocol reference](https://v1993.github.io/cemuhook-protocol/) describes the DSU v1001 wire format, requests and motion data.
- We checked packet sizes, timestamps and axis conventions against the DSU clients in [Cemu](https://github.com/cemu-project/Cemu/tree/main/src/input/api/DSU) and [Dolphin](https://github.com/dolphin-emu/dolphin/tree/master/Source/Core/InputCommon/ControllerInterface/DualShockUDPClient).
- [SDL's Flydigi HID driver](https://github.com/libsdl-org/SDL/blob/main/src/joystick/hidapi/SDL_hidapi_flydigi.c) provided the Apex 5 gyro range and a second reference for sensor and stick axes.

## Rust dependencies

The Windows ZIP includes licenses for [crc32fast](https://crates.io/crates/crc32fast), [cfg-if](https://crates.io/crates/cfg-if), [windows-sys](https://crates.io/crates/windows-sys) and [windows-link](https://crates.io/crates/windows-link) in `licenses/`.
