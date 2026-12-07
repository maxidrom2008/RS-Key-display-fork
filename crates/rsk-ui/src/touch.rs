// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 RS-Key contributors

//! Parsing capacitive-touch reports into panel coordinates. The RP2350 AMOLED
//! unit uses the CST820 controller; FT3168 parsing remains available for other
//! boards. The firmware's display backend owns I2C reads and hands raw report
//! bytes here, so bit reconstruction and bounds checks stay independent of the
//! hardware driver.

use crate::{PANEL_H, PANEL_W, Point, Rect};

/// Finger-1 status nibble (CST328 register 0xD000, low 4 bits) meaning a finger
/// is down.
const FINGER_DOWN: u8 = 0x06;

/// Parse a CST328 report block read starting at register 0xD000, returning the
/// first active finger's coordinate or `None` (no finger down, or a short block).
///
/// Byte layout returned by the controller from 0xD000: `[0]` finger-1 status,
/// `[1]` X high 8 bits, `[2]` Y high 8 bits, `[3]` X low 4 bits (upper nibble) |
/// Y low 4 bits (lower nibble). Both axes are 12-bit. The controller is configured
/// at the panel resolution and reports the panel's own axes, so `display.rs` hands
/// this straight on — there is no rotation or flip step anywhere.
pub fn parse_cst328(report: &[u8]) -> Option<Point> {
    if report.len() < 4 || report[0] & 0x0F != FINGER_DOWN {
        return None;
    }
    let x = ((report[1] as u16) << 4) | ((report[3] as u16) >> 4);
    let y = ((report[2] as u16) << 4) | ((report[3] as u16) & 0x0F);
    Some(Point::new(x, y))
}

/// Finger-event nibble of a CST3530 report (`[8]` high 4 bits) for a lift: the
/// frame that ends a touch still carries the last coordinate, so a lift sample
/// must not be read as a tap.
const CST3530_LIFT: u8 = 0x00;

/// Parse a CST3530 report block read starting at register `0xD0070000` — the touch
/// controller Waveshare put on the **V2** revision of the reference board (the V1
/// carries a CST328). Returns the first finger's coordinate, or `None`.
///
/// Byte layout as read (nine bytes, no register prefix): `[3]` low nibble is the
/// number of points, `[4]` X low 8 bits, `[5]` Y low 8 bits, `[6]` strength,
/// `[7]` X high 4 bits in the low nibble | Y high 4 bits in the high nibble,
/// `[8]` finger id in the low nibble | finger event in the high nibble (1 press,
/// 2 hold, 0 lift). Both axes are 12-bit and already in the panel's own axes — as
/// with the CST328, no rotation or flip step follows.
pub fn parse_cst3530(report: &[u8]) -> Option<Point> {
    if report.len() < 9 || report[3] & 0x0F == 0 || report[8] & 0xF0 == CST3530_LIFT {
        return None;
    }
    let x = (report[4] as u16) | (((report[7] & 0x0F) as u16) << 8);
    let y = (report[5] as u16) | (((report[7] & 0xF0) as u16) << 4);
    Some(Point::new(x, y))
}

/// Parse the six-byte CST820 report read starting at register 0x01.
///
/// Waveshare's RP2350-Touch-AMOLED-1.8 driver reads bytes
/// `[gesture, point-count, X-high, X-low, Y-high, Y-low]`. Each axis is
/// 12-bit; the upper nibble of each high byte is controller metadata. The
/// touch controller reports a 360x440 coordinate space on the observed unit,
/// which is checked before coordinates reach the UI hit-testing path.
pub fn parse_cst820(report: &[u8], touch_width: u16, touch_height: u16) -> Option<Point> {
    if report.len() < 6 || report[1] & 0x0F == 0 || touch_width == 0 || touch_height == 0 {
        return None;
    }

    // CST8xx encodes the contact event in XPOS_H[7:6]. A lift report still
    // carries the last coordinates and may still have a non-zero point count;
    // treating it as a press breaks the shared TouchPad release/debounce logic.
    const EVENT_SHIFT: u8 = 6;
    const EVENT_PRESS_DOWN: u8 = 0;
    const EVENT_CONTACT: u8 = 2;
    let event = report[2] >> EVENT_SHIFT;
    if event != EVENT_PRESS_DOWN && event != EVENT_CONTACT {
        return None;
    }

    let x = (u16::from(report[2] & 0x0F) << 8) | u16::from(report[3]);
    let y = (u16::from(report[4] & 0x0F) << 8) | u16::from(report[5]);
    if x >= touch_width || y >= touch_height {
        return None;
    }
    Some(Point::new(x, y))
}

/// Parse the five-byte FT3168 report read starting at register 0x02:
/// finger count, X high, X low, Y high, Y low. Coordinates are 12-bit, with
/// the upper nibble of each high byte reserved for controller metadata.
///
/// `panel_width` and `panel_height` are the physical panel dimensions. A point
/// outside those bounds is rejected here, before it can be transformed into the
/// UI's logical coordinate space and used for security-sensitive hit testing.
pub fn parse_ft3168(report: &[u8], panel_width: u16, panel_height: u16) -> Option<Point> {
    if report.len() < 5 || report[0] & 0x0F == 0 || panel_width == 0 || panel_height == 0 {
        return None;
    }
    let x = (u16::from(report[1] & 0x0F) << 8) | u16::from(report[2]);
    let y = (u16::from(report[3] & 0x0F) << 8) | u16::from(report[4]);
    if x >= panel_width || y >= panel_height {
        return None;
    }
    Some(Point::new(x, y))
}

/// Map CST820's 360x440 full-glass coordinates to the shared 240x320 UI.
///
/// The AMOLED renderer occupies physical x=16..352 (exclusive) and y=0..448
/// on the 368x448 panel. Touch samples are first mapped endpoint-to-endpoint
/// onto the physical glass; samples in the two black side margins are rejected
/// rather than activating controls that are not drawn beneath them. The 7:5
/// inverse then matches the renderer's nearest-neighbour pixel replication.
pub fn map_cst820_to_ui(point: Point) -> Option<Point> {
    const TOUCH_MIN_X: u32 = 2;
    const TOUCH_MAX_X: u32 = 359;
    const TOUCH_MIN_Y: u32 = 1;
    const TOUCH_MAX_Y: u32 = 439;
    const PANEL_MAX_X: u32 = 367;
    const PANEL_MAX_Y: u32 = 447;

    let raw_x = u32::from(point.x);
    let raw_y = u32::from(point.y);
    if !(TOUCH_MIN_X..=TOUCH_MAX_X).contains(&raw_x)
        || !(TOUCH_MIN_Y..=TOUCH_MAX_Y).contains(&raw_y)
    {
        return None;
    }

    // Calibrate both axes against the corner samples observed on the physical
    // unit. Stretch the measured sensor rectangle over the full glass before
    // applying the centred 336x448 content transform.
    let physical_x = ((raw_x - TOUCH_MIN_X) * PANEL_MAX_X + (TOUCH_MAX_X - TOUCH_MIN_X) / 2)
        / (TOUCH_MAX_X - TOUCH_MIN_X);
    let physical_y = ((raw_y - TOUCH_MIN_Y) * PANEL_MAX_Y + (TOUCH_MAX_Y - TOUCH_MIN_Y) / 2)
        / (TOUCH_MAX_Y - TOUCH_MIN_Y);

    let physical = Point::new(
        u16::try_from(physical_x).ok()?,
        u16::try_from(physical_y).ok()?,
    );
    map_rp2350_amoled_to_ui(physical)
}

/// Convert a physical pixel on the 368x448 AMOLED glass into the shared
/// 240x320 logical UI coordinate space. Pixels in the 16-pixel side margins
/// are outside the rendered content and are rejected.
pub fn map_rp2350_amoled_to_ui(point: Point) -> Option<Point> {
    const CONTENT_LEFT: u16 = 16;
    const CONTENT_RIGHT: u16 = 351;
    const PHYSICAL_HEIGHT: u16 = 448;

    if !(CONTENT_LEFT..=CONTENT_RIGHT).contains(&point.x) || point.y >= PHYSICAL_HEIGHT {
        return None;
    }

    let logical_x = (u32::from(point.x - CONTENT_LEFT) * 5 / 7) as u16;
    let logical_y = (u32::from(point.y) * 5 / 7) as u16;
    if logical_x >= PANEL_W || logical_y >= PANEL_H {
        return None;
    }
    Some(Point::new(logical_x, logical_y))
}

/// Map a logical 240x320 UI rectangle to the physical AMOLED rectangle used
/// by the planned 336x448 centred rendering area. This is a renderer helper;
/// touch calibration remains a separate hardware validation step.
pub fn map_ui_rect_to_rp2350_amoled(rect: Rect) -> Option<Rect> {
    const X_OFFSET: u32 = 16;
    const SCALE_NUMERATOR: u32 = 7;
    const SCALE_DENOMINATOR: u32 = 5;
    const PHYSICAL_WIDTH: u32 = 368;
    const PHYSICAL_HEIGHT: u32 = 448;

    if rect.w == 0 || rect.h == 0 {
        return None;
    }

    let x0 = u32::from(rect.x);
    let y0 = u32::from(rect.y);
    let x1 = x0.checked_add(u32::from(rect.w))?;
    let y1 = y0.checked_add(u32::from(rect.h))?;
    if x1 > u32::from(PANEL_W) || y1 > u32::from(PANEL_H) {
        return None;
    }

    // ceil(a * 7 / 5) gives the first physical pixel whose inverse-mapped
    // logical coordinate is >= a.
    let scale_edge = |value: u32| -> Option<u32> {
        value
            .checked_mul(SCALE_NUMERATOR)?
            .checked_add(SCALE_DENOMINATOR - 1)
            .map(|v| v / SCALE_DENOMINATOR)
    };

    let px0 = X_OFFSET.checked_add(scale_edge(x0)?)?;
    let px1 = X_OFFSET.checked_add(scale_edge(x1)?)?;
    let py0 = scale_edge(y0)?;
    let py1 = scale_edge(y1)?;
    if px1 > PHYSICAL_WIDTH || py1 > PHYSICAL_HEIGHT || px0 >= px1 || py0 >= py1 {
        return None;
    }

    Some(Rect::new(
        u16::try_from(px0).ok()?,
        u16::try_from(py0).ok()?,
        u16::try_from(px1 - px0).ok()?,
        u16::try_from(py1 - py0).ok()?,
    ))
}

#[cfg(test)]
#[path = "touch_tests.rs"]
mod tests;
