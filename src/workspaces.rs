// Copyright 2026, RenkuOS Contributors.
// SPDX-License-Identifier: MIT

//! Top workspace strip 2D grid layout supporting RenkuOS's arbitrary
//! `columns × rows` workspace matrix (up to 32 workspaces), 16:9 thumbnail
//! geometry, miniature window mapping, and 2D drag-and-drop hit testing.

#![forbid(unsafe_code)]

use crate::expose_layout::Rect;

pub const MAX_WORKSPACES: usize = 32;
pub const WORKSPACE_STRIP_HEIGHT: f32 = 118.0;
const BASE_THUMB_W: f32 = 142.0;
const BASE_THUMB_H: f32 = 80.0;
const ADD_BTN_SIZE: f32 = 28.0;
const SIDE_MARGIN: f32 = 16.0;
/// Space reserved on the right side of the top bar for the frosted `Cols × Rows`
/// matrix control at 1.0× font scale so thumbnails never collide with it.
pub const GRID_CONTROLS_RESERVE_W: f32 = 196.0;

/// Scaled geometry for the frosted `Columns − N +` / `Rows − M +` grid stepper
/// panel on the right edge of the top workspace strip.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GridControlsMetrics {
    pub panel_w: f32,
    pub panel_h: f32,
    pub reserve_w: f32,
    pub btn_size: f32,
    pub icon_size: f32,
    pub counter_w: f32,
    pub pad_x: f32,
    pub pad_y: f32,
    pub row_gap: f32,
    pub btn_gap: f32,
    pub label_gap: f32,
}

/// Computes font-scaled metrics for the grid stepper panel so localized labels
/// such as `"Colonnes"` / `"Spalten"` / `"Columnas"` fit cleanly at 18pt–24pt.
#[must_use]
pub fn scaled_grid_controls_metrics(font_scale: f32) -> GridControlsMetrics {
    let scale = if font_scale.is_finite() {
        font_scale.clamp(1.0, 2.5)
    } else {
        1.0
    };
    let panel_w = (174.0 * scale).round();
    let btn_size = (22.0 * scale).round();
    let icon_size = (11.0 * scale).round();
    let counter_w = (22.0 * scale).round();
    let pad_x = (10.0 * scale).round();
    let pad_y = (8.0 * scale).round();
    let row_gap = (6.0 * scale).round();
    let btn_gap = (4.0 * scale).round();
    let label_gap = (8.0 * scale).round();
    let panel_h = (2.0 * btn_size + row_gap + 2.0 * pad_y).max((66.0 * scale).round());
    let reserve_w = panel_w + (22.0 * scale).round();
    GridControlsMetrics {
        panel_w,
        panel_h,
        reserve_w,
        btn_size,
        icon_size,
        counter_w,
        pad_x,
        pad_y,
        row_gap,
        btn_gap,
        label_gap,
    }
}

/// Scaled geometry for the top workspace strip and single-row workspace labels
/// so long localized names (`"Arbeitsfläche 1"`, `"ワークスペース 1"`) never
/// clip at 18pt–24pt HiDPI font sizes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WorkspaceStripMetrics {
    pub strip_height: f32,
    pub base_thumb_w: f32,
    pub base_thumb_h: f32,
    pub label_h_single: f32,
    pub label_gap: f32,
    pub compact_thumb_w_threshold: f32,
    pub add_btn_size: f32,
    pub add_icon_size: f32,
    pub close_btn_size: f32,
    pub close_icon_size: f32,
}

#[must_use]
pub fn scaled_strip_metrics(font_scale: f32) -> WorkspaceStripMetrics {
    let scale = if font_scale.is_finite() {
        font_scale.clamp(1.0, 2.5)
    } else {
        1.0
    };
    let delta = scale - 1.0;
    let base_thumb_h = (BASE_THUMB_H * (1.0 + 0.25 * delta)).round();
    let base_thumb_w = if delta <= 0.001 {
        BASE_THUMB_W
    } else {
        (base_thumb_h * (16.0 / 9.0)).round()
    };
    let label_h_single = (22.0 + 28.0 * delta).round();
    let label_gap = (5.0 * scale).round();
    let compact_thumb_w_threshold = (102.0 * (1.0 + 0.35 * delta)).round();
    let add_btn_size = (ADD_BTN_SIZE + 16.0 * delta).round();
    let add_icon_size = (14.0 + 8.0 * delta).round();
    let close_btn_size = (16.0 + 6.0 * delta).round();
    let close_icon_size = (10.0 + 4.0 * delta).round();
    let grid_controls = scaled_grid_controls_metrics(scale);
    let strip_height = (base_thumb_h + label_h_single + (16.0 * scale).round())
        .max(WORKSPACE_STRIP_HEIGHT)
        .max(grid_controls.panel_h + 16.0);
    WorkspaceStripMetrics {
        strip_height,
        base_thumb_w,
        base_thumb_h,
        label_h_single,
        label_gap,
        compact_thumb_w_threshold,
        add_btn_size,
        add_icon_size,
        close_btn_size,
        close_icon_size,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorkspaceGrid {
    pub columns: usize,
    pub rows: usize,
}

impl WorkspaceGrid {
    pub fn new(columns: usize, rows: usize) -> Self {
        let mut cols = columns.clamp(1, MAX_WORKSPACES);
        let mut r = rows.clamp(1, MAX_WORKSPACES);
        if cols * r > MAX_WORKSPACES {
            r = (MAX_WORKSPACES / cols).max(1);
            cols = (MAX_WORKSPACES / r).max(1).min(cols);
        }
        Self {
            columns: cols,
            rows: r,
        }
    }

    pub fn parse(spec: &str) -> Option<Self> {
        let cleaned = spec.trim();
        let (c_str, r_str) = cleaned.split_once(['x', 'X', '×'])?;
        let cols: usize = c_str.trim().parse().ok()?;
        let rows: usize = r_str.trim().parse().ok()?;
        if cols == 0 || rows == 0 || cols > MAX_WORKSPACES || rows > MAX_WORKSPACES {
            return None;
        }
        if cols.checked_mul(rows)? > MAX_WORKSPACES {
            return None;
        }
        Some(Self {
            columns: cols,
            rows,
        })
    }

    pub fn total(self) -> usize {
        self.columns * self.rows
    }

    pub fn can_add_column(self) -> bool {
        (self.columns + 1).saturating_mul(self.rows) <= MAX_WORKSPACES
    }

    pub fn can_remove_column(self) -> bool {
        self.columns > 1
    }

    pub fn can_add_row(self) -> bool {
        self.columns.saturating_mul(self.rows + 1) <= MAX_WORKSPACES
    }

    pub fn can_remove_row(self) -> bool {
        self.rows > 1
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct MiniWindowRect {
    pub rect: Rect,
    pub is_active: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct WorkspaceTile {
    pub index: usize,
    pub col: usize,
    pub row: usize,
    pub rect: Rect,
    pub is_active: bool,
    pub can_remove: bool,
    pub mini_windows: Vec<MiniWindowRect>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct WorkspaceStripLayout {
    pub grid: WorkspaceGrid,
    pub strip_rect: Rect,
    pub tiles: Vec<WorkspaceTile>,
    pub add_button_rect: Option<Rect>,
    pub compact_labels: bool,
    /// Vertical space reserved below each tile for its single-row label
    /// (`0.0` when `compact_labels` is true, scaled by `font_scale` otherwise).
    pub label_h: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StripDropTarget {
    Workspace(usize),
    CreateWorkspace,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SwitchDirection {
    Left,
    Right,
    Up,
    Down,
}

impl SwitchDirection {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "left" | "prev" | "previous" => Some(Self::Left),
            "right" | "next" => Some(Self::Right),
            "up" => Some(Self::Up),
            "down" => Some(Self::Down),
            _ => None,
        }
    }

    pub fn dx(self) -> i32 {
        match self {
            Self::Left => -1,
            Self::Right => 1,
            Self::Up | Self::Down => 0,
        }
    }

    pub fn dy(self) -> i32 {
        match self {
            Self::Up => -1,
            Self::Down => 1,
            Self::Left | Self::Right => 0,
        }
    }

    pub fn from_delta(dx: i32, dy: i32) -> Option<Self> {
        if dx < 0 {
            Some(Self::Left)
        } else if dx > 0 {
            Some(Self::Right)
        } else if dy < 0 {
            Some(Self::Up)
        } else if dy > 0 {
            Some(Self::Down)
        } else {
            None
        }
    }
}

/// Computes the target workspace index when stepping from `current` in `dir`.
///
/// Horizontal `Left`/`Right` traverses workspaces linearly (`0..total`) so
/// `Ctrl+Left`/`Ctrl+Right` and horizontal trackpad swipes can reach every
/// Space even on RenkuOS's default `2×2` grid, returning `None` at the edges
/// to trigger a macOS-style elastic rubber-band bounce. Vertical `Up`/`Down`
/// moves across rows by `±grid.columns`.
pub fn step_workspace(
    grid: WorkspaceGrid,
    current: usize,
    dir: SwitchDirection,
) -> Option<usize> {
    let total = grid.total();
    if total == 0 || current >= total {
        return None;
    }
    match dir {
        SwitchDirection::Left => current.checked_sub(1),
        SwitchDirection::Right => {
            if current + 1 < total {
                Some(current + 1)
            } else {
                None
            }
        }
        SwitchDirection::Up => current.checked_sub(grid.columns),
        SwitchDirection::Down => {
            let next = current + grid.columns;
            if next < total { Some(next) } else { None }
        }
    }
}

/// Returns the unit slide direction `(dx, dy)` for animating a transition from
/// workspace `from` to workspace `to` on `grid`.
///
/// `+1.0` means the incoming workspace glides in from the right/bottom while
/// the outgoing workspace exits to the left/top (natural macOS Spaces motion).
pub fn slide_vector_for_transition(grid: WorkspaceGrid, from: usize, to: usize) -> (f32, f32) {
    if from == to || grid.columns == 0 {
        return (1.0, 0.0);
    }
    let from_col = from % grid.columns;
    let from_row = from / grid.columns;
    let to_col = to % grid.columns;
    let to_row = to / grid.columns;

    // Strictly vertical movement inside the same column slides vertically;
    // any horizontal or linear cross-row movement slides horizontally.
    if from_col == to_col && from_row != to_row {
        if to_row > from_row {
            (0.0, 1.0)
        } else {
            (0.0, -1.0)
        }
    } else if to > from {
        (1.0, 0.0)
    } else {
        (-1.0, 0.0)
    }
}

pub fn compute_workspace_strip(
    screen_w: f32,
    screen_h: f32,
    grid: WorkspaceGrid,
    active_workspace: usize,
    windows_per_workspace: &[Vec<(Rect, bool)>],
) -> WorkspaceStripLayout {
    compute_workspace_strip_for_scale(
        screen_w,
        screen_h,
        grid,
        active_workspace,
        windows_per_workspace,
        1.0,
    )
}

pub fn compute_workspace_strip_for_scale(
    screen_w: f32,
    screen_h: f32,
    grid: WorkspaceGrid,
    active_workspace: usize,
    windows_per_workspace: &[Vec<(Rect, bool)>],
    font_scale: f32,
) -> WorkspaceStripLayout {
    let grid = WorkspaceGrid::new(grid.columns, grid.rows);
    let cols = grid.columns;
    let rows = grid.rows;
    let total = grid.total();
    let show_add = grid.can_add_column();
    let strip_m = scaled_strip_metrics(font_scale);
    let controls_m = scaled_grid_controls_metrics(font_scale);
    let controls_reserve_w = controls_m.reserve_w;
    let add_btn_size = strip_m.add_btn_size;

    let safe_sw = if screen_w.is_finite() {
        screen_w.max(480.0)
    } else {
        1280.0
    };
    let safe_sh = if screen_h.is_finite() {
        screen_h.max(360.0)
    } else {
        800.0
    };

    // Compact labels when multi-row or dense single-row so text never clips.
    let desired_thumb_h: f32 = match rows {
        1 => strip_m.base_thumb_h,
        2 => 62.0,
        3 => 48.0,
        4 => 38.0,
        _ => 28.0,
    };
    let max_strip_h = (safe_sh * 0.40).max(strip_m.strip_height);
    let pad_y: f32 = if rows <= 4 { 10.0 } else { 6.0 };
    let mut row_gap: f32 = if rows == 1 {
        0.0
    } else if rows <= 4 {
        10.0
    } else if rows <= 8 {
        5.0
    } else {
        3.0
    };
    let label_h_single = strip_m.label_h_single;

    // Determine thumbnail height fitting vertically within max_strip_h.
    let max_h_per_row = if rows == 1 {
        strip_m.base_thumb_h
    } else {
        let avail_v =
            (max_strip_h - pad_y * 2.0 - row_gap * ((rows - 1) as f32)).max(rows as f32 * 8.0);
        (avail_v / (rows as f32)).min(desired_thumb_h)
    };

    let mut thumb_h = max_h_per_row.clamp(8.0, strip_m.base_thumb_h);
    let mut thumb_w = (thumb_h * (16.0 / 9.0)).clamp(16.0, strip_m.base_thumb_w);

    // Reserve symmetric margins so centered grid never collides with right controls.
    let mut col_gap: f32 = if cols <= 6 {
        16.0
    } else if cols <= 12 {
        8.0
    } else {
        4.0
    };
    let add_space = if show_add { col_gap + add_btn_size } else { 0.0 };
    let usable_w = (safe_sw - SIDE_MARGIN * 2.0 - controls_reserve_w - add_space).max(120.0);
    let needed_w = (cols as f32) * thumb_w + (cols.saturating_sub(1) as f32) * col_gap;

    if needed_w > usable_w {
        if cols > 8 {
            col_gap = 4.0;
        } else {
            col_gap = 8.0;
        }
        let add_sp = if show_add { col_gap + add_btn_size } else { 0.0 };
        let avail_w = (safe_sw - SIDE_MARGIN * 2.0 - controls_reserve_w - add_sp).max(96.0);
        let max_w = ((avail_w - (cols.saturating_sub(1) as f32) * col_gap) / (cols as f32)).max(16.0);
        thumb_w = thumb_w.min(max_w);
        thumb_h = (thumb_w * (9.0 / 16.0)).max(9.0);
    }

    let compact_labels = rows > 1 || thumb_w < strip_m.compact_thumb_w_threshold;
    let extra_label_h = if compact_labels { 0.0 } else { label_h_single };

    let cell_step_y = thumb_h + extra_label_h + row_gap;
    let content_h = (rows as f32) * (thumb_h + extra_label_h)
        + (rows.saturating_sub(1) as f32) * row_gap;
    let strip_h = if rows == 1 {
        strip_m.strip_height
    } else {
        (content_h + pad_y * 2.0).clamp(strip_m.strip_height, max_strip_h)
    };

    // Re-adjust row_gap slightly if strip_h was clamped on extreme row counts (e.g. 1x32).
    if content_h + pad_y * 2.0 > strip_h && rows > 1 {
        row_gap = 2.0;
        thumb_h = ((strip_h - pad_y * 2.0 - row_gap * ((rows - 1) as f32)) / (rows as f32))
            .max(6.0);
        thumb_w = (thumb_h * (16.0 / 9.0)).max(12.0);
    }
    let final_step_y = thumb_h + extra_label_h + row_gap;
    let final_content_h = (rows as f32) * (thumb_h + extra_label_h)
        + (rows.saturating_sub(1) as f32) * row_gap;

    let add_space_final = if show_add { col_gap + add_btn_size } else { 0.0 };
    let grid_w = (cols as f32) * thumb_w + (cols.saturating_sub(1) as f32) * col_gap;
    let total_w = grid_w + add_space_final;

    // Center horizontally across screen, clamping left if right controls would overlap.
    let max_right = safe_sw - SIDE_MARGIN - controls_reserve_w;
    let ideal_start_x = (safe_sw - total_w) * 0.5;
    let start_x = ideal_start_x
        .min(max_right - total_w)
        .max(SIDE_MARGIN);
    let start_y = ((strip_h - final_content_h) * 0.5).max(4.0);

    let mut tiles = Vec::with_capacity(total);
    for r in 0..rows {
        for c in 0..cols {
            let idx = r * cols + c;
            let tx = (start_x + (c as f32) * (thumb_w + col_gap)).round();
            let ty = (start_y + (r as f32) * final_step_y).round();
            let rect = Rect::new(tx, ty, thumb_w.round().max(12.0), thumb_h.round().max(6.0));
            let win_list = windows_per_workspace
                .get(idx)
                .map(Vec::as_slice)
                .unwrap_or(&[]);

            let mut mini_windows = Vec::with_capacity(win_list.len());
            if rect.h >= 18.0 && rect.w >= 32.0 {
                for &(wf, is_active) in win_list {
                    if !wf.x.is_finite()
                        || !wf.y.is_finite()
                        || !wf.w.is_finite()
                        || !wf.h.is_finite()
                    {
                        continue;
                    }
                    let max_mx = (rect.w - 7.0).max(1.0);
                    let max_my = (rect.h - 6.0).max(1.0);
                    let mx = ((wf.x / safe_sw) * rect.w).clamp(1.0, max_mx);
                    let my = ((wf.y / safe_sh) * rect.h).clamp(1.0, max_my);
                    let max_mw = (rect.w - mx - 1.0).max(6.0);
                    let max_mh = (rect.h - my - 1.0).max(5.0);
                    let mw = ((wf.w / safe_sw) * rect.w).clamp(6.0, max_mw);
                    let mh = ((wf.h / safe_sh) * rect.h).clamp(5.0, max_mh);
                    mini_windows.push(MiniWindowRect {
                        rect: Rect::new(mx.round(), my.round(), mw.round(), mh.round()),
                        is_active,
                    });
                }
            }

            tiles.push(WorkspaceTile {
                index: idx,
                col: c,
                row: r,
                rect,
                is_active: idx == active_workspace,
                can_remove: rows == 1 && cols > 1 && win_list.is_empty(),
                mini_windows,
            });
        }
    }

    let add_button_rect = if show_add {
        let grid_right = tiles
            .iter()
            .map(|t| t.rect.right())
            .fold(start_x, f32::max);
        let btn_y = if rows == 1 {
            start_y + (thumb_h - add_btn_size) * 0.5
        } else {
            (strip_h - add_btn_size) * 0.5
        };
        Some(Rect::new(
            (grid_right + col_gap).round(),
            btn_y.round(),
            add_btn_size,
            add_btn_size,
        ))
    } else {
        None
    };

    let _ = cell_step_y;
    WorkspaceStripLayout {
        grid,
        strip_rect: Rect::new(0.0, 0.0, safe_sw, strip_h.round()),
        tiles,
        add_button_rect,
        compact_labels,
        label_h: extra_label_h,
    }
}

/// Computes the updated workspace bitmask for a window after an empty
/// workspace at index `removed_ws` is removed from a single-row strip.
///
/// Bits strictly below `removed_ws` are preserved unchanged (keeping sticky
/// windows visible on lower-indexed workspaces), bit `removed_ws` is cleared,
/// and bits strictly above `removed_ws` shift down by 1.
pub fn shift_workspace_mask_after_removal(mask: u32, removed_ws: usize) -> u32 {
    if removed_ws >= MAX_WORKSPACES {
        return mask;
    }
    let low_mask = if removed_ws == 0 {
        0u32
    } else {
        (1u32 << (removed_ws as u32)) - 1
    };
    let low = mask & low_mask;
    let high = if removed_ws + 1 >= MAX_WORKSPACES {
        0u32
    } else {
        (mask >> (removed_ws as u32 + 1)) << (removed_ws as u32)
    };
    low | high
}

pub fn hit_test_strip_drop(
    layout: &WorkspaceStripLayout,
    x: f32,
    y: f32,
) -> Option<StripDropTarget> {
    if !layout.strip_rect.contains(x, y) {
        return None;
    }
    let pad = if layout.grid.rows > 2 { 2.0 } else { 5.0 };
    let extra_bottom = if layout.compact_labels {
        0.0
    } else {
        layout.label_h.max(18.0)
    };
    for tile in &layout.tiles {
        let expanded = Rect::new(
            tile.rect.x - pad,
            tile.rect.y - pad,
            tile.rect.w + pad * 2.0,
            tile.rect.h + pad * 2.0 + extra_bottom,
        );
        if expanded.contains(x, y) {
            return Some(StripDropTarget::Workspace(tile.index));
        }
    }
    if let Some(add) = layout.add_button_rect {
        let expanded = Rect::new(
            add.x - 6.0,
            add.y - 6.0,
            add.w + 12.0,
            add.h + 12.0,
        );
        if expanded.contains(x, y) {
            return Some(StripDropTarget::CreateWorkspace);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grid_validates_bounds_and_parses_cxr_specs() {
        assert_eq!(
            WorkspaceGrid::parse("3x2"),
            Some(WorkspaceGrid { columns: 3, rows: 2 })
        );
        assert_eq!(
            WorkspaceGrid::parse("8X4"),
            Some(WorkspaceGrid { columns: 8, rows: 4 })
        );
        assert_eq!(WorkspaceGrid::parse("9x4"), None);
        assert_eq!(WorkspaceGrid::parse("0x2"), None);
        assert_eq!(WorkspaceGrid::parse("bad"), None);

        let g = WorkspaceGrid::new(4, 2);
        assert_eq!(g.total(), 8);
        assert!(g.can_add_column());
        assert!(g.can_remove_column());
        assert!(g.can_add_row());
        assert!(g.can_remove_row());

        let full = WorkspaceGrid::new(8, 4);
        assert_eq!(full.total(), 32);
        assert!(!full.can_add_column());
        assert!(!full.can_add_row());

        let single = WorkspaceGrid::new(1, 1);
        assert!(!single.can_remove_column());
        assert!(!single.can_remove_row());
    }

    #[test]
    fn single_row_strip_centers_16_by_9_thumbnails_and_positions_add_button() {
        let windows = vec![
            vec![(Rect::new(100.0, 100.0, 800.0, 500.0), true)],
            vec![],
            vec![],
        ];
        let layout =
            compute_workspace_strip(1920.0, 1080.0, WorkspaceGrid::new(3, 1), 0, &windows);
        assert_eq!(layout.tiles.len(), 3);
        assert!(!layout.compact_labels);
        assert!(layout.tiles[0].is_active);
        assert_eq!(layout.tiles[0].mini_windows.len(), 1);
        let add = layout.add_button_rect.expect("add button present when cols+1 fits");
        assert!(add.x > layout.tiles[2].rect.right());

        let ratio = layout.tiles[0].rect.w / layout.tiles[0].rect.h;
        assert!((ratio - (16.0 / 9.0)).abs() < 0.06, "ratio={ratio}");

        assert_eq!(
            hit_test_strip_drop(&layout, layout.tiles[1].rect.cx(), layout.tiles[1].rect.cy()),
            Some(StripDropTarget::Workspace(1))
        );
        assert_eq!(
            hit_test_strip_drop(&layout, add.cx(), add.cy()),
            Some(StripDropTarget::CreateWorkspace)
        );
        assert_eq!(hit_test_strip_drop(&layout, 500.0, 500.0), None);
    }

    #[test]
    fn multi_row_grid_lays_out_rows_and_columns_without_overlap() {
        let grid = WorkspaceGrid::new(4, 3);
        let layout = compute_workspace_strip(2048.0, 1280.0, grid, 5, &vec![vec![]; 12]);
        assert_eq!(layout.tiles.len(), 12);
        assert!(layout.compact_labels);
        assert!(layout.strip_rect.h <= 1280.0 * 0.40);

        assert!((layout.tiles[4].rect.x - layout.tiles[0].rect.x).abs() < 1.5);
        assert!(layout.tiles[4].rect.y > layout.tiles[0].rect.bottom());
        assert_eq!(layout.tiles[5].row, 1);
        assert_eq!(layout.tiles[5].col, 1);
        assert!(layout.tiles[5].is_active);

        for i in 0..layout.tiles.len() {
            let ti = &layout.tiles[i];
            assert_eq!(
                hit_test_strip_drop(&layout, ti.rect.cx(), ti.rect.cy()),
                Some(StripDropTarget::Workspace(i))
            );
            for tj in layout.tiles.iter().skip(i + 1) {
                assert!(!ti.rect.intersects(&tj.rect));
            }
        }
    }

    #[test]
    fn max_32_workspace_grid_fits_inside_screen_and_hides_add_button() {
        for (cols, rows) in [(8, 4), (4, 8), (16, 2), (32, 1), (1, 32)] {
            let grid = WorkspaceGrid::new(cols, rows);
            let layout = compute_workspace_strip(2048.0, 1280.0, grid, 0, &vec![vec![]; 32]);
            assert_eq!(layout.tiles.len(), 32);
            assert!(layout.add_button_rect.is_none(), "grid {cols}x{rows}");
            assert!(
                layout.strip_rect.h <= 1280.0 * 0.44,
                "grid {cols}x{rows} h={}",
                layout.strip_rect.h
            );
            for t in &layout.tiles {
                assert!(
                    t.rect.x >= 4.0 && t.rect.right() <= 2044.0,
                    "grid {cols}x{rows} {t:?}"
                );
                assert!(
                    t.rect.y >= 2.0 && t.rect.bottom() <= layout.strip_rect.h,
                    "grid {cols}x{rows} {t:?}"
                );
            }
        }
    }

    #[test]
    fn steps_workspaces_linearly_horizontally_and_vertically_with_edge_clamping() {
        assert_eq!(SwitchDirection::parse("left"), Some(SwitchDirection::Left));
        assert_eq!(SwitchDirection::parse("RIGHT"), Some(SwitchDirection::Right));
        assert_eq!(SwitchDirection::parse("up"), Some(SwitchDirection::Up));
        assert_eq!(SwitchDirection::parse("down"), Some(SwitchDirection::Down));
        assert_eq!(SwitchDirection::parse("diagonal"), None);

        // Single-row 4x1 grid
        let g41 = WorkspaceGrid::new(4, 1);
        assert_eq!(step_workspace(g41, 0, SwitchDirection::Left), None);
        assert_eq!(step_workspace(g41, 0, SwitchDirection::Right), Some(1));
        assert_eq!(step_workspace(g41, 3, SwitchDirection::Right), None);
        assert_eq!(step_workspace(g41, 3, SwitchDirection::Left), Some(2));
        assert_eq!(step_workspace(g41, 1, SwitchDirection::Up), None);
        assert_eq!(step_workspace(g41, 1, SwitchDirection::Down), None);

        // Multi-row 2x2 grid (Haiku/RenkuOS default): Ctrl+Left/Right walks all 4 spaces!
        let g22 = WorkspaceGrid::new(2, 2);
        assert_eq!(step_workspace(g22, 1, SwitchDirection::Right), Some(2));
        assert_eq!(step_workspace(g22, 2, SwitchDirection::Left), Some(1));
        assert_eq!(step_workspace(g22, 0, SwitchDirection::Left), None);
        assert_eq!(step_workspace(g22, 3, SwitchDirection::Right), None);
        assert_eq!(step_workspace(g22, 0, SwitchDirection::Down), Some(2));
        assert_eq!(step_workspace(g22, 2, SwitchDirection::Up), Some(0));

        // Slide vectors
        assert_eq!(slide_vector_for_transition(g41, 0, 1), (1.0, 0.0));
        assert_eq!(slide_vector_for_transition(g41, 2, 1), (-1.0, 0.0));
        assert_eq!(slide_vector_for_transition(g22, 1, 2), (1.0, 0.0));
        assert_eq!(slide_vector_for_transition(g22, 0, 2), (0.0, 1.0));
    }

    #[test]
    fn near_edge_and_non_finite_windows_never_panic_in_strip_mini_layout() {
        // Reproduces CRIT-04: window parked near the right/bottom screen edge
        // previously triggered `f32::clamp(min > max)` panic.
        let windows = vec![vec![
            (Rect::new(1900.0, 1060.0, 300.0, 200.0), true),
            (Rect::new(2500.0, 1800.0, 10.0, 10.0), false),
            (Rect::new(f32::NAN, 0.0, 100.0, 100.0), false),
            (Rect::new(0.0, f32::INFINITY, 100.0, 100.0), false),
        ]];
        let layout =
            compute_workspace_strip(1920.0, 1080.0, WorkspaceGrid::new(2, 1), 0, &windows);
        assert_eq!(layout.tiles[0].mini_windows.len(), 2);
        for mw in &layout.tiles[0].mini_windows {
            assert!(mw.rect.x.is_finite() && mw.rect.y.is_finite());
            assert!(mw.rect.w >= 6.0 && mw.rect.h >= 5.0);
            assert!(mw.rect.right() <= layout.tiles[0].rect.w);
            assert!(mw.rect.bottom() <= layout.tiles[0].rect.h);
        }
    }

    #[test]
    fn shift_workspace_mask_after_removal_preserves_lower_bits_and_shifts_upper_bits() {
        // Single workspace above removed index shifts down by 1
        assert_eq!(shift_workspace_mask_after_removal(1 << 2, 1), 1 << 1);
        // Single workspace below removed index stays untouched
        assert_eq!(shift_workspace_mask_after_removal(1 << 0, 1), 1 << 0);
        // Sticky window spanning both < ws and > ws preserves lower bits and shifts upper bits
        assert_eq!(
            shift_workspace_mask_after_removal((1 << 0) | (1 << 2) | (1 << 3), 1),
            (1 << 0) | (1 << 1) | (1 << 2)
        );
        // Removing workspace 0 shifts every bit down by 1
        assert_eq!(
            shift_workspace_mask_after_removal((1 << 1) | (1 << 3), 0),
            (1 << 0) | (1 << 2)
        );
        // Removing workspace 31 preserves bits 0..31 without overflow
        assert_eq!(
            shift_workspace_mask_after_removal((1 << 0) | (1 << 30), 31),
            (1 << 0) | (1 << 30)
        );
        // Out-of-range workspace index leaves mask unchanged
        assert_eq!(shift_workspace_mask_after_removal(0b1011, 32), 0b1011);
    }

    #[test]
    fn scaled_grid_controls_and_workspace_strip_accommodate_18pt_and_24pt_hidpi() {
        // 1.0x baseline matches historical constants exactly.
        let gc1 = scaled_grid_controls_metrics(1.0);
        assert_eq!(gc1.panel_w, 174.0);
        assert_eq!(gc1.panel_h, 66.0);
        assert_eq!(gc1.btn_size, 22.0);
        assert_eq!(gc1.counter_w, 22.0);
        assert_eq!(gc1.reserve_w, GRID_CONTROLS_RESERVE_W);

        let sm1 = scaled_strip_metrics(1.0);
        assert_eq!(sm1.strip_height, WORKSPACE_STRIP_HEIGHT);
        assert_eq!(sm1.label_h_single, 22.0);

        // 18pt (1.5x): stepper fits "Colonnes"/"Spalten" and strip fits "Arbeitsfläche 1"/"ワークスペース 1".
        let gc15 = scaled_grid_controls_metrics(1.5);
        assert!(gc15.panel_w >= 260.0, "18pt stepper panel_w={}", gc15.panel_w);
        assert!(gc15.panel_h >= 98.0, "18pt stepper panel_h={}", gc15.panel_h);
        assert!(gc15.btn_size >= 33.0 && gc15.counter_w >= 33.0);
        assert!(gc15.reserve_w > gc15.panel_w + 16.0);

        let sm15 = scaled_strip_metrics(1.5);
        assert!(sm15.strip_height >= 148.0, "18pt strip_height={}", sm15.strip_height);
        assert!(sm15.label_h_single >= 36.0, "18pt label_h_single={}", sm15.label_h_single);
        assert!(sm15.strip_height >= gc15.panel_h + 16.0);

        let layout18 = compute_workspace_strip_for_scale(
            1440.0,
            900.0,
            WorkspaceGrid::new(3, 1),
            0,
            &vec![vec![]; 3],
            1.5,
        );
        assert!(!layout18.compact_labels);
        assert_eq!(layout18.label_h, sm15.label_h_single);
        assert_eq!(layout18.strip_rect.h, sm15.strip_height);
        let add = layout18.add_button_rect.expect("add button present");
        assert!(
            add.right() <= 1440.0 - SIDE_MARGIN - gc15.reserve_w + 1.0,
            "add button {} must not overlap scaled grid controls (reserve={})",
            add.right(),
            gc15.reserve_w
        );
        for t in &layout18.tiles {
            assert!(
                t.rect.bottom() + layout18.label_h <= layout18.strip_rect.h,
                "single-row label must fit inside strip at 18pt: tile={:?} label_h={} strip_h={}",
                t.rect,
                layout18.label_h,
                layout18.strip_rect.h
            );
        }

        // 24pt (2.0x) scales further and non-finite inputs fall back to 1.0x.
        let gc2 = scaled_grid_controls_metrics(2.0);
        let sm2 = scaled_strip_metrics(2.0);
        assert!(gc2.panel_w > gc15.panel_w && gc2.panel_h > gc15.panel_h);
        assert!(sm2.strip_height > sm15.strip_height && sm2.label_h_single > sm15.label_h_single);
        assert_eq!(scaled_grid_controls_metrics(f32::NAN), gc1);
        assert_eq!(scaled_strip_metrics(f32::INFINITY), sm1);
    }
}
