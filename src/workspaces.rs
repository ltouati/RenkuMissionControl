// Copyright 2026, RenkuOS Contributors.
// SPDX-License-Identifier: MIT

//! Top workspace strip layout, 16:9 thumbnail geometry, miniature window mapping,
//! `+` workspace creation, empty workspace removal, and drag-and-drop hit testing.

#![forbid(unsafe_code)]

use crate::expose_layout::Rect;

pub const MAX_WORKSPACES: usize = 16;
pub const WORKSPACE_STRIP_HEIGHT: f32 = 118.0;
const BASE_THUMB_W: f32 = 142.0;
const BASE_THUMB_H: f32 = 80.0;
const THUMB_GAP: f32 = 18.0;
const ADD_BTN_SIZE: f32 = 28.0;
const SIDE_MARGIN: f32 = 20.0;

#[derive(Debug, Clone, PartialEq)]
pub struct MiniWindowRect {
    pub rect: Rect,
    pub is_active: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct WorkspaceTile {
    pub index: usize,
    pub rect: Rect,
    pub is_active: bool,
    pub can_remove: bool,
    pub mini_windows: Vec<MiniWindowRect>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct WorkspaceStripLayout {
    pub strip_rect: Rect,
    pub tiles: Vec<WorkspaceTile>,
    pub add_button_rect: Option<Rect>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StripDropTarget {
    Workspace(usize),
    CreateWorkspace,
}

pub fn compute_workspace_strip(
    screen_w: f32,
    screen_h: f32,
    workspace_count: usize,
    active_workspace: usize,
    windows_per_workspace: &[Vec<(Rect, bool)>],
) -> WorkspaceStripLayout {
    let count = workspace_count.clamp(1, MAX_WORKSPACES);
    let show_add = count < MAX_WORKSPACES;
    let strip_rect = Rect::new(0.0, 0.0, screen_w.max(320.0), WORKSPACE_STRIP_HEIGHT);

    let add_space = if show_add { THUMB_GAP + ADD_BTN_SIZE } else { 0.0 };
    let avail_w = (strip_rect.w - SIDE_MARGIN * 2.0 - add_space).max(80.0);

    let mut gap = THUMB_GAP;
    let mut thumb_w = BASE_THUMB_W;
    let mut thumb_h = BASE_THUMB_H;

    let needed = (count as f32) * thumb_w + (count.saturating_sub(1) as f32) * gap;
    if needed > avail_w {
        gap = 10.0;
        thumb_w = ((avail_w - (count.saturating_sub(1) as f32) * gap) / (count as f32))
            .clamp(48.0, BASE_THUMB_W);
        thumb_h = (thumb_w * (9.0 / 16.0)).clamp(27.0, BASE_THUMB_H);
    }

    let tiles_w = (count as f32) * thumb_w + (count.saturating_sub(1) as f32) * gap;
    let total_w = tiles_w + add_space;
    let start_x = ((strip_rect.w - total_w) * 0.5).max(SIDE_MARGIN);
    let thumb_y = ((WORKSPACE_STRIP_HEIGHT - 22.0 - thumb_h) * 0.5).max(6.0);

    let safe_sw = screen_w.max(1.0);
    let safe_sh = screen_h.max(1.0);

    let mut tiles = Vec::with_capacity(count);
    for i in 0..count {
        let tx = (start_x + (i as f32) * (thumb_w + gap)).round();
        let rect = Rect::new(tx, thumb_y.round(), thumb_w.round(), thumb_h.round());
        let win_list = windows_per_workspace.get(i).map(Vec::as_slice).unwrap_or(&[]);

        let mut mini_windows = Vec::with_capacity(win_list.len());
        for &(wf, is_active) in win_list {
            let mx = ((wf.x / safe_sw) * rect.w).clamp(1.0, (rect.w - 6.0).max(1.0));
            let my = ((wf.y / safe_sh) * rect.h).clamp(1.0, (rect.h - 5.0).max(1.0));
            let mw = ((wf.w / safe_sw) * rect.w).clamp(8.0, (rect.w - mx - 1.0).max(4.0));
            let mh = ((wf.h / safe_sh) * rect.h).clamp(6.0, (rect.h - my - 1.0).max(4.0));
            mini_windows.push(MiniWindowRect {
                rect: Rect::new(mx.round(), my.round(), mw.round(), mh.round()),
                is_active,
            });
        }

        tiles.push(WorkspaceTile {
            index: i,
            rect,
            is_active: i == active_workspace,
            can_remove: count > 1 && win_list.is_empty(),
            mini_windows,
        });
    }

    let add_button_rect = if show_add {
        let last_right = tiles.last().map(|t| t.rect.right()).unwrap_or(start_x);
        Some(Rect::new(
            (last_right + gap).round(),
            (thumb_y + (thumb_h - ADD_BTN_SIZE) * 0.5).round(),
            ADD_BTN_SIZE,
            ADD_BTN_SIZE,
        ))
    } else {
        None
    };

    WorkspaceStripLayout {
        strip_rect,
        tiles,
        add_button_rect,
    }
}

pub fn hit_test_strip_drop(
    layout: &WorkspaceStripLayout,
    x: f32,
    y: f32,
) -> Option<StripDropTarget> {
    if !layout.strip_rect.contains(x, y) {
        return None;
    }
    // Generous 8 px padding around each thumbnail so dropping feels effortless.
    let pad = 8.0;
    for tile in &layout.tiles {
        let expanded = Rect::new(
            tile.rect.x - pad,
            tile.rect.y - pad,
            tile.rect.w + pad * 2.0,
            tile.rect.h + pad * 2.0 + 18.0,
        );
        if expanded.contains(x, y) {
            return Some(StripDropTarget::Workspace(tile.index));
        }
    }
    if let Some(add) = layout.add_button_rect {
        let expanded = Rect::new(
            add.x - pad,
            add.y - pad,
            add.w + pad * 2.0,
            add.h + pad * 2.0,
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
    fn strip_centers_16_by_9_thumbnails_and_positions_add_button() {
        let windows = vec![
            vec![(Rect::new(100.0, 100.0, 800.0, 500.0), true)],
            vec![],
            vec![],
        ];
        let layout = compute_workspace_strip(1920.0, 1080.0, 3, 0, &windows);
        assert_eq!(layout.tiles.len(), 3);
        assert!(layout.tiles[0].is_active);
        assert!(!layout.tiles[0].can_remove);
        assert!(layout.tiles[1].can_remove);
        assert_eq!(layout.tiles[0].mini_windows.len(), 1);
        let add = layout.add_button_rect.expect("add button present when < 16");
        assert!(add.x > layout.tiles[2].rect.right());

        let ratio = layout.tiles[0].rect.w / layout.tiles[0].rect.h;
        assert!((ratio - (16.0 / 9.0)).abs() < 0.05, "ratio={ratio}");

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
    fn single_workspace_cannot_be_removed_and_max_workspaces_hides_add_button() {
        let single = compute_workspace_strip(1920.0, 1080.0, 1, 0, &[vec![]]);
        assert!(!single.tiles[0].can_remove);

        let full = compute_workspace_strip(
            1920.0,
            1080.0,
            MAX_WORKSPACES,
            0,
            &vec![vec![]; MAX_WORKSPACES],
        );
        assert_eq!(full.tiles.len(), MAX_WORKSPACES);
        assert!(full.add_button_rect.is_none());
        assert!(full.tiles.first().unwrap().rect.x >= 8.0);
        assert!(full.tiles.last().unwrap().rect.right() <= 1912.0);
    }
}
