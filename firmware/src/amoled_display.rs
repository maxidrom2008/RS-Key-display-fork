// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 RS-Key contributors

//! Waveshare RP2350-Touch-AMOLED-1.8 trusted-display backend.
//!
//! The board-specific SH8601 QSPI and touch-controller I2C drivers live here; consent,
//! PIN entry, onboarding, and settings remain in the shared rsk-display flow.

use alloc::boxed::Box;
use core::cell::RefCell;
use core::convert::Infallible;

use embassy_rp::gpio::Output;
use embassy_rp::i2c::{Blocking as I2cBlocking, I2c};
use embassy_rp::peripherals::I2C1;
use embassy_time::{Duration, Instant, block_for};
use embedded_graphics::{
    Pixel,
    draw_target::DrawTarget,
    geometry::{OriginDimensions, Point as EgPoint, Size},
    mono_font::{MonoTextStyle, ascii::FONT_6X10},
    pixelcolor::{IntoStorage, Rgb565},
    prelude::{Drawable, RgbColor},
    primitives::Rectangle,
    text::Text,
};

use rsk_display::TouchPad;
use rsk_rsa::RsaKey;

use crate::amoled_panel::Sh8601Panel;
use crate::amoled_qspi::PioQspiTx;
use crate::flash_storage::FlashStorage;
use crate::handler::{FidoRng, Store};

pub use rsk_display::{DeviceInfo, DeviceKeys};

const FT3168_ADDRESS: u16 = 0x38;
const FT3168_DEVICE_ID_REGISTER: u8 = 0xA0;
const FT3168_DEVICE_ID: u8 = 0x03;
const FT3168_POWER_MODE_REGISTER: u8 = 0xA5;
const FT3168_POWER_ACTIVE: u8 = 0x01;
const FT3168_REPORT_REGISTER: u8 = 0x02;
const CST820_ADDRESS: u16 = 0x15;
const CST820_PRODUCT_ID_REGISTER: u8 = 0xA7;
const CST820_PRODUCT_ID: u8 = 0xB7;
const CST820_REPORT_REGISTER: u8 = 0x01;
const CST820_TOUCH_WIDTH: u16 = 360;
const CST820_TOUCH_HEIGHT: u16 = 440;

const PHYSICAL_WIDTH: u16 = 368;
const LOGICAL_WIDTH: u16 = rsk_ui::PANEL_W;
const LOGICAL_HEIGHT: u16 = rsk_ui::PANEL_H;

const OUTPUT_ROW_BYTES: usize = PHYSICAL_WIDTH as usize * 2;

/// The shared UI remains 240x320; this backend scales it to fill the full
/// 368x448 active AMOLED area (23:15 horizontally, 7:5 vertically).
pub(crate) struct Panel {
    hardware: Sh8601Panel,
    damage_key: rsk_ui::scene::DamageKey,
    tile_tags: [rsk_ui::scene::DamageTag; rsk_ui::scene::DAMAGE_TILES],
    tags_valid: bool,
}

impl Panel {
    fn new(hardware: Sh8601Panel, damage_key: rsk_ui::scene::DamageKey) -> Self {
        Self {
            hardware,
            damage_key,
            tile_tags: [0; rsk_ui::scene::DAMAGE_TILES],
            tags_valid: false,
        }
    }

    /// Present one contiguous logical scanline, scaling it into the physical panel.
    /// Used for direct DrawTarget paths such as the activity spinner and AA text;
    /// each contiguous run is one QSPI window, not one transaction per pixel.
    fn present_direct_row(&mut self, x: u16, y: u16, source: &[u8]) {
        let width = source.len() / 2;
        if width == 0 {
            return;
        }

        let logical = rsk_ui::Rect::new(x, y, width as u16, 1);
        let Some(physical) = rsk_ui::touch::map_ui_rect_to_rp2350_amoled(logical) else {
            return;
        };

        let mut output = [0u8; OUTPUT_ROW_BYTES];
        let mut used = 0usize;
        for offset in 0..width {
            let logical_x = x + offset as u16;
            let pixel = &source[offset * 2..offset * 2 + 2];
            for _ in scale_x_edge(logical_x)..scale_x_edge(logical_x + 1) {
                output[used..used + 2].copy_from_slice(pixel);
                used += 2;
            }
        }

        self.hardware
            .begin_stream_window(physical.x, physical.y, physical.w, physical.h);
        for _ in 0..scale_y_edge(y + 1) - scale_y_edge(y) {
            self.hardware.write_stream_pixels(&output[..used]);
        }
        self.hardware.finish_stream_window();
    }

    fn present_rect(&mut self, scene: &rsk_ui::scene::Scene, rect: rsk_ui::Rect) {
        let Some(physical) = rsk_ui::touch::map_ui_rect_to_rp2350_amoled(rect) else {
            return;
        };

        // One logical source row and one expanded physical row are sufficient:
        // the 7:5 transform expands each source row/column to one or two pixels.
        let mut source = [0u8; LOGICAL_WIDTH as usize * 2];
        let mut output = [0u8; OUTPUT_ROW_BYTES];
        self.hardware
            .begin_stream_window(physical.x, physical.y, physical.w, physical.h);

        for y in rect.y..rect.y + rect.h {
            scene.raster_band(rect, y, 1, &mut source);
            let mut used = 0usize;
            for x in rect.x..rect.x + rect.w {
                let first = scale_x_edge(x);
                let last = scale_x_edge(x + 1);
                let source_offset = usize::from(x - rect.x) * 2;
                for _ in first..last {
                    output[used..used + 2]
                        .copy_from_slice(&source[source_offset..source_offset + 2]);
                    used += 2;
                }
            }

            let row_repeats = scale_y_edge(y + 1) - scale_y_edge(y);
            for _ in 0..row_repeats {
                self.hardware.write_stream_pixels(&output[..used]);
            }
        }

        self.hardware.finish_stream_window();
    }
}

fn scale_x_edge(value: u16) -> u16 {
    ((u32::from(value) * 23).div_ceil(15)) as u16
}

fn scale_y_edge(value: u16) -> u16 {
    ((u32::from(value) * 7).div_ceil(5)) as u16
}

impl OriginDimensions for Panel {
    fn size(&self) -> Size {
        Size::new(u32::from(LOGICAL_WIDTH), u32::from(LOGICAL_HEIGHT))
    }
}

impl DrawTarget for Panel {
    type Color = Rgb565;
    type Error = Infallible;

    fn draw_iter<I: IntoIterator<Item = Pixel<Rgb565>>>(
        &mut self,
        pixels: I,
    ) -> Result<(), Self::Error> {
        self.tags_valid = false;
        let mut source = [0u8; LOGICAL_WIDTH as usize * 2];
        let mut start = EgPoint::new(0, 0);
        let mut previous = EgPoint::new(-2, -2);
        let mut used = 0usize;

        for Pixel(point, color) in pixels {
            if point.x < 0
                || point.y < 0
                || point.x >= i32::from(LOGICAL_WIDTH)
                || point.y >= i32::from(LOGICAL_HEIGHT)
            {
                continue;
            }

            if used != 0
                && (point.y != previous.y || point.x != previous.x + 1 || used + 2 > source.len())
            {
                self.present_direct_row(start.x as u16, start.y as u16, &source[..used]);
                used = 0;
            }
            if used == 0 {
                start = point;
            }
            let bytes = color.into_storage().to_be_bytes();
            source[used..used + 2].copy_from_slice(&bytes);
            used += 2;
            previous = point;
        }

        if used != 0 {
            self.present_direct_row(start.x as u16, start.y as u16, &source[..used]);
        }
        Ok(())
    }

    fn fill_contiguous<I: IntoIterator<Item = Rgb565>>(
        &mut self,
        area: &Rectangle,
        colors: I,
    ) -> Result<(), Self::Error> {
        let width = area.size.width;
        let count = width.saturating_mul(area.size.height);
        if count == 0 {
            return Ok(());
        }

        let mut x = 0u32;
        let mut y = 0u32;
        self.draw_iter(colors.into_iter().take(count as usize).map(|color| {
            let point = EgPoint::new(
                area.top_left.x.saturating_add(x as i32),
                area.top_left.y.saturating_add(y as i32),
            );
            x += 1;
            if x == width {
                x = 0;
                y += 1;
            }
            Pixel(point, color)
        }))
    }

    fn fill_solid(&mut self, area: &Rectangle, color: Rgb565) -> Result<(), Self::Error> {
        self.tags_valid = false;
        let left = area.top_left.x.max(0).min(i32::from(LOGICAL_WIDTH));
        let top = area.top_left.y.max(0).min(i32::from(LOGICAL_HEIGHT));
        let right = area
            .top_left
            .x
            .saturating_add(area.size.width as i32)
            .max(0)
            .min(i32::from(LOGICAL_WIDTH));
        let bottom = area
            .top_left
            .y
            .saturating_add(area.size.height as i32)
            .max(0)
            .min(i32::from(LOGICAL_HEIGHT));
        if left >= right || top >= bottom {
            return Ok(());
        }

        let logical = rsk_ui::Rect::new(
            left as u16,
            top as u16,
            (right - left) as u16,
            (bottom - top) as u16,
        );
        let Some(physical) = rsk_ui::touch::map_ui_rect_to_rp2350_amoled(logical) else {
            return Ok(());
        };
        self.hardware.write_solid_window(
            physical.x,
            physical.y,
            physical.w,
            physical.h,
            color.into_storage(),
        );
        Ok(())
    }

    fn clear(&mut self, color: Rgb565) -> Result<(), Self::Error> {
        self.tags_valid = false;
        let mut row = [0u8; PHYSICAL_WIDTH as usize * 2];
        self.hardware.clear(color.into_storage(), &mut row);
        Ok(())
    }
}

impl rsk_ui::scene::FrameTarget for Panel {
    fn damage_key(&self) -> rsk_ui::scene::DamageKey {
        self.damage_key
    }

    fn present_scene(&mut self, scene: &rsk_ui::scene::Scene) -> bool {
        let mut next_tags = [0; rsk_ui::scene::DAMAGE_TILES];
        let mut rects = [rsk_ui::Rect::new(0, 0, 0, 0); rsk_ui::scene::DAMAGE_TILES];
        let len = scene.damage_rects(&self.tile_tags, self.tags_valid, &mut next_tags, &mut rects);
        for rect in &rects[..len] {
            self.present_rect(scene, *rect);
        }
        self.tile_tags = next_tags;
        self.tags_valid = true;
        true
    }

    fn present_damage(&mut self, scene: &rsk_ui::scene::Scene, rects: &[rsk_ui::Rect]) -> bool {
        self.tags_valid = false;
        for rect in rects {
            self.present_rect(scene, *rect);
        }
        true
    }

    fn set_brightness(&mut self, duty: u16) {
        self.hardware.set_brightness(duty.min(255) as u8);
    }
}

/// Hardware handles passed from main after USB enumeration has started.
pub struct PanelHw {
    pub qspi: PioQspiTx,
    pub cs: Output<'static>,
    pub reset: Output<'static>,
    pub power: Output<'static>,
}

pub struct TouchHw {
    pub i2c: I2c<'static, I2C1, I2cBlocking>,
    pub rst: Output<'static>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum TouchController {
    Ft3168,
    Cst820,
}

#[derive(Clone, Copy)]
struct TouchSample {
    controller: TouchController,
    report: [u8; 6],
    len: usize,
}

impl TouchSample {
    fn raw_point(&self) -> Option<rsk_ui::Point> {
        match self.controller {
            TouchController::Ft3168 if self.report[0] & 0x0F != 0 => Some(rsk_ui::Point::new(
                (u16::from(self.report[1] & 0x0F) << 8) | u16::from(self.report[2]),
                (u16::from(self.report[3] & 0x0F) << 8) | u16::from(self.report[4]),
            )),
            TouchController::Cst820 if self.report[1] & 0x0F != 0 => Some(rsk_ui::Point::new(
                (u16::from(self.report[2] & 0x0F) << 8) | u16::from(self.report[3]),
                (u16::from(self.report[4] & 0x0F) << 8) | u16::from(self.report[5]),
            )),
            _ => None,
        }
    }

    fn controller_name(&self) -> &'static str {
        match self.controller {
            TouchController::Ft3168 => "FT3168",
            TouchController::Cst820 => "CST820",
        }
    }
}

pub(crate) struct Touch {
    i2c: I2c<'static, I2C1, I2cBlocking>,
    _reset: Output<'static>,
    controller: TouchController,
}

impl Touch {
    fn new(mut i2c: I2c<'static, I2C1, I2cBlocking>, mut reset: Output<'static>) -> Self {
        reset.set_high();
        block_for(Duration::from_millis(20));
        reset.set_low();
        block_for(Duration::from_millis(20));
        reset.set_high();
        block_for(Duration::from_millis(50));

        // Waveshare currently documents FT3168 for this board, while the
        // first hardware sample recorded for this port identified CST820 by its
        // 0xB7 product ID. Probe both so the touch path matches the controller
        // actually populated on the board rather than relying on the model name.
        let mut ft3168_id = [0u8; 1];
        let ft3168_present = i2c
            .blocking_write(
                FT3168_ADDRESS,
                &[FT3168_POWER_MODE_REGISTER, FT3168_POWER_ACTIVE],
            )
            .is_ok()
            && {
                block_for(Duration::from_millis(20));
                i2c.blocking_write_read(
                    FT3168_ADDRESS,
                    &[FT3168_DEVICE_ID_REGISTER],
                    &mut ft3168_id,
                )
                .is_ok()
                    && ft3168_id[0] == FT3168_DEVICE_ID
            };

        let controller = if ft3168_present {
            TouchController::Ft3168
        } else {
            let mut product_id = [0u8; 1];
            i2c.blocking_write_read(
                CST820_ADDRESS,
                &[CST820_PRODUCT_ID_REGISTER],
                &mut product_id,
            )
            .expect("touch probe failed: neither FT3168 (0x38) nor CST820 (0x15) responded");
            assert_eq!(
                product_id[0], CST820_PRODUCT_ID,
                "unexpected CST820 product ID: expected 0xB7"
            );

            // Waveshare's official CST820 point-mode initialization sequence.
            i2c.blocking_write(CST820_ADDRESS, &[0x15, 0x01])
                .expect("CST820 initial mode write failed");
            block_for(Duration::from_millis(100));
            i2c.blocking_write(CST820_ADDRESS, &[0xFE, 0xFF])
                .expect("CST820 register FE write failed");
            i2c.blocking_write(CST820_ADDRESS, &[0x00, 0x00])
                .expect("CST820 register 00 write failed");
            i2c.blocking_write(CST820_ADDRESS, &[0xFA, 0x60])
                .expect("CST820 point-mode write failed");

            TouchController::Cst820
        };

        Self {
            i2c,
            _reset: reset,
            controller,
        }
    }
}

impl Touch {
    fn read_sample(&mut self) -> Option<TouchSample> {
        let mut report = [0u8; 6];
        let (address, register, len) = match self.controller {
            TouchController::Ft3168 => (FT3168_ADDRESS, FT3168_REPORT_REGISTER, 5),
            TouchController::Cst820 => (CST820_ADDRESS, CST820_REPORT_REGISTER, 6),
        };
        self.i2c
            .blocking_write_read(address, &[register], &mut report[..len])
            .ok()?;
        Some(TouchSample {
            controller: self.controller,
            report,
            len,
        })
    }
}

impl TouchPad for Touch {
    fn read(&mut self) -> Option<rsk_ui::Point> {
        let sample = self.read_sample()?;
        match sample.controller {
            TouchController::Ft3168 => {
                let point = rsk_ui::touch::parse_ft3168(&sample.report[..sample.len], 368, 448)?;
                rsk_ui::touch::map_rp2350_amoled_to_ui(point)
            }
            TouchController::Cst820 => {
                let point = rsk_ui::touch::parse_cst820(
                    &sample.report[..sample.len],
                    CST820_TOUCH_WIDTH,
                    CST820_TOUCH_HEIGHT,
                )?;
                rsk_ui::touch::map_cst820_to_ui(point)
            }
        }
    }
}

fn draw_diagnostic_text(panel: &mut Panel, value: &str, x: i32, y: i32, color: Rgb565) {
    let style = MonoTextStyle::new(&FONT_6X10, color);
    let _ = Text::new(value, EgPoint::new(x, y), style).draw(panel);
}

fn show_raw_touch_diagnostic(panel: &mut Panel, touch: &mut Touch) {
    const SAMPLE_COUNT: usize = 300; // 30 seconds at 10 Hz.
    let background = Rgb565::BLACK;
    let grid = Rgb565::new(5, 12, 8);
    let white = Rgb565::WHITE;

    let _ = panel.clear(background);
    draw_diagnostic_text(panel, "RAW TOUCH DIAGNOSTIC", 8, 18, white);
    draw_diagnostic_text(panel, "Tap corners, edges, center", 8, 34, white);
    draw_diagnostic_text(panel, "Grid is a visual reference", 8, 50, white);

    // Draw the reference grid once. Raw sensor coordinates are plotted without
    // the firmware's calibration or logical UI coordinate transform.
    for x in [0, 60, 120, 180, 239] {
        let _ = panel.draw_iter((0..320).map(|y| Pixel(EgPoint::new(x, y), grid)));
    }
    for y in [70, 130, 190, 250, 319] {
        let _ = panel.draw_iter((0..240).map(|x| Pixel(EgPoint::new(x, y), grid)));
    }

    for _ in 0..SAMPLE_COUNT {
        let _ = panel.fill_solid(
            &Rectangle::new(EgPoint::new(4, 258), Size::new(232, 58)),
            background,
        );

        match touch.read_sample() {
            Some(sample) => {
                draw_diagnostic_text(panel, sample.controller_name(), 8, 272, white);
                let report = alloc::format!(
                    "RAW: {:02X} {:02X} {:02X} {:02X} {:02X} {:02X}",
                    sample.report[0],
                    sample.report[1],
                    sample.report[2],
                    sample.report[3],
                    sample.report[4],
                    sample.report[5],
                );
                if let Some(point) = sample.raw_point() {
                    let coords = alloc::format!("X={}  Y={}", point.x, point.y);
                    draw_diagnostic_text(panel, &coords, 8, 286, Rgb565::new(0, 63, 0));

                    let (max_x, max_y) = match sample.controller {
                        TouchController::Cst820 => (359u32, 439u32),
                        TouchController::Ft3168 => (367u32, 447u32),
                    };
                    let x = ((u32::from(point.x).min(max_x) * 239) / max_x) as i32;
                    let y = ((u32::from(point.y).min(max_y) * 319) / max_y) as i32;
                    let _ = panel.draw_iter((-7..=7).map(|dx| {
                        Pixel(EgPoint::new(x + dx, y), Rgb565::GREEN)
                    }));
                    let _ = panel.draw_iter((-7..=7).map(|dy| {
                        Pixel(EgPoint::new(x, y + dy), Rgb565::GREEN)
                    }));
                } else {
                    draw_diagnostic_text(panel, "NO ACTIVE CONTACT", 8, 286, white);
                }
                draw_diagnostic_text(panel, &report, 8, 302, white);
            }
            None => draw_diagnostic_text(panel, "I2C READ ERROR", 8, 272, Rgb565::RED),
        }

        block_for(Duration::from_millis(100));
    }

    let _ = panel.clear(background);
}

/// This panel has no separate backlight or wake button: brightness is DCS 0x51
/// on the SH8601, and touch wakes it. The shared flow supplies all other hooks.
pub struct DisplayHooks;

impl rsk_display::Hooks for DisplayHooks {
    fn led_status(&self) -> u8 {
        crate::led::status()
    }

    fn set_led_status(&mut self, status: u8) {
        crate::led::set_status(status);
    }

    fn attach_elapsed_ms(&self) -> u64 {
        crate::usb_attach::elapsed_ms()
    }

    fn host_request_pending_after(&self, since: Instant) -> bool {
        crate::worker::host_request_pending_after(since)
    }

    fn host_request_pending(&self) -> bool {
        crate::worker::host_request_pending()
    }

    fn request_reboot(&mut self, bootsel: bool) {
        crate::vendor::request_reboot(bootsel);
    }

    fn reboot_pending(&self) -> bool {
        crate::vendor::reboot_pending()
    }

    fn note_local_pin_changed(&mut self) {
        crate::handler::note_local_pin_changed();
    }

    fn note_local_pin_failed(&mut self) {
        crate::handler::note_local_pin_changed();
    }

    fn secure_boot_enabled(&self) -> bool {
        use rsk_rescue::Platform as _;
        crate::rescue_platform::RescuePlatform
            .secure_boot_status()
            .enabled
    }

    fn set_up_pending(&mut self, pending: bool) {
        crate::presence::set_up_pending(pending);
    }

    fn set_cancel_requested(&mut self, requested: bool) {
        crate::presence::set_cancel_requested(requested);
    }

    fn cancel_requested(&self) -> bool {
        crate::presence::cancel_requested()
    }

    fn presence_timeout_ms(&self) -> u32 {
        crate::presence::presence_timeout_ms()
    }

    fn set_presence_timeout_ms(&mut self, ms: u32) {
        crate::presence::set_presence_timeout_ms(ms);
    }

    fn rsa_search_progress(
        &mut self,
        nbits: usize,
        rng: &mut dyn rsk_sdk::Rng,
        on_tick: &mut dyn FnMut(),
    ) -> Option<Box<RsaKey>> {
        crate::core1::run_rsa_search_progress(nbits, rng, on_tick)
    }
}

pub type Ui = rsk_display::Ui<'static, Panel, Touch, DisplayHooks, FlashStorage, FidoRng>;
pub type TouchPresence =
    rsk_display::TouchPresence<'static, Panel, Touch, DisplayHooks, FlashStorage, FidoRng>;

pub fn build(
    panel: PanelHw,
    touch: TouchHw,
    info: DeviceInfo,
    fs: &'static RefCell<Store>,
    keys: DeviceKeys,
    rng: &'static RefCell<FidoRng>,
) -> Ui {
    let PanelHw {
        qspi,
        cs,
        reset,
        power,
    } = panel;
    let mut hardware = Sh8601Panel::new(qspi, cs, reset, power);
    // The panel starts at DCS brightness 0; enable it before the temporary
    // diagnostic screen, which runs before the normal UI restores saved brightness.
    hardware.set_brightness(255);
    let mut blank_row = [0u8; PHYSICAL_WIDTH as usize * 2];
    hardware.clear(0, &mut blank_row);

    let mut damage_key_bytes = [0u8; 16];
    rsk_sdk::Rng::fill(&mut *rng.borrow_mut(), &mut damage_key_bytes);
    let damage_key = [
        u64::from_le_bytes(damage_key_bytes[..8].try_into().unwrap()),
        u64::from_le_bytes(damage_key_bytes[8..].try_into().unwrap()),
    ];
    let mut panel = Panel::new(hardware, damage_key);
    let mut touch = Touch::new(touch.i2c, touch.rst);

    // Temporary diagnostic firmware: show raw controller samples before the
    // normal trusted UI starts. No USB descriptors or touch hit-testing change.
    show_raw_touch_diagnostic(&mut panel, &mut touch);

    let hooks = DisplayHooks;
    rsk_display::Ui::new(panel, touch, hooks, info, fs, keys, rng)
}

#[embassy_executor::task]
pub async fn status_task(ui: &'static RefCell<Ui>) {
    rsk_display::status_loop(ui).await;
}
