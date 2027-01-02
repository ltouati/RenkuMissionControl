// Copyright 2026, RenkuOS Contributors.
// SPDX-License-Identifier: MIT

//! Pure non-overlapping Exposé layout solver and 2D spatial keyboard navigation.
//!
//! Partitions windows into balanced rows while preserving each window's exact
//! aspect ratio, keeping windows near their original desktop centroids, and
//! reserving breathing room below every card for its title pill.

#![forbid(unsafe_code)]

use keyframe::CanTween;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    pub fn right(&self) -> f32 {
        self.x + self.w
    }

    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }

    pub fn cx(&self) -> f32 {
        self.x + self.w * 0.5
    }

    pub fn cy(&self) -> f32 {
        self.y + self.h * 0.5
    }

    pub fn contains(&self, px: f32, py: f32) -> bool {
        px >= self.x && px <= self.right() && py >= self.y && py <= self.bottom()
    }

    pub fn intersects(&self, other: &Rect) -> bool {
        self.x < other.right()
            && self.right() > other.x
            && self.y < other.bottom()
            && self.bottom() > other.y
    }
}

impl CanTween for Rect {
    fn ease(from: Self, to: Self, time: impl keyframe::num_traits::Float) -> Self {
        let t = time.to_f32().unwrap_or(0.0);
        Self {
            x: from.x + (to.x - from.x) * t,
            y: from.y + (to.y - from.y) * t,
            w: from.w + (to.w - from.w) * t,
            h: from.h + (to.h - from.h) * t,
        }
    }
}

#[derive(Debug, Clone)]
pub struct WindowCardInput {
    pub token: i32,
    pub desktop_rect: Rect,
    pub preview_w: f32,
    pub preview_h: f32,
}

/// Scaled geometry for window title pills floating below Exposé cards so
/// 18pt–24pt HiDPI text (`font_scale` 1.5×–2.0×) has generous vertical
/// clearance with zero ascender/descender clipping.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PillMetrics {
    pub pill_h: f32,
    pub pill_gap: f32,
    pub pill_bottom_offset: f32,
    pub label_reserve_h: f32,
    pub icon_size: f32,
    pub pad_x: f32,
    pub content_gap: f32,
    pub overhang_x: f32,
    pub min_max_w: f32,
    pub max_max_w: f32,
}

/// Computes title-pill and label-reserve metrics for `font_scale`
/// (`1.0` at 12pt, `1.5` at 18pt, `2.0` at 24pt).
#[must_use]
pub fn scaled_pill_metrics(font_scale: f32) -> PillMetrics {
    let scale = if font_scale.is_finite() {
        font_scale.clamp(1.0, 2.5)
    } else {
        1.0
    };
    let delta = scale - 1.0;
    let pill_h = (24.0 + 28.0 * delta).round();
    let pill_gap = (8.0 + 4.0 * delta).round();
    let pill_bottom_offset = pill_h + pill_gap;
    let label_reserve_h = pill_bottom_offset + (2.0 + 4.0 * delta).round();
    let icon_size = (15.0 + 13.0 * delta).round();
    let pad_x = (10.0 * scale).round();
    let content_gap = (6.0 * scale).round();
    let overhang_x = (24.0 * scale).round();
    let min_max_w = (160.0 * scale).round();
    let max_max_w = (420.0 * scale).round();
    PillMetrics {
        pill_h,
        pill_gap,
        pill_bottom_offset,
        label_reserve_h,
        icon_size,
        pad_x,
        content_gap,
        overhang_x,
        min_max_w,
        max_max_w,
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ExposeConfig {
    pub pad_x: f32,
    pub pad_y: f32,
    pub gap_x: f32,
    pub gap_y: f32,
    pub label_reserve_h: f32,
    pub max_single_fraction: f32,
}

impl Default for ExposeConfig {
    fn default() -> Self {
        Self {
            pad_x: 56.0,
            pad_y: 32.0,
            gap_x: 32.0,
            gap_y: 28.0,
            label_reserve_h: 34.0,
            max_single_fraction: 0.72,
        }
    }
}

impl ExposeConfig {
    /// Returns an `ExposeConfig` whose `label_reserve_h` scales with
    /// `font_scale` so 18pt–24pt title pills never collide with lower rows.
    #[must_use]
    pub fn for_font_scale(font_scale: f32) -> Self {
        let pill = scaled_pill_metrics(font_scale);
        Self {
            label_reserve_h: pill.label_reserve_h,
            ..Self::default()
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ExposeSlot {
    pub token: i32,
    pub desktop_rect: Rect,
    pub slot_rect: Rect,
    pub scale: f32,
    pub row: usize,
    pub col: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NavDirection {
    Left,
    Right,
    Up,
    Down,
    Next,
    Prev,
}

/// Solves a non-overlapping, aspect-ratio-preserving Exposé grid for `windows`
/// inside `viewport`. Picks the row count that maximizes total displayed window
/// area while ordering windows by desktop `(y, x)` centroids for short morphs.
pub fn solve_expose_layout(
    windows: &[WindowCardInput],
    viewport: Rect,
    cfg: ExposeConfig,
) -> Vec<ExposeSlot> {
    if windows.is_empty() {
        return Vec::new();
    }

    let inner_w = (viewport.w - cfg.pad_x * 2.0).max(80.0);
    let inner_h = (viewport.h - cfg.pad_y * 2.0).max(80.0);
    let inner_x = viewport.x + cfg.pad_x;
    let inner_y = viewport.y + cfg.pad_y;

    // Sort initially by desktop vertical centroid so row partitioning keeps top
    // desktop windows in top Exposé rows and bottom windows in bottom rows.
    let mut order: Vec<usize> = (0..windows.len()).collect();
    order.sort_by(|&a, &b| {
        let ra = windows[a].desktop_rect;
        let rb = windows[b].desktop_rect;
        ra.cy()
            .total_cmp(&rb.cy())
            .then_with(|| ra.cx().total_cmp(&rb.cx()))
            .then_with(|| windows[a].token.cmp(&windows[b].token))
    });

    let n = order.len();
    let max_rows = n.min(5);
    let mut best_area = -1.0f32;
    let mut best_slots: Vec<ExposeSlot> = Vec::new();

    for num_rows in 1..=max_rows {
        let row_slot_h = ((inner_h - cfg.gap_y * (num_rows.saturating_sub(1) as f32))
            / (num_rows as f32))
            - cfg.label_reserve_h;
        if row_slot_h < 40.0 {
            continue;
        }

        // Balanced row counts: distribute extras evenly across rows.
        let base = n / num_rows;
        let rem = n % num_rows;
        let mut rows: Vec<Vec<usize>> = Vec::with_capacity(num_rows);
        let mut cursor = 0usize;
        for r in 0..num_rows {
            let count = base + usize::from(r < rem);
            let mut row_items: Vec<usize> = order[cursor..cursor + count].to_vec();
            // Within each row, sort left-to-right by desktop horizontal centroid.
            row_items.sort_by(|&a, &b| {
                windows[a]
                    .desktop_rect
                    .cx()
                    .total_cmp(&windows[b].desktop_rect.cx())
                    .then_with(|| windows[a].token.cmp(&windows[b].token))
            });
            rows.push(row_items);
            cursor += count;
        }

        let mut candidate_slots = Vec::with_capacity(n);
        let mut row_heights = Vec::with_capacity(num_rows);
        let mut row_widths = Vec::with_capacity(num_rows);
        let mut row_sizes: Vec<Vec<(usize, f32, f32, f32)>> = Vec::with_capacity(num_rows);
        let mut total_area = 0.0f32;

        let single_max_w = inner_w * cfg.max_single_fraction;
        let single_max_h = (inner_h - cfg.label_reserve_h) * cfg.max_single_fraction;

        for row in &rows {
            let cols = row.len();
            let avail_w = (inner_w - cfg.gap_x * (cols.saturating_sub(1) as f32)).max(40.0);
            let max_cell_w = if n == 1 {
                single_max_w
            } else {
                avail_w / (cols as f32)
            };
            let max_cell_h = if n == 1 { single_max_h } else { row_slot_h };

            // First fit each window into its proportional width share at row_slot_h,
            // preserving true aspect ratios and avoiding aggressive upscaling.
            let mut items = Vec::with_capacity(cols);
            let mut sum_w = 0.0f32;
            let mut max_h = 0.0f32;

            for &idx in row {
                let win = &windows[idx];
                let src_w = win.preview_w.max(1.0);
                let src_h = win.preview_h.max(1.0);
                let mut scale = (max_cell_w / src_w).min(max_cell_h / src_h);
                // Avoid blurry upscaling past 1.0x unless window is tiny.
                if src_w >= 240.0 && src_h >= 160.0 {
                    scale = scale.min(1.0);
                } else {
                    scale = scale.min(1.35);
                }
                let w = (src_w * scale).max(40.0).min(max_cell_w);
                let h = (src_h * scale).max(40.0).min(max_cell_h);
                // Re-enforce exact aspect ratio when clamped on one edge.
                let final_scale = (w / src_w).min(h / src_h);
                let fw = (src_w * final_scale).max(40.0);
                let fh = (src_h * final_scale).max(40.0);
                sum_w += fw;
                max_h = max_h.max(fh);
                items.push((idx, fw, fh, final_scale));
            }

            // If sum of widths overflows avail_w due to min clamps, uniformly scale row down.
            if sum_w > avail_w && sum_w > 1.0 {
                let shrink = avail_w / sum_w;
                sum_w = 0.0;
                max_h = 0.0;
                for item in &mut items {
                    item.1 *= shrink;
                    item.2 *= shrink;
                    item.3 *= shrink;
                    sum_w += item.1;
                    max_h = max_h.max(item.2);
                }
            }

            for item in &items {
                total_area += item.1 * item.2;
            }
            row_widths.push(sum_w + cfg.gap_x * (cols.saturating_sub(1) as f32));
            row_heights.push(max_h + cfg.label_reserve_h);
            row_sizes.push(items);
        }

        let total_h: f32 =
            row_heights.iter().sum::<f32>() + cfg.gap_y * (num_rows.saturating_sub(1) as f32);
        let mut y_cursor = inner_y + ((inner_h - total_h).max(0.0)) * 0.5;

        for (r, items) in row_sizes.into_iter().enumerate() {
            let row_w = row_widths[r];
            let row_h_without_label = row_heights[r] - cfg.label_reserve_h;
            let mut x_cursor = inner_x + ((inner_w - row_w).max(0.0)) * 0.5;

            for (c, (idx, fw, fh, scale)) in items.into_iter().enumerate() {
                // Align cards along vertical center of their row.
                let card_y = y_cursor + (row_h_without_label - fh) * 0.5;
                candidate_slots.push(ExposeSlot {
                    token: windows[idx].token,
                    desktop_rect: windows[idx].desktop_rect,
                    slot_rect: Rect::new(x_cursor.round(), card_y.round(), fw.round(), fh.round()),
                    scale,
                    row: r,
                    col: c,
                });
                x_cursor += fw + cfg.gap_x;
            }
            y_cursor += row_heights[r] + cfg.gap_y;
        }

        if total_area > best_area {
            best_area = total_area;
            best_slots = candidate_slots;
        }
    }

    best_slots
}

/// 2D spatial keyboard navigation over Exposé slots (`Left`/`Right`/`Up`/`Down`,
/// plus linear `Next`/`Prev` wrap-around for `Tab`/`Shift+Tab`).
pub fn navigate_slots(
    slots: &[ExposeSlot],
    current: Option<usize>,
    dir: NavDirection,
) -> Option<usize> {
    if slots.is_empty() {
        return None;
    }
    let Some(cur_idx) = current.filter(|&i| i < slots.len()) else {
        return Some(0);
    };

    match dir {
        NavDirection::Next => return Some((cur_idx + 1) % slots.len()),
        NavDirection::Prev => return Some((cur_idx + slots.len() - 1) % slots.len()),
        _ => {}
    }

    let cur = slots[cur_idx].slot_rect;
    let mut best: Option<(usize, f32)> = None;

    for (i, slot) in slots.iter().enumerate() {
        if i == cur_idx {
            continue;
        }
        let r = slot.slot_rect;
        let dx = r.cx() - cur.cx();
        let dy = r.cy() - cur.cy();
        let (primary, secondary) = match dir {
            NavDirection::Right if dx > 4.0 => (dx, dy.abs()),
            NavDirection::Left if dx < -4.0 => (-dx, dy.abs()),
            NavDirection::Down if dy > 4.0 => (dy, dx.abs()),
            NavDirection::Up if dy < -4.0 => (-dy, dx.abs()),
            _ => continue,
        };
        // Prefer candidates closely aligned along the orthogonal axis.
        let score = primary + secondary * 2.2;
        if best.is_none_or(|(_, best_score)| score < best_score) {
            best = Some((i, score));
        }
    }

    best.map(|(idx, _)| idx).or(Some(cur_idx))
}

/// Computes an aspect-preserving Quick-Zoom peek rectangle centered inside
/// `viewport` (below the workspace strip and above the bottom hint pill) so
/// pressing `Space` zooms a window card up to ~84% of the viewport for clear
/// inspection without overlapping the workspace strip or footer hint.
#[must_use]
pub fn solve_quick_zoom_rect(preview_w: f32, preview_h: f32, viewport: Rect) -> Rect {
    let vp_w = if viewport.w.is_finite() {
        viewport.w.max(120.0)
    } else {
        1280.0
    };
    let vp_h = if viewport.h.is_finite() {
        viewport.h.max(120.0)
    } else {
        720.0
    };
    let vp_x = if viewport.x.is_finite() { viewport.x } else { 0.0 };
    let vp_y = if viewport.y.is_finite() { viewport.y } else { 0.0 };

    let pad_x = 32.0f32.min(vp_w * 0.08);
    let pad_y = 28.0f32.min(vp_h * 0.08);
    let max_w = ((vp_w - pad_x * 2.0).max(80.0)).min(vp_w * 0.86);
    let max_h = ((vp_h - pad_y * 2.0 - 32.0).max(80.0)).min(vp_h * 0.84);

    let (src_w, src_h) = if preview_w.is_finite()
        && preview_h.is_finite()
        && preview_w > 1.0
        && preview_h > 1.0
    {
        (preview_w, preview_h)
    } else {
        (16.0, 10.0)
    };

    let scale = (max_w / src_w).min(max_h / src_h);
    let w = (src_w * scale).clamp(80.0, max_w).round();
    let h = (src_h * scale).clamp(60.0, max_h).round();
    let x = (vp_x + (vp_w - w) * 0.5).round();
    let y = (vp_y + (vp_h - 24.0 - h).max(0.0) * 0.5).round();
    Rect::new(x, y, w, h)
}

/// Returns slot indices sorted back-to-front matching the desktop stacking
/// order (`desktop_front_to_back_tokens`, index 0 = frontmost), optionally
/// lifting `top_token` (e.g. hovered, dragged, or exiting-to-focus window) so
/// it paints last on top of all siblings.
pub fn sort_slots_for_paint(
    slots: &[ExposeSlot],
    desktop_front_to_back_tokens: &[i32],
    top_token: Option<i32>,
) -> Vec<usize> {
    let mut order: Vec<usize> = (0..slots.len()).collect();
    order.sort_by_key(|&idx| {
        let token = slots[idx].token;
        if top_token == Some(token) {
            // Paint last (frontmost on screen)
            return (1u8, 0usize, idx);
        }
        // Higher index in front-to-back list = further back on desktop -> paint earlier.
        let z_from_front = desktop_front_to_back_tokens
            .iter()
            .position(|&t| t == token)
            .unwrap_or(desktop_front_to_back_tokens.len());
        (0u8, usize::MAX - z_from_front, idx)
    });
    order
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk(token: i32, x: f32, y: f32, w: f32, h: f32) -> WindowCardInput {
        WindowCardInput {
            token,
            desktop_rect: Rect::new(x, y, w, h),
            preview_w: w,
            preview_h: h,
        }
    }

    #[test]
    fn empty_input_returns_empty_slots() {
        let slots = solve_expose_layout(
            &[],
            Rect::new(0.0, 112.0, 1920.0, 968.0),
            ExposeConfig::default(),
        );
        assert!(slots.is_empty());
    }

    #[test]
    fn single_window_is_centered_aspect_preserved_and_within_bounds() {
        let vp = Rect::new(0.0, 112.0, 1920.0, 968.0);
        let cfg = ExposeConfig::default();
        let slots = solve_expose_layout(&[mk(1, 100.0, 120.0, 1200.0, 800.0)], vp, cfg);
        assert_eq!(slots.len(), 1);
        let s = &slots[0];
        assert_eq!(s.token, 1);
        let ratio = s.slot_rect.w / s.slot_rect.h;
        assert!((ratio - 1.5).abs() < 0.02, "ratio={ratio}");
        assert!((s.slot_rect.cx() - vp.cx()).abs() < 2.0);
        assert!(s.slot_rect.y >= vp.y + cfg.pad_y - 0.5);
        assert!(s.slot_rect.bottom() + cfg.label_reserve_h <= vp.bottom() - cfg.pad_y + 0.5);
    }

    #[test]
    fn four_windows_form_non_overlapping_two_by_two_grid_preserving_spatial_order() {
        let vp = Rect::new(0.0, 112.0, 2048.0, 1168.0);
        let cfg = ExposeConfig::default();
        let inputs = vec![
            mk(10, 900.0, 600.0, 800.0, 500.0), // bottom-right
            mk(11, 80.0, 90.0, 720.0, 480.0),   // top-left
            mk(12, 950.0, 100.0, 760.0, 500.0), // top-right
            mk(13, 120.0, 620.0, 740.0, 460.0), // bottom-left
        ];
        let slots = solve_expose_layout(&inputs, vp, cfg);
        assert_eq!(slots.len(), 4);

        for i in 0..slots.len() {
            let a = Rect::new(
                slots[i].slot_rect.x,
                slots[i].slot_rect.y,
                slots[i].slot_rect.w,
                slots[i].slot_rect.h + cfg.label_reserve_h,
            );
            assert!(a.x >= vp.x + cfg.pad_x - 1.0);
            assert!(a.y >= vp.y + cfg.pad_y - 1.0);
            assert!(a.right() <= vp.right() - cfg.pad_x + 1.0);
            assert!(a.bottom() <= vp.bottom() - cfg.pad_y + 1.0);
            for (j, other) in slots.iter().enumerate().skip(i + 1) {
                let b = Rect::new(
                    other.slot_rect.x,
                    other.slot_rect.y,
                    other.slot_rect.w,
                    other.slot_rect.h + cfg.label_reserve_h,
                );
                assert!(!a.intersects(&b), "slots {i} and {j} overlap: {a:?} vs {b:?}");
            }
        }

        let find = |tok: i32| slots.iter().find(|s| s.token == tok).unwrap().slot_rect;
        assert!(find(11).cx() < find(12).cx());
        assert!(find(11).cy() < find(13).cy());
        assert!(find(13).cx() < find(10).cx());
    }

    #[test]
    fn twelve_windows_with_extreme_aspect_ratios_never_overlap_or_collapse() {
        let vp = Rect::new(0.0, 112.0, 1440.0, 788.0);
        let cfg = ExposeConfig::default();
        let mut inputs = Vec::new();
        for i in 0..12 {
            let (w, h) = match i % 3 {
                0 => (1200.0, 320.0),
                1 => (320.0, 900.0),
                _ => (800.0, 600.0),
            };
            inputs.push(mk(i + 1, (i as f32) * 40.0, (i as f32) * 25.0, w, h));
        }
        let slots = solve_expose_layout(&inputs, vp, cfg);
        assert_eq!(slots.len(), 12);
        for (i, s) in slots.iter().enumerate() {
            assert!(s.slot_rect.w >= 40.0 && s.slot_rect.h >= 40.0);
            for o in slots.iter().skip(i + 1) {
                assert!(!s.slot_rect.intersects(&o.slot_rect));
            }
        }
    }

    #[test]
    fn spatial_keyboard_navigation_moves_across_grid() {
        let vp = Rect::new(0.0, 112.0, 1920.0, 968.0);
        let inputs = vec![
            mk(1, 50.0, 50.0, 600.0, 400.0),
            mk(2, 900.0, 50.0, 600.0, 400.0),
            mk(3, 50.0, 600.0, 600.0, 400.0),
            mk(4, 900.0, 600.0, 600.0, 400.0),
        ];
        let slots = solve_expose_layout(&inputs, vp, ExposeConfig::default());
        let tl = slots.iter().position(|s| s.token == 1).unwrap();
        let tr = slots.iter().position(|s| s.token == 2).unwrap();
        let bl = slots.iter().position(|s| s.token == 3).unwrap();
        let br = slots.iter().position(|s| s.token == 4).unwrap();

        assert_eq!(navigate_slots(&slots, Some(tl), NavDirection::Right), Some(tr));
        assert_eq!(navigate_slots(&slots, Some(tl), NavDirection::Down), Some(bl));
        assert_eq!(navigate_slots(&slots, Some(br), NavDirection::Up), Some(tr));
        assert_eq!(navigate_slots(&slots, Some(br), NavDirection::Left), Some(bl));
        assert_eq!(navigate_slots(&slots, None, NavDirection::Next), Some(0));
    }

    #[test]
    fn sort_slots_for_paint_preserves_back_to_front_desktop_z_order_and_lifts_top_token() {
        let vp = Rect::new(0.0, 112.0, 1920.0, 968.0);
        // Desktop front-to-back order: 30 (frontmost), 10 (middle), 20 (bottommost)
        let inputs = vec![
            mk(30, 800.0, 400.0, 600.0, 400.0),
            mk(10, 50.0, 50.0, 600.0, 400.0),
            mk(20, 400.0, 200.0, 600.0, 400.0),
        ];
        let slots = solve_expose_layout(&inputs, vp, ExposeConfig::default());
        let front_to_back = [30, 10, 20];

        let order = sort_slots_for_paint(&slots, &front_to_back, None);
        let tokens: Vec<i32> = order.iter().map(|&i| slots[i].token).collect();
        assert_eq!(tokens, vec![20, 10, 30]);

        // Focusing / hovering token 20 lifts it above all siblings (painted last).
        let lifted = sort_slots_for_paint(&slots, &front_to_back, Some(20));
        let lifted_tokens: Vec<i32> = lifted.iter().map(|&i| slots[i].token).collect();
        assert_eq!(lifted_tokens, vec![10, 30, 20]);
    }

    #[test]
    fn solve_quick_zoom_rect_centers_preserves_aspect_and_guards_invalid_inputs() {
        let vp = Rect::new(0.0, 112.0, 1920.0, 932.0);
        let r = solve_quick_zoom_rect(1200.0, 800.0, vp);
        assert!(r.x >= vp.x && r.y >= vp.y);
        assert!(r.right() <= vp.right() && r.bottom() <= vp.bottom());
        assert!(r.w > 900.0 && r.h > 600.0, "zoomed card should fill ~84% viewport: {r:?}");
        let aspect = r.w / r.h;
        assert!((aspect - 1.5).abs() < 0.03, "aspect must stay ~1.5, got {aspect}");

        // Portrait window stays tall & centered without overflowing vertically
        let port = solve_quick_zoom_rect(400.0, 900.0, vp);
        assert!(port.bottom() <= vp.bottom());
        assert!(port.h > port.w);

        // Non-finite / zero dims fall back cleanly to valid finite rect
        let safe = solve_quick_zoom_rect(f32::NAN, 0.0, vp);
        assert!(safe.w.is_finite() && safe.h.is_finite() && safe.w >= 80.0 && safe.h >= 60.0);
    }

    #[test]
    fn scaled_pill_metrics_and_expose_config_prevent_18pt_and_24pt_clipping() {
        // Baseline 12pt (1.0x) matches historical defaults exactly.
        let m1 = scaled_pill_metrics(1.0);
        assert_eq!(m1.pill_h, 24.0);
        assert_eq!(m1.pill_bottom_offset, 32.0);
        assert_eq!(m1.label_reserve_h, 34.0);
        assert_eq!(ExposeConfig::for_font_scale(1.0), ExposeConfig::default());

        // 18pt (1.5x) gives generous vertical clearance above 18px font + descenders.
        let m15 = scaled_pill_metrics(1.5);
        assert!(m15.pill_h >= 36.0, "18pt pill height too tight: {}", m15.pill_h);
        assert!(m15.pill_bottom_offset > m15.pill_h);
        assert!(
            m15.label_reserve_h > m15.pill_bottom_offset,
            "reserve {} must exceed bottom offset {}",
            m15.label_reserve_h,
            m15.pill_bottom_offset
        );

        // 24pt (2.0x) scales further monotonically and guards NaN/sub-1.0 inputs.
        let m2 = scaled_pill_metrics(2.0);
        assert!(m2.pill_h >= 48.0 && m2.label_reserve_h > m15.label_reserve_h);
        assert_eq!(scaled_pill_metrics(f32::NAN), m1);
        assert_eq!(scaled_pill_metrics(0.5), m1);

        // Multi-row layout at 18pt reserves the full scaled pill height with zero overlap.
        let vp = Rect::new(0.0, 150.0, 1920.0, 876.0);
        let cfg18 = ExposeConfig::for_font_scale(1.5);
        let inputs = vec![
            mk(1, 50.0, 50.0, 800.0, 500.0),
            mk(2, 950.0, 50.0, 800.0, 500.0),
            mk(3, 50.0, 550.0, 800.0, 500.0),
            mk(4, 950.0, 550.0, 800.0, 500.0),
        ];
        let slots = solve_expose_layout(&inputs, vp, cfg18);
        assert_eq!(slots.len(), 4);
        for (i, s) in slots.iter().enumerate() {
            let a = Rect::new(
                s.slot_rect.x,
                s.slot_rect.y,
                s.slot_rect.w,
                s.slot_rect.h + cfg18.label_reserve_h,
            );
            assert!(a.bottom() <= vp.bottom() - cfg18.pad_y + 1.0);
            for o in slots.iter().skip(i + 1) {
                let b = Rect::new(
                    o.slot_rect.x,
                    o.slot_rect.y,
                    o.slot_rect.w,
                    o.slot_rect.h + cfg18.label_reserve_h,
                );
                assert!(!a.intersects(&b), "18pt slots with pills must not overlap: {a:?} vs {b:?}");
            }
        }
    }
}
