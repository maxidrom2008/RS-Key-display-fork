// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 RS-Key contributors

//! Waveshare RP2350-Touch-AMOLED-1.8 trusted-display backend.
//!
//! The board-specific CO5300AF-05 QSPI and touch-controller I2C drivers live here; consent,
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
    pixelcolor::{IntoStorage, Rgb565},
    primitives::Rectangle,
};

use rsk_display::TouchPad;
use rsk_rsa::RsaKey;

use crate::amoled_panel::Co5300Panel;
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
const CST820_TOUCH_WIDTH: u16 = 368;
const CST820_TOUCH_HEIGHT: u16 = 448;

const PHYSICAL_WIDTH: u16 = 368;
const LOGICAL_WIDTH: u16 = rsk_ui::PANEL_W;
const LOGICAL_HEIGHT: u16 = rsk_ui::PANEL_H;
const OUTPUT_ROW_BYTES: usize = PHYSICAL_WIDTH as usize * 2;

/// The shared UI remains 240x320; it is uniformly scaled 7:5 to 336x448
/// and centered with 16-pixel side gutters on the 368x448 AMOLED panel.
pub(crate) struct Panel {
    hardware: Co5300Panel,
    damage_key: rsk_ui::scene::DamageKey,
}

impl Panel {
    fn new(hardware: Co5300Panel, damage_key: rsk_ui::scene::DamageKey) -> Self {
        Self {
            hardware,
            damage_key,
        }
    }

    /// Present one or two adjacent logical scanlines in a single QSPI window.
    /// Direct DrawTarget output often emits the same horizontal run on adjacent
    /// rows (notably antialiased glyphs); keeping those rows in one window avoids
    /// repeatedly restarting the CO5300 pixel stream between scanlines.
    fn present_direct_rows(&mut self, x: u16, y: u16, first: &[u8], second: Option<&[u8]>) {
        let width = first.len() / 2;
        if width == 0 || second.is_some_and(|row| row.len() != first.len()) {
            return;
        }

        let logical_height = if second.is_some() { 2 } else { 1 };
        let logical = rsk_ui::Rect::new(x, y, width as u16, logical_height);
        let Some(physical) = rsk_ui::touch::map_ui_rect_to_rp2350_amoled(logical) else {
            return;
        };

        let mut output = [0u8; OUTPUT_ROW_BYTES];
        self.hardware
            .begin_stream_window(physical.x, physical.y, physical.w, physical.h);
        for (row_index, source) in [Some(first), second].into_iter().flatten().enumerate() {
            let logical_y = y + row_index as u16;
            let mut used = 0usize;
            for offset in 0..width {
                let logical_x = x + offset as u16;
                let pixel = &source[offset * 2..offset * 2 + 2];
                for _ in scale_x_edge(logical_x)..scale_x_edge(logical_x + 1) {
                    output[used..used + 2].copy_from_slice(pixel);
                    used += 2;
                }
            }
            for _ in 0..(scale_y_edge(logical_y + 1) - scale_y_edge(logical_y)) {
                self.hardware.write_stream_pixels(&output[..used]);
            }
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
    16 + ((u32::from(value) * 7).div_ceil(5)) as u16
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
        let mut source = [0u8; LOGICAL_WIDTH as usize * 2];
        let mut pending = [0u8; LOGICAL_WIDTH as usize * 2];
        let mut start = EgPoint::new(0, 0);
        let mut previous = EgPoint::new(-2, -2);
        let mut pending_start = EgPoint::new(0, 0);
        let mut used = 0usize;
        let mut pending_used = 0usize;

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
                if pending_used != 0
                    && start.x == pending_start.x
                    && used == pending_used
                    && start.y == pending_start.y + 1
                {
                    self.present_direct_rows(
                        pending_start.x as u16,
                        pending_start.y as u16,
                        &pending[..pending_used],
                        Some(&source[..used]),
                    );
                    pending_used = 0;
                } else {
                    if pending_used != 0 {
                        self.present_direct_rows(
                            pending_start.x as u16,
                            pending_start.y as u16,
                            &pending[..pending_used],
                            None,
                        );
                    }
                    pending[..used].copy_from_slice(&source[..used]);
                    pending_start = start;
                    pending_used = used;
                }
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
            if pending_used != 0
                && start.x == pending_start.x
                && used == pending_used
                && start.y == pending_start.y + 1
            {
                self.present_direct_rows(
                    pending_start.x as u16,
                    pending_start.y as u16,
                    &pending[..pending_used],
                    Some(&source[..used]),
                );
                pending_used = 0;
            } else {
                if pending_used != 0 {
                    self.present_direct_rows(
                        pending_start.x as u16,
                        pending_start.y as u16,
                        &pending[..pending_used],
                        None,
                    );
                }
                pending[..used].copy_from_slice(&source[..used]);
                pending_start = start;
                pending_used = used;
            }
        }
        if pending_used != 0 {
            self.present_direct_rows(
                pending_start.x as u16,
                pending_start.y as u16,
                &pending[..pending_used],
                None,
            );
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
        // Diagnostic mode: bypass tile-diff updates and send one complete frame.
        // If this removes intermittent glyph corruption, the fault is in damage
        // rectangle selection/partial-window updates rather than glyph rasterization.
        self.present_rect(
            scene,
            rsk_ui::Rect::new(0, 0, LOGICAL_WIDTH, LOGICAL_HEIGHT),
        );
        true
    }

    fn present_damage(&mut self, scene: &rsk_ui::scene::Scene, rects: &[rsk_ui::Rect]) -> bool {
        // DamageFrame contains only the semantic repaint, not a complete screen;
        // it must remain clipped to its recorded rectangles.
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

        // Waveshare's V2 reference design uses CST820; keep the FT3168 probe as a
        // compatibility fallback for V1 boards. Select the driver by the
        // controller's ID rather than relying on the product name.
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

impl TouchPad for Touch {
    fn read(&mut self) -> Option<rsk_ui::Point> {
        match self.controller {
            TouchController::Ft3168 => {
                let mut report = [0u8; 5];
                if self
                    .i2c
                    .blocking_write_read(FT3168_ADDRESS, &[FT3168_REPORT_REGISTER], &mut report)
                    .is_err()
                {
                    return None;
                }
                let point = rsk_ui::touch::parse_ft3168(&report, 368, 448)?;
                rsk_ui::touch::map_rp2350_amoled_to_ui(point)
            }
            TouchController::Cst820 => {
                let mut report = [0u8; 6];
                if self
                    .i2c
                    .blocking_write_read(CST820_ADDRESS, &[CST820_REPORT_REGISTER], &mut report)
                    .is_err()
                {
                    return None;
                }
                let point =
                    rsk_ui::touch::parse_cst820(&report, CST820_TOUCH_WIDTH, CST820_TOUCH_HEIGHT)?;
                rsk_ui::touch::map_cst820_to_ui(point)
            }
        }
    }
}

/// This panel has no separate backlight or wake button: brightness is DCS 0x51
/// on the CO5300AF-05, and touch wakes it. The shared flow supplies all other hooks.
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
    let mut hardware = Co5300Panel::new(qspi, cs, reset, power);
    let mut blank_row = [0u8; PHYSICAL_WIDTH as usize * 2];
    hardware.clear(0, &mut blank_row);

    let mut damage_key_bytes = [0u8; 16];
    rsk_sdk::Rng::fill(&mut *rng.borrow_mut(), &mut damage_key_bytes);
    let damage_key = [
        u64::from_le_bytes(damage_key_bytes[..8].try_into().unwrap()),
        u64::from_le_bytes(damage_key_bytes[8..].try_into().unwrap()),
    ];
    let panel = Panel::new(hardware, damage_key);
    let touch = Touch::new(touch.i2c, touch.rst);
    let hooks = DisplayHooks;
    rsk_display::Ui::new(panel, touch, hooks, info, fs, keys, rng)
}

#[embassy_executor::task]
pub async fn status_task(ui: &'static RefCell<Ui>) {
    rsk_display::status_loop(ui).await;
}
