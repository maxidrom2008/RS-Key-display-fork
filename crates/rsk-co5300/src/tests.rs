// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 RS-Key contributors

use super::*;

#[test]
fn window_params_full_scene() {
    // The 240×320 scene rect the UI draws today, at the origin.
    let (caset, raset) = window_params(0, 0, 240, 320);
    // X: 0 + 16 = 16 (0x0010), end 0 + 240 + 16 - 1 = 255 (0x00FF).
    assert_eq!(caset, [0x00, 0x10, 0x00, 0xFF]);
    // Y: 0, end 319 (0x013F) — no Y offset.
    assert_eq!(raset, [0x00, 0x00, 0x01, 0x3F]);
}

#[test]
fn window_params_offset_rect() {
    let (caset, raset) = window_params(16, 32, 100, 50);
    // X: 16 + 16 = 32 (0x0020), end 16 + 100 + 16 - 1 = 131 (0x0083).
    assert_eq!(caset, [0x00, 0x20, 0x00, 0x83]);
    // Y: 32 (0x0020), end 32 + 50 - 1 = 81 (0x0051).
    assert_eq!(raset, [0x00, 0x20, 0x00, 0x51]);
}

#[test]
fn window_params_full_panel() {
    let (caset, raset) = window_params(0, 0, PANEL_W, PANEL_H);
    // X: 16, end 368 + 16 - 1 = 383 (0x017F).
    assert_eq!(caset, [0x00, 0x10, 0x01, 0x7F]);
    // Y: 0, end 447 (0x01BF).
    assert_eq!(raset, [0x00, 0x00, 0x01, 0xBF]);
}

#[test]
fn pack_nibbles_known_vectors() {
    // 0x02: only bit 1 set → it lands in the last word's bit 28 (0x10 << 24).
    assert_eq!(pack_nibbles(0x02), [0, 0, 0, 0x1000_0000]);
    // 0x80: only bit 7 set → it lands in the first word's bit 28.
    assert_eq!(pack_nibbles(0x80), [0x1000_0000, 0, 0, 0]);
    // 0xFF: every pair is 0b11 → every word is 0x11 << 24.
    assert_eq!(pack_nibbles(0xFF), [0x1100_0000; 4],);
}

#[test]
fn pack_nibbles_is_msb_pair_first() {
    // The wire order must put the most-significant bit pair out first: the
    // first word pushed carries bits 6/7, the last word the bits 0/1.
    let words = pack_nibbles(0x01);
    assert_eq!(words[0], 0, "bits 6/7 of 0x01 are zero");
    assert_eq!(words[3], 0x0100_0000, "bit 0 of 0x01 rides the last word");
}

#[test]
fn pack_nibbles_round_trips() {
    // Decode the way the state machine consumes the words: word k carries
    // bit 2i in bit 24 and bit 2i+1 in bit 28, with i = 3 - k.
    for val in 0u8..=255 {
        let words = pack_nibbles(val);
        let mut decoded = 0u8;
        for (k, &w) in words.iter().enumerate() {
            let i = 3 - k;
            let bit1 = ((w >> 24) & 1) as u8;
            let bit2 = ((w >> 28) & 1) as u8;
            decoded |= bit1 << (2 * i);
            decoded |= bit2 << (2 * i + 1);
        }
        assert_eq!(decoded, val, "round-trip failed for {val:#04x}");
    }
}

#[test]
fn reg_addr_triple_layout() {
    assert_eq!(reg_addr_triple(0x2A), [0x00, 0x2A, 0x00]);
    assert_eq!(reg_addr_triple(0x00), [0x00, 0x00, 0x00]);
}

#[test]
fn logical_edges_cover_the_entire_physical_panel_without_gaps() {
    assert_eq!(ui_edge_to_panel(0, UI_W, PANEL_W), 0);
    assert_eq!(ui_edge_to_panel(UI_W, UI_W, PANEL_W), PANEL_W);
    assert_eq!(ui_edge_to_panel(UI_H, UI_H, PANEL_H), PANEL_H);
    for edge in 0..UI_W {
        let start = ui_edge_to_panel(edge, UI_W, PANEL_W);
        let end = ui_edge_to_panel(edge + 1, UI_W, PANEL_W);
        assert!(
            start < end,
            "logical column {edge} must cover physical pixels"
        );
    }
    for edge in 0..UI_H {
        let start = ui_edge_to_panel(edge, UI_H, PANEL_H);
        let end = ui_edge_to_panel(edge + 1, UI_H, PANEL_H);
        assert!(start < end, "logical row {edge} must cover physical pixels");
    }
}

#[test]
fn native_touch_coordinates_map_to_logical_corners() {
    assert_eq!(touch_to_ui(0, 0), (0, 0));
    assert_eq!(touch_to_ui(PANEL_W - 1, PANEL_H - 1), (UI_W - 1, UI_H - 1));
    assert_eq!(touch_to_ui(PANEL_W, PANEL_H), (UI_W - 1, UI_H - 1));
    assert_eq!(touch_to_ui(184, 224), (120, 160));
}

#[test]
fn pixel_centre_sampling_is_clamped_and_fractional() {
    assert_eq!(sample_axis(0, UI_W, PANEL_W), (0, 0, 0));
    let (last_left, last_right, last_weight) = sample_axis(PANEL_W - 1, UI_W, PANEL_W);
    assert_eq!((last_left, last_right), (UI_W - 2, UI_W - 1));
    assert!(last_weight > 0);
    let (a, b, weight) = sample_axis(1, UI_W, PANEL_W);
    assert_eq!((a, b), (0, 1));
    assert!(weight > 0);
    assert!(weight < 255);
}

#[test]
fn bilinear_rgb565_preserves_endpoints_and_blends_midpoint() {
    assert_eq!(
        bilinear_rgb565(0xF800, 0x07E0, 0x001F, 0xFFFF, 0, 0),
        0xF800
    );
    assert_eq!(
        bilinear_rgb565(0xF800, 0x07E0, 0x001F, 0xFFFF, 255, 0),
        0x07E0
    );
    assert_eq!(
        bilinear_rgb565(0xF800, 0x07E0, 0x001F, 0xFFFF, 0, 255),
        0x001F
    );
    let mid = bilinear_rgb565(0xF800, 0x07E0, 0x001F, 0xFFFF, 128, 128);
    assert_ne!(mid, 0xF800);
    assert_ne!(mid, 0x07E0);
    assert_ne!(mid, 0x001F);
    assert_ne!(mid, 0xFFFF);
}
