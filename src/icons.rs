// Copyright 2026, RenkuOS Contributors.
// SPDX-License-Identifier: MIT

//! Pure-Rust 4×4 supersampled anti-aliased icons for Mission Control (`+`, `−`,
//! `×`, empty-state desktop grid glyph), cached in `renku_kit`.

#![forbid(unsafe_code)]

use gpui::ImageSource;
use renku_kit::{AaCanvas, aa_cache_key, cached_aa_image};

const ICON_CACHE_TAG: u32 = 0x524D_4301;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum McIcon {
    Plus,
    Minus,
    Close,
    DesktopGrid,
}

pub fn mc_icon_image(icon: McIcon, size_px: u32, fg_rgb: u32) -> ImageSource {
    let sz = size_px.clamp(10, 64);
    let key = aa_cache_key(ICON_CACHE_TAG, &(icon, sz, fg_rgb));
    ImageSource::Render(cached_aa_image(key, move || draw_icon(icon, sz, fg_rgb)))
}

fn draw_rect_outline(c: &mut AaCanvas, x: f32, y: f32, w: f32, h: f32, stroke: f32, fg: u32) {
    let r = x + w;
    let b = y + h;
    c.stroke_line(x, y, r, y, stroke, fg);
    c.stroke_line(r, y, r, b, stroke, fg);
    c.stroke_line(r, b, x, b, stroke, fg);
    c.stroke_line(x, b, x, y, stroke, fg);
}

fn draw_icon(icon: McIcon, size_px: u32, fg: u32) -> AaCanvas {
    let mut c = AaCanvas::new(size_px, size_px, 0x000000, 0);
    let s = size_px as f32;
    let cx = s * 0.5;
    let cy = s * 0.5;
    match icon {
        McIcon::Plus => {
            let half = s * 0.28;
            let thick = (s * 0.11).clamp(1.4, 2.6);
            c.stroke_line(cx - half, cy, cx + half, cy, thick, fg);
            c.stroke_line(cx, cy - half, cx, cy + half, thick, fg);
        }
        McIcon::Minus => {
            let half = s * 0.28;
            let thick = (s * 0.12).clamp(1.4, 2.6);
            c.stroke_line(cx - half, cy, cx + half, cy, thick, fg);
        }
        McIcon::Close => {
            let half = s * 0.24;
            let thick = (s * 0.12).clamp(1.4, 2.4);
            c.stroke_line(cx - half, cy - half, cx + half, cy + half, thick, fg);
            c.stroke_line(cx + half, cy - half, cx - half, cy + half, thick, fg);
        }
        McIcon::DesktopGrid => {
            let pad = s * 0.15;
            let gap = s * 0.12;
            let tile = (s - pad * 2.0 - gap) * 0.5;
            let stroke = (s * 0.065).clamp(1.3, 2.2);
            for (gx, gy) in [
                (pad, pad),
                (pad + tile + gap, pad),
                (pad, pad + tile + gap),
                (pad + tile + gap, pad + tile + gap),
            ] {
                draw_rect_outline(&mut c, gx, gy, tile, tile, stroke, fg);
            }
        }
    }
    c
}
