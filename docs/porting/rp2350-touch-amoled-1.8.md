<!-- SPDX-License-Identifier: AGPL-3.0-only -->

# Waveshare RP2350-Touch-AMOLED-1.8 port

**Status: software backend and build flavor are integrated on the feature branch; CI and physical bring-up are still pending. This is not yet a hardware-verified release.**

This document records the hardware contract and current port status for the dedicated
`amoled-display` feature and `firmware-amoled` image. Do not use the existing
`display` image for this board: that image targets the ST7789 hardware on the
RP2350-Touch-LCD-2.8.

## Board identity

- MCU: RP2350A
- External QSPI flash: W25Q128JVSIQ, 16 MiB
- Display: 1.8-inch AMOLED, 368 x 448, SH8601
- Display host interface: 4-lane QSPI
- Touch controller: CST820, I2C1, 7-bit address 0x15 (confirmed by the stock firmware's 0xB7 product-ID check)

Sources:
- [Waveshare product page](https://www.waveshare.com/RP2350-Touch-AMOLED-1.8.htm)
- [Waveshare wiki](https://www.waveshare.com/wiki/RP2350-Touch-AMOLED-1.8)
- [Waveshare's official CST820 driver](https://github.com/waveshareteam/RP2350-Touch-AMOLED-1.8/blob/0e90ffa26023251d7cc6404391b11ff3174e2bc8/examples/C/01-LCD/lib/Touch/CST820.c)
  and [header](https://github.com/waveshareteam/RP2350-Touch-AMOLED-1.8/blob/0e90ffa26023251d7cc6404391b11ff3174e2bc8/examples/C/01-LCD/lib/Touch/CST820.h).
  Preserve Waveshare's MIT notice if any driver code is adapted.

## First-unit observations (2026-12-04)

The first physical unit was examined without writing firmware or opening the
case. BOOTSEL's `INFO_UF2.TXT` reports `Model: Raspberry Pi RP2350` and
`Board-ID: RP2350`. Windows enumerates a generic Pico USB CDC device
(`VID_2E8A&PID_0009`); neither identifier names the carrier board or its PCB
revision.

The currently installed stock firmware prints:

```text
CST820Register_WhoAmI = 183
CST820 initialized successfully
```

This is a direct match for Waveshare's own source: its CST820 driver reads
product-ID register `0xA7`, requires `0xB7`, and prints those exact messages
after the check succeeds. Decimal 183 is `0xB7`. The physical unit's touch
controller is therefore identified as CST820; the earlier FT3168 assumption
came from the product page and is not the correct driver choice for this unit.
The public product page and the official example source disagree, so the
on-device ID plus matching vendor driver is the source of truth here.

The stock driver defines I2C address `0x15`, I2C1 on GPIO6/7, touch reset on
GPIO5, and touch interrupt on GPIO4. The observed touch corner samples are
approximately X=2..359 and Y=1..439. Treat 360x440 as the nominal coordinate
space for the first software mapping; fine calibration against visible panel
edges remains a hardware test.

The BOOTSEL identity confirms the RP2350 family, not the carrier PCB revision.
The exact PCB revision / silkscreen variant is still not readable from the
available USB descriptors and remains unconfirmed. No UF2 has been written to
this board.

## Pin assignment

The values below are from the Waveshare RP2350 Pico SDK sample's
`DEV_Config.h` and `qspi_pio.h`. Do not reuse the similarly named ESP32-S3
AMOLED board pin map: this is the RP2350 board and it wires the display
directly to RP2350 GPIOs.

| Signal | RP2350 GPIO | Notes |
|---|---:|---|
| LCD_CS | 9 | Active-low panel chip select |
| QSPI_SCLK | 10 | Panel serial clock |
| QSPI_SIO0 | 11 | QSPI data lane 0 |
| QSPI_SIO1 | 12 | QSPI data lane 1 |
| QSPI_SIO2 | 13 | QSPI data lane 2 |
| QSPI_SIO3 | 14 | QSPI data lane 3 |
| LCD_RESET | 15 | Active-low panel reset |
| DSI_PWR_EN | 17 | Drive high to enable panel power |
| TP_INT | 4 | CST820 interrupt; polling is sufficient for first bring-up |
| TP_RESET | 5 | CST820 reset, active-low pulse |
| I2C1_SDA | 6 | I2C1 SDA shared by CST820 and other onboard devices |
| I2C1_SCL | 7 | I2C1 SCL shared by CST820 and other onboard devices |

The sample also labels GPIO8 as `DOF_INT1` and GPIO18 as `SYS_OUT`; they are
not display/touch signals and are not claimed by this port. GPIO16 is not listed
as an AMOLED signal in the RP2350 sample header.

The panel has no separate PWM backlight pin. Brightness is set with the SH8601
command `0x51` (the vendor demo calls `AMOLED_1IN8_SetBrightness`), so the
existing LCD backlight-PWM path must not be reused. GPIO17 is panel power enable,
not a brightness output.

## QSPI transport contract

The Waveshare Pico SDK sample uses PIO0 state machine 0 with a four-output
program (`out pins, 4` plus a clock side-set). It sends command/address bytes
over DIO0 by software-expanding each serial byte into four PIO words; pixel data
is sent as raw bytes, two nibbles per PIO word, across DIO0..DIO3. The sample
contains a separate one-output PIO program, but its initialization is commented
out and the demo does not use that state machine.

The sample's QSPI GPIO setup owns GPIO9..17 as shown above, and selects the
panel with GPIO9. The existing RS-Key ST7789 transport is a different protocol:
it has a D/C pin and emits one data bit at a time. It cannot be retargeted by
changing only pin numbers. The `amoled-display` backend now implements SH8601 command/register writes,
window setup and quad-pixel streaming in `firmware/src/amoled_panel.rs` and
`firmware/src/amoled_qspi.rs`. It keeps QSPI chip-select asserted across each
pixel transaction and uses the existing 240x320 scene compositor rather than
a full-frame framebuffer.

The display is 368 x 448 RGB pixels. At RGB565, a full frame is 329,728 bytes.
The shared RS-Key UI keeps its 240 x 320 logical coordinate space. The current
backend renders that canvas into a 336 x 448 region centred on the panel, leaving
16-pixel black margins at left and right. CST820 coordinates are mapped onto the
full panel first, then inverted through that 7:5 renderer transform. Contacts in
the black side margins are rejected instead of being mapped onto edge controls.
The current transform has host tests; physical edge calibration is still required.

## CST820 touch report

Waveshare's official driver for this board defines the 7-bit address as
`0x15` and the product-ID register as `0xA7`, where the expected value is
`0xB7`. The controller reset is GPIO5 (high 20 ms, low 20 ms, high 50 ms).
The I2C bus is I2C1 on GPIO6 (SDA) and GPIO7 (SCL); GPIO4 is the touch
interrupt.

For point mode, the vendor driver reads six bytes starting at register
`0x01`:

| Byte | Meaning |
|---|---|
| `[0]` | Gesture |
| `[1]` | Point count in the low nibble |
| `[2]` | X high nibble in the low nibble |
| `[3]` | X low byte |
| `[4]` | Y high nibble in the low nibble |
| `[5]` | Y low byte |

Coordinates are reconstructed as
`x = ((buf[2] & 0x0f) << 8) | buf[3]` and
`y = ((buf[4] & 0x0f) << 8) | buf[5]`. The controller is initialized by
writing `0x01` to register `0x15`, waiting 100 ms, writing `0xff` to
`0xfe` to disable auto-sleep, setting register `0x00` to `0x00`, and
writing `0x60` to `0xfa` for point mode.

The physical unit reports approximately X=2..359 and Y=1..439 at its screen
corners. The parser accepts the nominal 360x440 sensor space. The mapping then
scales sensor endpoints to the 368x448 physical panel, rejects the 16-pixel
side margins outside the rendered content, and applies the exact inverse of the
7:5 nearest-neighbour renderer transform. These geometric transforms are host-
tested; exact sensor/glass alignment remains provisional until edge taps are
verified on the physical panel.

## Vendor initialization sequence

The Waveshare Pico SDK sample uses this SH8601 power/reset sequence:

1. Drive panel power enable GPIO17 high.
2. Set reset GPIO15 high for 50 ms, low for 50 ms, then high for 300 ms.
3. Send sleep-out command `0x11`, then wait 120 ms.
4. Program line/TE settings: `0x44 = [0x01, 0xC5]`, `0x35 = [0x00]`.
5. Select RGB565: `0x3A = [0x55]`.
6. Program display control: `0xC4 = [0x80]`, `0x53 = [0x20]`.
7. Keep brightness at `0x51 = [0x00]` during init; after the trusted UI restores
   the saved brightness setting, it writes the corresponding value to `0x51`.
8. Send display-on `0x29`, then wait 10 ms.

For a window update, the sample sends `0x2A` with X start/end,
`0x2B` with Y start/end (end coordinates are exclusive in the API), then
`0x2C` before the pixel stream. Each register command is framed with the
SH8601 QSPI write opcode `0x02` and a three-byte register address; the pixel
stream uses the QSPI pixel-write opcode `0x32` with register address `0x2C`.
The sample software-expands command bytes for DIO0 and sends pixel bytes raw
through the four-lane PIO/DMA path.

The CST820 touch reset and point-mode sequence is documented in the section
above and matches the official Waveshare driver and the first unit's serial
output.

These values are a porting reference from the vendor demo, not a substitute for
a logic-analyzer check and physical smoke test on the target board.

## Port architecture

1. Keep the trusted-display state machine and policy in `rsk-display`; it is
   hardware independent and already owns the security-sensitive approve/deny
   and PIN flows.
2. Add a distinct RP2350 AMOLED hardware backend. The existing
   `display_panel.rs` is an ST7789 single-lane transport and is not a QSPI
   implementation.
3. The SH8601 command/register writes and QSPI pixel streaming are implemented
   using RP2350 PIO + DMA. The pure `rsk-ui::qspi` module has host-tested command
   byte expansion and pixel-nibble ordering helpers matching the Waveshare PIO
   sample. Keep command/window setup and pixel payload phases separate.
4. CST820 I2C reads (six bytes from register `0x01`), product-ID verification
   (`0xB7`), reset and point-mode setup are implemented. The pure parser and
   coordinate transform are host-tested; final physical edge calibration remains.
5. The shared 240 x 320 logical UI is preserved. Rendering and touch both use
   the same 7:5 transform into the centred 336 x 448 content region.
6. GPIO17 power enable, GPIO15 reset timing, SH8601 sleep-out/display-on,
   RGB565 format and DCS brightness are implemented. The sequence still needs
   physical power/reset-cycle verification.
7. A dedicated `firmware-amoled` Nix package and CI flavor are added. The backend
   uses GPIO9..17 and keeps the existing ST7789 `display` profile separate.

## Validation gates

- Host tests for CST820 report parsing, content-area coordinate mapping,
  clipping, and QSPI byte/nibble packing.
- CI compile and warning-free clippy for both the existing LCD flavor and the
  new AMOLED flavor; this gate has been added and is pending completion for the
  current branch.
- Hardware smoke test: panel power/reset/init, color bars, full-frame DMA
  transfer, partial-window transfer, CST820 touch edge readout, and repeated
  power/reset cycles.
- End-to-end trusted-display test: on-device PIN entry and approve/deny with a
  known relying-party string. A successful compile alone is not hardware
  validation.

`nix build .#firmware-amoled` is the intended reproducible build command; the
resulting output contains `firmware-amoled.uf2`. Do not flash it until the CI
build is green and the hardware smoke test has confirmed panel orientation,
colors, touch edges, PIN entry and approve/deny behavior. No experimental UF2
has been written to the physical board.
