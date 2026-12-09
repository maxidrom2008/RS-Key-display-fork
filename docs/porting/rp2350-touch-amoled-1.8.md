<!-- SPDX-License-Identifier: AGPL-3.0-only -->

# Waveshare RP2350-Touch-AMOLED-1.8 V2 port

**Status:** the CO5300AF-05 and CST820 backends are integrated. A previous CI
attempt stopped before tests because the check script lost its executable bit;
that mode is restored in the current branch and fresh CI validation is pending.
Physical panel and touch bring-up is still required. No hardware test or
successful flash is claimed.

This note describes the only display hardware profile retained by this fork:
Waveshare RP2350-Touch-AMOLED-1.8 V2, with a CO5300AF-05 QSPI panel and CST820
touch controller.

## Board identity

- MCU: RP2350A.
- External QSPI flash: W25Q128JVSIQ, 16 MiB.
- Display: 1.8-inch AMOLED, 368×448 pixels, CO5300AF-05 controller.
- Panel interface: four-lane QSPI.
- Touch: CST820 on I2C1, 7-bit address `0x15`, product ID `0xB7`.
- Logical UI: 240×320; rendered content: 336×448, centred with 16-pixel
  black margins at the left and right.

Sources:
- [Waveshare product page](https://www.waveshare.com/RP2350-Touch-AMOLED-1.8.htm)
- [Waveshare wiki](https://www.waveshare.com/wiki/RP2350-Touch-AMOLED-1.8)
- [Official CST820 driver](https://github.com/waveshareteam/RP2350-Touch-AMOLED-1.8/blob/0e90ffa26023251d7cc6404391b11ff3174e2bc8/examples/C/01-LCD/lib/Touch/CST820.c)
  and [header](https://github.com/waveshareteam/RP2350-Touch-AMOLED-1.8/blob/0e90ffa26023251d7cc6404391b11ff3174e2bc8/examples/C/01-LCD/lib/Touch/CST820.h).
  Preserve Waveshare's MIT notice if vendor code is adapted.

## Pin assignment

The values below follow Waveshare's RP2350 Pico SDK sample headers.

| Signal | RP2350 GPIO | Notes |
|---|---:|---|
| LCD_CS | 9 | Active-low panel chip select |
| QSPI_SCLK | 10 | Panel serial clock |
| QSPI_SIO0 | 11 | QSPI data lane 0 |
| QSPI_SIO1 | 12 | QSPI data lane 1 |
| QSPI_SIO2 | 13 | QSPI data lane 2 |
| QSPI_SIO3 | 14 | QSPI data lane 3 |
| LCD_RESET | 15 | Panel reset |
| DSI_PWR_EN | 17 | Drive high to enable panel power |
| TP_INT | 4 | Touch interrupt; current path polls |
| TP_RESET | 5 | Touch-controller reset |
| I2C1_SDA | 6 | Touch I2C1 SDA |
| I2C1_SCL | 7 | Touch I2C1 SCL |

GPIO8 is labelled DOF_INT1 and GPIO18 SYS_OUT in the sample; neither is
claimed by the display/touch backend. GPIO16 is not a panel signal in the
reference pin map.

The panel has no separate PWM backlight. Brightness is controlled through
CO5300AF-05 register `0x51`; GPIO17 is panel power enable, not a brightness
output.

## QSPI transport and geometry

The Waveshare sample uses PIO0 state machine 0 with a four-output program.
Command/address bytes are expanded onto DIO0; pixel data is streamed as raw
bytes over DIO0–DIO3. The panel is selected by GPIO9.

The CO5300AF-05 controller exposes a 384-column address space. The visible
368-column glass begins at X=16, so the panel driver adds a 16-column offset
when programming X windows. The driver keeps command/window setup separate
from the four-lane pixel payload.

The physical panel is 368×448 RGB. A full RGB565 frame is 329,728 bytes.
The shared UI retains its 240×320 logical coordinate space. The backend renders
that canvas into a centred 336×448 region, leaving 16-pixel black margins at
each side. Touch coordinates are parsed in the full 368×448 panel space and
mapped through the inverse 7:5 viewport transform. Contacts in the black
margins are rejected. Host tests cover the transform; physical edge alignment
still needs verification.

## CST820 touch protocol

The CST820 uses 7-bit I2C address `0x15`, product-ID register `0xA7`, and
expected product ID `0xB7`. Reset is GPIO5: high for 20 ms, low for 20 ms,
then high for 50 ms.

The firmware reads the product ID and rejects an unexpected controller. It
then applies Waveshare's point-mode initialization sequence:

1. Write `0x01` to register `0x15`.
2. Wait 100 ms.
3. Write `0xFF` to register `0xFE` to disable auto-sleep.
4. Write `0x00` to register `0x00`.
5. Write `0x60` to register `0xFA` for point mode.

A six-byte report is read from register `0x01`:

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
`y = ((buf[4] & 0x0f) << 8) | buf[5]`.
The parser accepts the configured 368×448 panel coordinate space without
endpoint rescaling, then maps the point into the 240×320 UI.

## CO5300AF-05 initialization

The implemented sequence follows the Waveshare RP2350 sample:

1. Drive panel power enable GPIO17 high.
2. Reset GPIO15: high for 10 ms, high for a further 50 ms, low for 50 ms,
   then high for 300 ms.
3. Send sleep-out command `0x11`, then wait 120 ms.
4. Program control and TE settings: `0xC4 = [0x80]`,
   `0x44 = [0x01, 0xD7]`, `0x35 = [0x00]`, and `0x53 = [0x20]`.
5. Send display-on `0x29`, then wait 10 ms.
6. Set brightness `0x51 = [0xA0]`, inversion off `0x20`, scan direction
   `0x36 = [0x00]`, and RGB565 format `0x3A = [0x05]`.

For a window update, the driver sends `0x2A` with X start/end, `0x2B` with
Y start/end, then `0x2C` before pixel data. X coordinates include the
controller's 16-column visible-area offset. Register commands use QSPI write
opcode `0x02` and a 24-bit register address; the pixel stream uses opcode
`0x32` with register address `0x2C`.

These values are a porting reference from the vendor demo. A logic-analyzer
check and physical smoke test are still required.

## Build and validation

The intended reproducible build is:

```sh
nix build .#firmware-amoled
```

The package builds with the AMOLED feature, 16 MB flash geometry and no
addressable LED. It also passes `--abs-block` to the partition-table and UF2
conversion steps so the output carries the RP2350 ABSOLUTE-family block as
well as the RP2350 ARM-S family blocks.

Validation gates:

- CI build, warning-free clippy, host tests and security audit.
- Physical panel power/reset/init and color/orientation check.
- Full-frame and partial-window QSPI updates.
- CST820 edge readout and repeated touch/reset cycles.
- End-to-end on-device PIN entry and trusted Approve/Deny with a known
  relying-party string.

A successful compile alone is not hardware validation. Do not flash the
resulting UF2 until CI is green and the physical smoke test has confirmed
panel orientation, colors, touch edges, PIN entry and approve/deny behavior.
