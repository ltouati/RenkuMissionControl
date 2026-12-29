// Copyright 2026, RenkuOS Contributors.
// SPDX-License-Identifier: MIT

//! Shared UI types, color palettes, initial desktop snapshot capture, and
//! slide-state structures for `RenkuMissionControl`.

use gpui::RenderImage;
use image::{Frame, RgbaImage};
use renku_kit::HaikuTheme;
use renku_kit::animation::Animated;
use renku_mission_control::animation::{SlidePose, WorkspaceSlideTimeline};
use renku_mission_control::bridge::{self, DesktopMetrics, NativeWindowInfo};
use renku_mission_control::expose_layout::{ExposeSlot, Rect};
use renku_mission_control::live_refresh::sampled_bgra_hash;
use renku_mission_control::workspaces::{StripDropTarget, WorkspaceGrid};
use smallvec::smallvec;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;

pub const HAIKU_GOLD_HEX: u32 = 0xFFCB00;
pub const DRAG_THRESHOLD_PX: f32 = 8.0;
pub const PREVIEW_MAX_W: u32 = 640;
pub const PREVIEW_MAX_H: u32 = 420;
pub const LIVE_REFRESH_MAX_BATCH: usize = 4;
pub const SPACE_BACKDROP_HEX: u32 = 0x0B0E14;
pub const SWIPE_SCROLL_THRESHOLD: f32 = 1.6;
pub const SWIPE_COOLDOWN_MS: u64 = 320;

#[derive(Clone)]
pub struct WindowVisual {
    pub info: NativeWindowInfo,
    pub preview: Option<Arc<RenderImage>>,
    pub preview_w: f32,
    pub preview_h: f32,
    pub preview_hash: u64,
    pub icon: Option<Arc<RenderImage>>,
}

#[derive(Clone)]
pub struct DragState {
    pub token: i32,
    pub title: String,
    pub preview: Option<Arc<RenderImage>>,
    pub preview_w: f32,
    pub preview_h: f32,
    pub start_x: f32,
    pub start_y: f32,
    pub cur_x: f32,
    pub cur_y: f32,
    pub active: bool,
    pub drop_target: Option<StripDropTarget>,
    pub ghost_size: Animated<(f32, f32)>,
}

pub struct Palette {
    /// Semi-transparent macOS-style frosted top workspace strip (RRGGBBAA).
    pub strip_bg_rgba: u32,
    pub strip_border_rgba: u32,
    pub strip_text: u32,
    pub strip_subtext: u32,
    pub thumb_inactive_border_rgba: u32,
    pub thumb_hover_border_rgba: u32,
    pub btn_bg_rgba: u32,
    pub btn_hover_rgba: u32,
    pub btn_border_rgba: u32,
    pub pill_bg: u32,
    pub pill_border: u32,
    pub pill_text: u32,
    pub pill_subtext: u32,
    pub card_fallback_bg: u32,
    pub card_fallback_border: u32,
    pub hint_bg: u32,
    pub hint_text: u32,
    pub plain_font_size: f32,
    pub is_dark: bool,
}

impl Palette {
    pub fn font_scale(&self) -> f32 {
        (self.plain_font_size / 12.0).max(1.0)
    }

    pub fn scaled_font(&self, base_px: f32) -> f32 {
        (base_px * self.font_scale()).round()
    }

    pub fn from_theme(theme: &HaikuTheme, force_dark: Option<bool>) -> Self {
        let plain_font_size = if theme.plain_font_size.is_finite() {
            theme.plain_font_size.clamp(10.0, 24.0)
        } else {
            12.0
        };
        let is_dark = force_dark.unwrap_or_else(|| {
            let p = theme.panel_bg;
            let lum = 0.2126 * ((p >> 16) & 0xFF) as f32
                + 0.7152 * ((p >> 8) & 0xFF) as f32
                + 0.0722 * (p & 0xFF) as f32;
            lum < 128.0
        });
        if is_dark {
            Self {
                strip_bg_rgba: rgb_alpha(0x0B0E14, 0.56),
                strip_border_rgba: rgb_alpha(0xFFFFFF, 0.14),
                strip_text: 0xF5F7FA,
                strip_subtext: 0xB8C2CE,
                thumb_inactive_border_rgba: rgb_alpha(0xFFFFFF, 0.26),
                thumb_hover_border_rgba: rgb_alpha(0xFFFFFF, 0.55),
                btn_bg_rgba: rgb_alpha(0xFFFFFF, 0.12),
                btn_hover_rgba: rgb_alpha(0xFFFFFF, 0.22),
                btn_border_rgba: rgb_alpha(0xFFFFFF, 0.24),
                pill_bg: 0x323232,
                pill_border: 0x585858,
                pill_text: 0xF0F0F0,
                pill_subtext: 0xB8B8B8,
                card_fallback_bg: 0x262626,
                card_fallback_border: 0x4E4E4E,
                hint_bg: 0x1E1E1E,
                hint_text: 0xD8D8D8,
                plain_font_size,
                is_dark: true,
            }
        } else {
            Self {
                strip_bg_rgba: rgb_alpha(0x0E1B2B, 0.42),
                strip_border_rgba: rgb_alpha(0xFFFFFF, 0.22),
                strip_text: 0xFFFFFF,
                strip_subtext: 0xD4E2F0,
                thumb_inactive_border_rgba: rgb_alpha(0xFFFFFF, 0.34),
                thumb_hover_border_rgba: rgb_alpha(0xFFFFFF, 0.68),
                btn_bg_rgba: rgb_alpha(0xFFFFFF, 0.16),
                btn_hover_rgba: rgb_alpha(0xFFFFFF, 0.28),
                btn_border_rgba: rgb_alpha(0xFFFFFF, 0.30),
                pill_bg: 0xE6E6E6,
                pill_border: 0x9A9A9A,
                pill_text: 0x111111,
                pill_subtext: 0x4A4A4A,
                card_fallback_bg: 0xEFEFEF,
                card_fallback_border: 0x9A9A9A,
                hint_bg: 0x222222,
                hint_text: 0xF4F4F4,
                plain_font_size,
                is_dark: false,
            }
        }
    }
}

pub fn rgb_alpha(color: u32, alpha: f32) -> u32 {
    let a = (alpha.clamp(0.0, 1.0) * 255.0).round() as u32;
    (color << 8) | a
}

pub fn bgra_to_render_image(width: u32, height: u32, bgra: Vec<u8>) -> Option<Arc<RenderImage>> {
    let img = RgbaImage::from_raw(width, height, bgra)?;
    Some(Arc::new(RenderImage::new(smallvec![Frame::new(img)])))
}

pub struct InitialSnapshot {
    pub metrics: DesktopMetrics,
    pub grid: WorkspaceGrid,
    pub active_workspace: usize,
    pub windows_by_ws: Vec<Vec<NativeWindowInfo>>,
    pub visuals: HashMap<i32, WindowVisual>,
    pub wallpaper: Option<Arc<RenderImage>>,
    pub deskbar: Option<(Arc<RenderImage>, Rect)>,
}

pub fn capture_daemon_warmup_snapshot(
    grid_override: Option<WorkspaceGrid>,
    initial_workspace: Option<usize>,
) -> InitialSnapshot {
    let metrics = bridge::query_desktop_metrics();
    let (live_grid, live_active) = bridge::workspace_layout();
    let grid = grid_override.unwrap_or(live_grid);
    let workspace_count = grid.total();
    let active_workspace = initial_workspace
        .filter(|&w| w < workspace_count)
        .unwrap_or_else(|| live_active.min(workspace_count.saturating_sub(1)));

    // Pre-cache the Desktop wallpaper once while starting hidden so the very
    // first F3 press opens with zero 5.18M-pixel CPU downscale, while leaving
    // keep_window_previews(false) during standby.
    let wallpaper = bridge::capture_special_window(false, 1280, 800)
        .and_then(|(c, _)| bgra_to_render_image(c.width, c.height, c.bgra));
    let deskbar = bridge::capture_special_window(true, 1280, 120)
        .and_then(|(c, r)| bgra_to_render_image(c.width, c.height, c.bgra).map(|i| (i, r)));

    InitialSnapshot {
        metrics,
        grid,
        active_workspace,
        windows_by_ws: vec![Vec::new(); workspace_count],
        visuals: HashMap::new(),
        wallpaper,
        deskbar,
    }
}

pub fn capture_initial_snapshot(
    grid_override: Option<WorkspaceGrid>,
    initial_workspace: Option<usize>,
) -> InitialSnapshot {
    let metrics = bridge::query_desktop_metrics();
    let (live_grid, live_active) = bridge::workspace_layout();
    let grid = grid_override.unwrap_or(live_grid);
    let workspace_count = grid.total();
    let active_workspace = initial_workspace
        .filter(|&w| w < workspace_count)
        .unwrap_or_else(|| live_active.min(workspace_count.saturating_sub(1)));
    bridge::keep_window_previews(true);

    // Capture the live Tracker "Desktop" wallpaper and Deskbar BEFORE our
    // overlay opens so Mission Control keeps the user's real background as-is
    // and Frame 0 matches the live desktop pixel-for-pixel with zero flash.
    let wallpaper = bridge::capture_special_window(false, 1280, 800)
        .and_then(|(c, _)| bgra_to_render_image(c.width, c.height, c.bgra));
    let deskbar = bridge::capture_special_window(true, 1280, 120)
        .and_then(|(c, r)| bgra_to_render_image(c.width, c.height, c.bgra).map(|i| (i, r)));

    let mut windows_by_ws: Vec<Vec<NativeWindowInfo>> = Vec::with_capacity(workspace_count);
    let mut visuals: HashMap<i32, WindowVisual> = HashMap::new();
    let mut team_icons: HashMap<i32, Option<Arc<RenderImage>>> = HashMap::new();
    // Reuse a single offscreen BBitmap session across all initial active-workspace
    // captures instead of allocating & registering a new kernel area per window.
    let mut capture_session = bridge::PreviewCaptureSession::new(PREVIEW_MAX_W, PREVIEW_MAX_H);

    for ws in 0..workspace_count {
        let list = if ws < live_grid.total() {
            bridge::list_windows(ws as i32)
        } else {
            Vec::new()
        };
        let is_active_ws = ws == active_workspace;
        for win in &list {
            if visuals.contains_key(&win.token) {
                continue;
            }
            // Load team icons eagerly only for the active workspace so off-workspace
            // apps never stall launch on BRoster/BFS icon reads; other workspaces
            // populate previews and icons lazily in finish_workspace_switch().
            let icon = if is_active_ws {
                team_icons
                    .entry(win.team)
                    .or_insert_with(|| {
                        bridge::load_team_icon_bgra(win.team, 24)
                            .and_then(|bytes| bgra_to_render_image(24, 24, bytes))
                    })
                    .clone()
            } else {
                None
            };

            // Eagerly capture live previews only for the active workspace so
            // launch stays instant and Frame-1 atlas uploads remain minimal;
            // other workspaces capture lazily on switch_workspace().
            let (preview, pw, ph, preview_hash) = if is_active_ws
                && let Some(cap) = capture_session.capture(win.token)
            {
                let w = cap.width as f32;
                let h = cap.height as f32;
                let hash = sampled_bgra_hash(cap.width, cap.height, &cap.bgra);
                (bgra_to_render_image(cap.width, cap.height, cap.bgra), w, h, hash)
            } else {
                (None, win.frame.w.max(240.0), win.frame.h.max(160.0), 0)
            };

            visuals.insert(
                win.token,
                WindowVisual {
                    info: win.clone(),
                    preview,
                    preview_w: pw,
                    preview_h: ph,
                    preview_hash,
                    icon,
                },
            );
        }
        windows_by_ws.push(list);
    }

    InitialSnapshot {
        metrics,
        grid,
        active_workspace,
        windows_by_ws,
        visuals,
        wallpaper,
        deskbar,
    }
}

pub struct WorkspaceSlideState {
    pub from_ws: usize,
    pub to_ws: usize,
    pub outgoing_slots: Vec<ExposeSlot>,
    pub outgoing_wallpaper: Option<Arc<RenderImage>>,
    pub outgoing_bg_rgb: u32,
    pub timeline: WorkspaceSlideTimeline,
    pub pose: SlidePose,
    pub last_frame_at: Instant,
    pub frozen_progress: Option<f32>,
}


pub struct MissionControlConfig {
    pub platform: std::rc::Rc<gpui_renku::RenkuPlatform>,
    pub force_dark: Option<bool>,
    pub reduce_motion: bool,
    pub initial_workspace: Option<usize>,
    pub grid_override: Option<WorkspaceGrid>,
    pub resident_mode: bool,
    pub start_hidden: bool,
}

pub fn reanchor_deskbar_for_screen(
    db_rect: &mut Rect,
    prev_screen: Rect,
    new_screen: Rect,
    live_db: Option<Rect>,
) {
    if let Some(live) = live_db {
        *db_rect = live;
    }
    if (db_rect.y + db_rect.h - prev_screen.h).abs() <= 12.0 {
        db_rect.y = (new_screen.h - db_rect.h).max(0.0);
    }
    if (db_rect.w - prev_screen.w).abs() <= 12.0 {
        db_rect.w = new_screen.w;
    }
    if (db_rect.x + db_rect.w - prev_screen.w).abs() <= 12.0 && db_rect.x > 12.0 {
        db_rect.x = (new_screen.w - db_rect.w).max(0.0);
    }
}

