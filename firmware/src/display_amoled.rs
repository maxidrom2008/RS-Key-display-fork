// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 RS-Key contributors

//! This board's trusted display: the Waveshare RP2350-Touch-AMOLED-1.8 (CO5300
//! over QSPI, CST820 touch over I2C1), plus the board verbs the flow asks for.
//!
//! The flow itself — which screen is shown when, the PIN pad, the Approve/Deny
//! wait — is [`rsk_display`], where a host can run it against a window. What is
//! here is the part that is genuinely this board's: bringing the panel and the
//! touch controller up, and the [`rsk_display::Hooks`] impl wiring CO5300 register brightness,
//! the wake button and the firmware's own globals back in.

use core::cell::RefCell;
use core::sync::atomic::{AtomicU8, Ordering};

use embassy_rp::gpio::{Input, Output};
use embassy_rp::i2c::{Blocking as I2cBlocking, I2c};
use embassy_rp::peripherals::I2C1;
use embassy_time::{Duration, Instant, block_for};

extern crate alloc;
use alloc::boxed::Box;

use rsk_display::{BL_TOP, TouchPad};
use rsk_rsa::RsaKey;

use crate::flash_storage::FlashStorage;
use crate::handler::FidoRng;

#[path = "display_panel_co5300.rs"]
mod display_panel;
use display_panel::Panel;
pub(crate) use display_panel::QspiDisplayTx;

pub use rsk_display::{DeviceInfo, DeviceKeys, UI_YIELD_FLOOR_MS, piv_ref_title};

/// CST820 7-bit I2C address — the touch controller on the Waveshare
/// RP2350-Touch-AMOLED-1.8.
const CST820_ADDR: u16 = 0x15;

/// This board's instance of the flow.
pub type Ui = rsk_display::Ui<'static, Panel, Touch, DisplayHooks>;
/// The on-screen presence backend over this board's panel.
pub type TouchPresence = rsk_display::TouchPresence<'static, Panel, Touch, DisplayHooks>;
/// The cells this board's own screens borrow, handed to `build` and `status_task` only.
pub type Parked = rsk_display::Parked<'static, FlashStorage, FidoRng>;

/// The CO5300 panel's QSPI bus + control pins, bundled so `main` stays within
/// embassy's argument cap when it hands the peripherals over. No DC line (QSPI
/// carries the command in-band).
pub struct PanelHw {
    pub qspi: QspiDisplayTx,
    pub cs: Output<'static>,
    pub rst: Output<'static>,
    /// Shared brightness register value (0x00–0xFF); the panel driver applies
    /// changes through CO5300 register 0x51 on the next frame.
    pub brightness: &'static AtomicU8,
}

/// The touch controller's I2C bus + reset pin.
pub struct TouchHw {
    pub i2c: I2c<'static, I2C1, I2cBlocking>,
    pub rst: Output<'static>,
}

/// The touch controller on I2C1. Owns only the bus; the reset pin is pulsed
/// once during [`build`].
pub struct Touch {
    i2c: I2c<'static, I2C1, I2cBlocking>,
}

impl Touch {
    /// CST820 bring-up after the reset pulse, in point mode (Waveshare's BSP):
    /// data-start, disable auto-sleep, polling work mode, point read mode.
    fn init(&mut self) {
        let _ = self.i2c.blocking_write(CST820_ADDR, &[0x15, 0x01]);
        block_for(Duration::from_millis(100));
        let _ = self.i2c.blocking_write(CST820_ADDR, &[0xFE, 0xFF]);
        let _ = self.i2c.blocking_write(CST820_ADDR, &[0x00, 0x00]);
        let _ = self.i2c.blocking_write(CST820_ADDR, &[0xFA, 0x60]);
    }

    /// CST820 read: six-byte report at register `0x01`. No ack mechanism — the
    /// controller latches the next report on its own.
    fn read_report(&mut self) -> Option<rsk_ui::Point> {
        let mut buf = [0u8; 6];
        match self.i2c.blocking_write_read(CST820_ADDR, &[0x01], &mut buf) {
            Ok(()) => rsk_ui::touch::parse_cst820(&buf).map(|point| {
                // CST820 reports native 368x448 panel coordinates; the retained
                // UI and its hit regions are 240x320. Apply the inverse of the
                // panel driver's nearest-neighbour expansion before hit-testing.
                rsk_ui::Point::new(
                    ((u32::from(point.x) * u32::from(rsk_ui::PANEL_W))
                        / u32::from(rsk_co5300::PANEL_W))
                        .min(u32::from(rsk_ui::PANEL_W - 1)) as u16,
                    ((u32::from(point.y) * u32::from(rsk_ui::PANEL_H))
                        / u32::from(rsk_co5300::PANEL_H))
                        .min(u32::from(rsk_ui::PANEL_H - 1)) as u16,
                )
            }),
            Err(_) => None,
        }
    }
}

impl TouchPad for Touch {
    /// Read the first finger's coordinate, if any, then clear the report so the
    /// controller serves the next one. Any I2C error reads as "no touch". The
    /// coordinate is already in panel pixels: the CST820 reports the panel's own
    /// axes (rotation 0), so no swap or mirror step follows.
    fn read(&mut self) -> Option<rsk_ui::Point> {
        self.read_report()
    }
}

/// The board verbs and firmware globals the flow reaches through.
pub struct DisplayHooks {
    /// Shared brightness value consumed by the CO5300 panel driver.
    brightness: &'static AtomicU8,
    // The CST820 reset (GPIO5), held so its pad isn't disconnected on drop (an
    // embassy `Output` sets funcsel = Null when dropped); never toggled after build.
    #[allow(dead_code)]
    tp_rst: Output<'static>,
    /// The display-sleep wake button (the board's BAT_PWR / a `WAKE_PIN` GPIO) paired
    /// with its `active_high` polarity, or `None` when `WAKE_PIN=none` (touch-only
    /// wake). Polled while asleep.
    wake_btn: Option<(Input<'static>, bool)>,
}

impl rsk_display::Hooks for DisplayHooks {
    fn set_backlight(&mut self, duty: u16) {
        let scaled = (u32::from(duty.min(BL_TOP)) * u32::from(u8::MAX) / u32::from(BL_TOP)) as u8;
        self.brightness.store(scaled, Ordering::Relaxed);
    }

    fn sweep_dead_stack(&mut self) {
        crate::sweep::dead_stack();
    }

    fn wake_pressed(&self) -> bool {
        match &self.wake_btn {
            Some((btn, active_high)) => {
                if *active_high {
                    btn.is_high()
                } else {
                    btn.is_low()
                }
            }
            None => false,
        }
    }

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

    fn note_local_piv_changed(&mut self) {
        crate::handler::note_local_piv_changed();
    }

    fn note_local_pin_changed(&mut self) {
        crate::handler::note_local_pin_changed();
    }

    /// The same worker signal, because its whole effect is what both events need:
    /// end the RAM `pinUvAuthToken` before either transport's next FIDO command. They
    /// stay mapped together only while that holds — a re-key-*specific* side effect
    /// added there would then fire on a failed check too.
    fn note_local_pin_failed(&mut self) {
        crate::handler::note_local_pin_changed();
    }

    fn secure_boot_enabled(&self) -> bool {
        use rsk_rescue::Platform as _;
        // A pure OTP read (no flash / no shared borrow) — true only on a fused,
        // secure-boot device, where the boot ROM actually verifies the image
        // signature on next boot.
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

/// Build and initialize the panel + touch from the raw peripherals, then hand them
/// to the flow. Blocking (~370 ms of panel/touch reset) — `main` calls this *after*
/// the USB task is spawned, so the interrupt executor keeps enumerating while these
/// busy-waits run on the thread executor; enumeration is never delayed.
pub fn build(
    panel: PanelHw,
    touch: TouchHw,
    info: DeviceInfo,
    cells: Parked,
    rng: &'static RefCell<FidoRng>,
    wake_btn: Option<(Input<'static>, bool)>,
) -> Ui {
    let PanelHw {
        qspi,
        cs,
        rst,
        brightness,
    } = panel;
    let TouchHw {
        i2c,
        rst: mut tp_rst,
    } = touch;

    let mut damage_key_bytes = [0u8; 16];
    rsk_sdk::Rng::fill(&mut *rng.borrow_mut(), &mut damage_key_bytes);
    let damage_key = [
        u64::from_le_bytes(damage_key_bytes[..8].try_into().unwrap()),
        u64::from_le_bytes(damage_key_bytes[8..].try_into().unwrap()),
    ];

    // CO5300: the 240x320 scene mapped onto the 368x448 panel (X+16). Init is
    // fixed — the panel ships non-inverted RGB565, so no inversion/order knobs.
    let panel = Panel::new(qspi, cs, rst, damage_key, brightness);

    // Reset pulse (high → low → high): the CST820 holds the low phase 20 ms (its
    // BSP); the 50 ms high tail follows.
    tp_rst.set_high();
    block_for(Duration::from_millis(20));
    tp_rst.set_low();
    block_for(Duration::from_millis(20));
    tp_rst.set_high();
    block_for(Duration::from_millis(50));
    let mut touch = Touch { i2c };
    touch.init();

    let hooks = DisplayHooks {
        brightness,
        tp_rst,
        wake_btn,
    };
    Ui::new(panel, touch, hooks, info, cells)
}

/// The ambient status screen. `#[embassy_executor::task]` cannot be generic, so
/// this monomorphic wrapper is what the spawner takes; the loop itself is
/// [`rsk_display::status_loop`].
#[embassy_executor::task]
pub async fn status_task(ui: &'static RefCell<Ui>, cells: Parked) {
    rsk_display::status_loop(ui, cells).await;
}
