// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 RS-Key contributors

//! CO5300AF-05 register and pixel transactions for the Waveshare RP2350 AMOLED panel.
//!
//! Rendering remains in rsk-ui; this is the hardware-facing command layer.
//! It deliberately exposes bounded window writes instead of a framebuffer.

use embassy_futures::block_on;
use embassy_rp::gpio::Output;
use embassy_time::{Duration, block_for};

use crate::amoled_qspi::PioQspiTx;

/// 368x448 CO5300AF-05 panel connection.
pub(crate) struct Co5300Panel {
    qspi: PioQspiTx,
    cs: Output<'static>,
    // Keep reset and panel power pins claimed for the panel's lifetime.
    _reset: Output<'static>,
    _power: Output<'static>,
}

impl Co5300Panel {
    pub(crate) fn new(
        qspi: PioQspiTx,
        cs: Output<'static>,
        mut reset: Output<'static>,
        mut power: Output<'static>,
    ) -> Self {
        // Power is enabled before reset; keep chip select inactive during bring-up.
        power.set_high();
        reset.set_high();
        block_for(Duration::from_millis(10));

        reset.set_high();
        block_for(Duration::from_millis(50));
        reset.set_low();
        block_for(Duration::from_millis(50));
        reset.set_high();
        block_for(Duration::from_millis(300));

        let mut panel = Self {
            qspi,
            cs,
            _reset: reset,
            _power: power,
        };
        panel.initialize();
        panel
    }

    /// Send one CO5300AF-05 register write. The command and 24-bit register address
    /// are serially encoded on DIO0; data bytes use the same command lane.
    fn write_register(&mut self, register: u8, parameters: &[u8]) {
        self.cs.set_low();
        for byte in [0x02, 0x00, register, 0x00]
            .into_iter()
            .chain(parameters.iter().copied())
        {
            self.qspi.write_command_byte(byte);
        }
        self.qspi.flush();
        self.cs.set_high();
    }

    fn initialize(&mut self) {
        // Waveshare RP2350 CO5300AF-05 initialization sequence.
        self.write_register(0x11, &[]); // Sleep out.
        block_for(Duration::from_millis(120));
        self.write_register(0xC4, &[0x80]);
        self.write_register(0x44, &[0x01, 0xD7]); // V2 TE scanline.
        self.write_register(0x35, &[0x00]); // TE output.
        self.write_register(0x53, &[0x20]);
        block_for(Duration::from_millis(10));
        self.write_register(0x29, &[]); // Display on.
        block_for(Duration::from_millis(10));
        self.write_register(0x51, &[0xA0]); // Waveshare V2 default brightness.
        self.write_register(0x20, &[]); // Display inversion off.
        self.write_register(0x36, &[0x00]); // Scan direction.
        self.write_register(0x3A, &[0x05]); // V2 RGB565 pixel format.
    }

    pub(crate) fn set_brightness(&mut self, brightness: u8) {
        self.write_register(0x51, &[brightness]);
    }

    /// Set an exclusive-end pixel window, matching the display driver's Rect API.
    fn set_window(&mut self, x: u16, y: u16, width: u16, height: u16) {
        assert!(width != 0 && height != 0);
        assert!(u32::from(x) + u32::from(width) <= 368);
        assert!(u32::from(y) + u32::from(height) <= 448);
        // CO5300AF-05 has a 384-column address space; the visible 368-column
        // glass starts at controller column 16 (Waveshare V2 driver).
        let x_start = x + 16;
        let x_end = x_start + width - 1;
        let y_end = y + height - 1;
        self.write_register(
            0x2A,
            &[
                (x_start >> 8) as u8,
                x_start as u8,
                (x_end >> 8) as u8,
                x_end as u8,
            ],
        );
        self.write_register(
            0x2B,
            &[(y >> 8) as u8, y as u8, (y_end >> 8) as u8, y_end as u8],
        );
        self.write_register(0x2C, &[]);
    }

    /// Begin a bounded pixel stream after setting an exclusive-end window.
    pub(crate) fn begin_stream_window(&mut self, x: u16, y: u16, width: u16, height: u16) {
        self.set_window(x, y, width, height);
        self.cs.set_low();
        for byte in [0x32, 0x00, 0x2C, 0x00] {
            self.qspi.write_command_byte(byte);
        }
        self.qspi.flush();
    }

    /// Append RGB565 bytes to the currently selected pixel stream.
    pub(crate) fn write_stream_pixels(&mut self, pixels: &[u8]) {
        block_on(self.qspi.write_pixels(pixels));
    }

    /// Complete the current pixel stream and release chip select.
    pub(crate) fn finish_stream_window(&mut self) {
        self.qspi.flush();
        self.cs.set_high();
    }

    /// Fill a physical panel window with one RGB565 colour using one bounded row.
    pub(crate) fn write_solid_window(
        &mut self,
        x: u16,
        y: u16,
        width: u16,
        height: u16,
        color: u16,
    ) {
        assert!(width != 0 && width <= 368);
        let bytes = color.to_be_bytes();
        let mut row = [0u8; 368 * 2];
        for pixel in row[..usize::from(width) * 2].chunks_exact_mut(2) {
            pixel.copy_from_slice(&bytes);
        }
        self.begin_stream_window(x, y, width, height);
        for _ in 0..height {
            self.write_stream_pixels(&row[..usize::from(width) * 2]);
        }
        self.finish_stream_window();
    }

    pub(crate) fn clear(&mut self, color: u16, row: &mut [u8; 368 * 2]) {
        let bytes = color.to_be_bytes();
        for pixel in row.chunks_exact_mut(2) {
            pixel.copy_from_slice(&bytes);
        }
        self.begin_stream_window(0, 0, 368, 448);
        for _ in 0..448 {
            self.write_stream_pixels(row);
        }
        self.finish_stream_window();
    }
}
