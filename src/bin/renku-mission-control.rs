// Copyright 2026, RenkuOS Contributors.
// SPDX-License-Identifier: MIT

//! RenkuOS Mission Control — fullscreen GPUI live window overview (Exposé),
//! interactive 16:9 workspace strip with drag-and-drop, smooth `keyframe` +
//! GPUI `SpringAnimation` 60/120Hz animations, and keyboard window snapping.

#![forbid(unsafe_code)]

use gpui::prelude::FluentBuilder;
use gpui::{
    AnimationExt, App, AppContext, Application, Bounds, Context, FocusHandle, ImageSource,
    InteractiveElement, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, ParentElement, Render, RenderImage, ScrollDelta, ScrollEvent, SharedString,
    SpringAnimation, SpringConfig, StatefulInteractiveElement, Styled, Window, WindowBounds,
    WindowKind, WindowOptions, div, img, point, px, rgb, rgba, size,
};
use gpui_renku::WindowFlags;
use image::{Frame, RgbaImage};
use renku_kit::HaikuTheme;
use renku_mission_control::animation::{
    MissionTimeline, SlidePose, TimelinePhase, TimelinePose, WorkspaceSlideTimeline,
    interpolate_rect,
};
use renku_mission_control::bridge::{self, DesktopMetrics, NativeWindowInfo};
use renku_mission_control::expose_layout::{
    ExposeConfig, ExposeSlot, NavDirection, Rect, WindowCardInput, navigate_slots,
    solve_expose_layout, sort_slots_for_paint,
};
use renku_mission_control::i18n::Catalog;
use renku_mission_control::icons::{McIcon, mc_icon_image};
use renku_mission_control::instance::{
    ToggleAction, is_other_instance_running, pid_file_path, toggle_acquire,
};
use renku_mission_control::live_refresh::{LiveRefreshSchedule, sampled_bgra_hash};
use renku_mission_control::shortcuts;
use renku_mission_control::snap::{SnapCommand, compute_snap_rect, usable_work_area};
use renku_mission_control::workspaces::{
    StripDropTarget, SwitchDirection, WorkspaceGrid, WorkspaceStripLayout, compute_workspace_strip,
    hit_test_strip_drop, slide_vector_for_transition, step_workspace,
};
use smallvec::smallvec;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const HAIKU_GOLD_HEX: u32 = 0xFFCB00;
const DRAG_THRESHOLD_PX: f32 = 8.0;
const PREVIEW_MAX_W: u32 = 640;
const PREVIEW_MAX_H: u32 = 420;
const LIVE_REFRESH_MAX_BATCH: usize = 4;
const SPACE_BACKDROP_HEX: u32 = 0x0B0E14;
const SWIPE_SCROLL_THRESHOLD: f32 = 1.6;
const SWIPE_COOLDOWN_MS: u64 = 320;

#[derive(Clone)]
struct WindowVisual {
    info: NativeWindowInfo,
    preview: Option<Arc<RenderImage>>,
    preview_w: f32,
    preview_h: f32,
    preview_hash: u64,
    icon: Option<Arc<RenderImage>>,
}

#[derive(Clone)]
struct DragState {
    token: i32,
    title: String,
    preview: Option<Arc<RenderImage>>,
    preview_w: f32,
    preview_h: f32,
    start_x: f32,
    start_y: f32,
    cur_x: f32,
    cur_y: f32,
    active: bool,
    drop_target: Option<StripDropTarget>,
}

struct Palette {
    /// Semi-transparent macOS-style frosted top workspace strip (RRGGBBAA).
    strip_bg_rgba: u32,
    strip_border_rgba: u32,
    strip_text: u32,
    strip_subtext: u32,
    thumb_inactive_border_rgba: u32,
    thumb_hover_border_rgba: u32,
    btn_bg_rgba: u32,
    btn_hover_rgba: u32,
    btn_border_rgba: u32,
    pill_bg: u32,
    pill_border: u32,
    pill_text: u32,
    pill_subtext: u32,
    card_fallback_bg: u32,
    card_fallback_border: u32,
    hint_bg: u32,
    hint_text: u32,
    is_dark: bool,
}

impl Palette {
    fn from_theme(theme: &HaikuTheme, force_dark: Option<bool>) -> Self {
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
                is_dark: false,
            }
        }
    }
}

fn rgb_alpha(color: u32, alpha: f32) -> u32 {
    let a = (alpha.clamp(0.0, 1.0) * 255.0).round() as u32;
    (color << 8) | a
}

fn bgra_to_render_image(width: u32, height: u32, bgra: Vec<u8>) -> Option<Arc<RenderImage>> {
    let img = RgbaImage::from_raw(width, height, bgra)?;
    Some(Arc::new(RenderImage::new(smallvec![Frame::new(img)])))
}

struct InitialSnapshot {
    metrics: DesktopMetrics,
    grid: WorkspaceGrid,
    active_workspace: usize,
    windows_by_ws: Vec<Vec<NativeWindowInfo>>,
    visuals: HashMap<i32, WindowVisual>,
    wallpaper: Option<Arc<RenderImage>>,
    deskbar: Option<(Arc<RenderImage>, Rect)>,
}

fn capture_initial_snapshot(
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

    for ws in 0..workspace_count {
        let list = if ws < live_grid.total() {
            bridge::list_windows(ws as i32)
        } else {
            Vec::new()
        };
        for win in &list {
            if visuals.contains_key(&win.token) {
                continue;
            }
            let icon = team_icons
                .entry(win.team)
                .or_insert_with(|| {
                    bridge::load_team_icon_bgra(win.team, 24)
                        .and_then(|bytes| bgra_to_render_image(24, 24, bytes))
                })
                .clone();

            // Eagerly capture live previews only for the active workspace so
            // launch stays instant and Frame-1 atlas uploads remain minimal;
            // other workspaces capture lazily on switch_workspace().
            let (preview, pw, ph, preview_hash) = if ws == active_workspace
                && let Some(cap) =
                    bridge::capture_window_preview(win.token, PREVIEW_MAX_W, PREVIEW_MAX_H)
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

struct WorkspaceSlideState {
    from_ws: usize,
    to_ws: usize,
    outgoing_slots: Vec<ExposeSlot>,
    outgoing_wallpaper: Option<Arc<RenderImage>>,
    outgoing_bg_rgb: u32,
    timeline: WorkspaceSlideTimeline,
    pose: SlidePose,
    last_frame_at: Instant,
    frozen_progress: Option<f32>,
}

struct MissionControlView {
    platform: std::rc::Rc<gpui_renku::RenkuPlatform>,
    palette: Palette,
    catalog: Catalog,
    metrics: DesktopMetrics,
    grid: WorkspaceGrid,
    active_workspace: usize,
    windows_by_ws: Vec<Vec<NativeWindowInfo>>,
    visuals: HashMap<i32, WindowVisual>,
    wallpapers_by_ws: HashMap<usize, Arc<RenderImage>>,
    bg_rgb_by_ws: HashMap<usize, u32>,
    deskbar: Option<(Arc<RenderImage>, Rect)>,
    pending_switch_ws: Option<usize>,
    slots: Vec<ExposeSlot>,
    strip_layout: WorkspaceStripLayout,
    selected_idx: Option<usize>,
    hovered_token: Option<i32>,
    hovered_ws: Option<usize>,
    drag: Option<DragState>,
    timeline: MissionTimeline,
    pose: TimelinePose,
    slide: Option<WorkspaceSlideState>,
    scroll_swipe_accum: f32,
    last_swipe_at: Instant,
    last_frame_at: Instant,
    started_at: Instant,
    trace_enabled: bool,
    trace_frame: u32,
    focus_handle: FocusHandle,
    reduce_motion: bool,
    keep_open: bool,
    dismiss_dispatched: bool,
    live_refresh_stop: Arc<AtomicBool>,
}

impl Drop for MissionControlView {
    fn drop(&mut self) {
        self.live_refresh_stop.store(true, Ordering::Release);
        bridge::keep_window_previews(false);
    }
}

struct MissionControlConfig {
    platform: std::rc::Rc<gpui_renku::RenkuPlatform>,
    force_dark: Option<bool>,
    reduce_motion: bool,
    keep_open: bool,
    initial_workspace: Option<usize>,
}

fn reanchor_deskbar_for_screen(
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

impl MissionControlView {
    fn new(
        snapshot: InitialSnapshot,
        theme: HaikuTheme,
        catalog: Catalog,
        config: MissionControlConfig,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let palette = Palette::from_theme(&theme, config.force_dark);
        let focus_handle = cx.focus_handle();
        window.focus(&focus_handle, cx);

        let active_workspace = config
            .initial_workspace
            .filter(|&w| w < snapshot.grid.total())
            .unwrap_or(snapshot.active_workspace);

        let initial_strip = compute_workspace_strip(
            snapshot.metrics.screen.w,
            snapshot.metrics.screen.h,
            snapshot.grid,
            active_workspace,
            &[],
        );
        let timeline = MissionTimeline::new(initial_strip.strip_rect.h, config.reduce_motion);
        let pose = timeline.current_pose();
        let now = Instant::now();
        let trace_enabled = std::env::var("RENKU_MC_TRACE")
            .is_ok_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));

        let mut wallpapers_by_ws = HashMap::new();
        if let Some(wp) = snapshot.wallpaper {
            wallpapers_by_ws.insert(active_workspace, wp);
        }
        let mut bg_rgb_by_ws = HashMap::new();
        bg_rgb_by_ws.insert(active_workspace, snapshot.metrics.desktop_bg_rgb);

        let mut view = Self {
            platform: config.platform,
            palette,
            catalog,
            metrics: snapshot.metrics,
            grid: snapshot.grid,
            active_workspace,
            windows_by_ws: snapshot.windows_by_ws,
            visuals: snapshot.visuals,
            wallpapers_by_ws,
            bg_rgb_by_ws,
            deskbar: snapshot.deskbar,
            pending_switch_ws: None,
            slots: Vec::new(),
            strip_layout: initial_strip,
            selected_idx: None,
            hovered_token: None,
            hovered_ws: None,
            drag: None,
            timeline,
            pose,
            slide: None,
            scroll_swipe_accum: 0.0,
            last_swipe_at: now - Duration::from_secs(1),
            last_frame_at: now,
            started_at: now,
            trace_enabled,
            trace_frame: 0,
            focus_handle,
            reduce_motion: config.reduce_motion,
            keep_open: config.keep_open,
            dismiss_dispatched: false,
            live_refresh_stop: Arc::new(AtomicBool::new(false)),
        };
        view.recompute_layouts();
        if !view.slots.is_empty() {
            // Pre-select the active window if present, else first window.
            let active_pos = view.slots.iter().position(|s| {
                view.visuals
                    .get(&s.token)
                    .is_some_and(|v| v.info.is_active)
            });
            view.selected_idx = active_pos.or(Some(0));
        }

        // Install native IPC filter so Ctrl+Left/Right, 4-finger trackpad swipes,
        // and F3 / Ctrl+Up toggle-close animate cleanly with zero flash.
        bridge::install_ipc_filter();
        cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(16))
                    .await;
                if bridge::poll_dismiss_ipc() {
                    let _ = this.update_in(cx, |view, window, cx| {
                        view.begin_exit(None, window, cx);
                    });
                    break;
                }
                let Some((dx, dy)) = bridge::poll_workspace_switch_ipc() else {
                    continue;
                };
                let Some(dir) = SwitchDirection::from_delta(dx, dy) else {
                    continue;
                };
                let res = this.update_in(cx, |view, window, cx| {
                    view.step_workspace_dir(dir, window, cx);
                });
                if res.is_err() {
                    break;
                }
            }
        })
        .detach();

        // Live background preview refresh worker: continuously updates open
        // windows (e.g. Chrome, MediaPlayer, WebPositive, Terminal) while
        // Mission Control is active without blocking the GPUI UI thread or
        // leaking polychrome atlas tiles.
        let stop_flag = view.live_refresh_stop.clone();
        cx.spawn_in(window, async move |this, cx| {
            let mut schedule = LiveRefreshSchedule::new();
            let mut session = Some(bridge::PreviewCaptureSession::new(
                PREVIEW_MAX_W,
                PREVIEW_MAX_H,
            ));
            loop {
                if stop_flag.load(Ordering::Acquire) {
                    break;
                }
                let tick_start = Instant::now();
                let mut paused = true;
                let mut total_windows = 0usize;
                let mut batch: Vec<(i32, u64)> = Vec::new();

                let poll_res = this.update_in(cx, |view, _window, _cx| {
                    paused = LiveRefreshSchedule::is_paused(
                        view.timeline.is_animating(),
                        view.slide.is_some() || view.pending_switch_ws.is_some(),
                        view.drag.is_some(),
                        view.dismiss_dispatched,
                    );
                    if paused {
                        return;
                    }
                    let live_tokens: Vec<i32> = view
                        .windows_by_ws
                        .get(view.active_workspace)
                        .map(|list| {
                            list.iter()
                                .filter(|w| !w.is_minimized)
                                .map(|w| w.token)
                                .collect()
                        })
                        .unwrap_or_default();
                    total_windows = live_tokens.len();
                    for tok in schedule.next_batch(&live_tokens, LIVE_REFRESH_MAX_BATCH) {
                        let prev_hash = view
                            .visuals
                            .get(&tok)
                            .map(|v| v.preview_hash)
                            .unwrap_or(0);
                        batch.push((tok, prev_hash));
                    }
                });
                if poll_res.is_err() || stop_flag.load(Ordering::Acquire) {
                    break;
                }

                if !paused && !batch.is_empty() {
                    let mut owned_session = session.take().unwrap_or_else(|| {
                        bridge::PreviewCaptureSession::new(PREVIEW_MAX_W, PREVIEW_MAX_H)
                    });
                    let bg_stop = stop_flag.clone();
                    let (returned_session, updates) = cx
                        .background_executor()
                        .spawn(async move {
                            let mut changed = Vec::new();
                            for (tok, prev_hash) in batch {
                                if bg_stop.load(Ordering::Acquire) {
                                    break;
                                }
                                if let Some(cap) = owned_session.capture(tok) {
                                    let hash =
                                        sampled_bgra_hash(cap.width, cap.height, &cap.bgra);
                                    if hash != prev_hash {
                                        changed.push((tok, cap, hash));
                                    }
                                }
                            }
                            (owned_session, changed)
                        })
                        .await;
                    session = Some(returned_session);

                    if stop_flag.load(Ordering::Acquire) {
                        break;
                    }
                    if !updates.is_empty() {
                        let apply_res = this.update_in(cx, |view, window, cx| {
                            if view.dismiss_dispatched || view.drag.is_some() {
                                return;
                            }
                            let mut any_applied = false;
                            for (tok, cap, hash) in updates {
                                let Some(entry) = view.visuals.get_mut(&tok) else {
                                    continue;
                                };
                                if entry.preview_hash == hash {
                                    continue;
                                }
                                let Some(img) =
                                    bgra_to_render_image(cap.width, cap.height, cap.bgra)
                                else {
                                    continue;
                                };
                                entry.preview_w = cap.width as f32;
                                entry.preview_h = cap.height as f32;
                                entry.preview_hash = hash;
                                if let Some(old_img) = entry.preview.replace(img) {
                                    let _ = window.drop_image(old_img);
                                }
                                any_applied = true;
                            }
                            if any_applied {
                                cx.notify();
                            }
                        });
                        if apply_res.is_err() {
                            break;
                        }
                    }
                }

                let target_ms = LiveRefreshSchedule::tick_interval_ms(total_windows);
                let target = Duration::from_millis(target_ms);
                let wait = target.saturating_sub(tick_start.elapsed()).max(Duration::from_millis(16));
                cx.background_executor().timer(wait).await;
            }
            drop(session);
        })
        .detach();

        view
    }

    fn recompute_layouts(&mut self) {
        let sw = self.metrics.screen.w;
        let sh = self.metrics.screen.h;

        let mini_lists: Vec<Vec<(Rect, bool)>> = self
            .windows_by_ws
            .iter()
            .map(|list| list.iter().map(|w| (w.frame, w.is_active)).collect())
            .collect();
        self.strip_layout = compute_workspace_strip(
            sw,
            sh,
            self.grid,
            self.active_workspace,
            &mini_lists,
        );

        let strip_h = self.strip_layout.strip_rect.h;
        let viewport = Rect::new(
            0.0,
            strip_h,
            sw,
            (sh - strip_h - 36.0).max(200.0),
        );
        let ws_windows = self
            .windows_by_ws
            .get(self.active_workspace)
            .map(Vec::as_slice)
            .unwrap_or(&[]);

        let inputs: Vec<WindowCardInput> = ws_windows
            .iter()
            .map(|w| {
                let (pw, ph) = self
                    .visuals
                    .get(&w.token)
                    .map(|v| (v.preview_w, v.preview_h))
                    .unwrap_or((w.frame.w.max(240.0), w.frame.h.max(160.0)));
                WindowCardInput {
                    token: w.token,
                    desktop_rect: w.frame,
                    preview_w: pw,
                    preview_h: ph,
                }
            })
            .collect();

        self.slots = solve_expose_layout(&inputs, viewport, ExposeConfig::default());
        if let Some(sel) = self.selected_idx
            && sel >= self.slots.len()
        {
            self.selected_idx = if self.slots.is_empty() { None } else { Some(0) };
        }
    }

    fn begin_exit(&mut self, focus_token: Option<i32>, _window: &mut Window, cx: &mut Context<Self>) {
        if self.keep_open && focus_token.is_none() {
            // Allow Esc to close even in --keep-open mode.
        }
        self.drag = None;
        self.pending_switch_ws = None;
        // Raise & unminimize the clicked target window NOW while our opaque
        // floating Mission Control overlay still covers the desktop so by the
        // time the 170ms exit morph lands, the real desktop matches pixel-for-
        // pixel with zero Z-order flash.
        if let Some(tok) = focus_token {
            bridge::focus_window(tok, self.active_workspace);
        }
        self.timeline.start_exit(focus_token);
        self.last_frame_at = Instant::now();
        if self.reduce_motion {
            self.pose = self.timeline.advance(0.0);
            self.finish_dismiss_if_ready(cx);
        }
        cx.notify();
    }

    fn finish_dismiss_if_ready(&mut self, cx: &mut Context<Self>) {
        if self.dismiss_dispatched {
            return;
        }
        if let TimelinePhase::Dismissed { focus_token } = self.pose.phase {
            self.dismiss_dispatched = true;
            self.live_refresh_stop.store(true, Ordering::Release);
            if let Some(tok) = focus_token {
                bridge::focus_window(tok, self.active_workspace);
            }
            cx.quit();
        }
    }

    fn apply_screen_resize_if_needed(
        &mut self,
        prev_screen: Rect,
        updated: DesktopMetrics,
        window: &mut Window,
    ) -> bool {
        if (updated.screen.w - prev_screen.w).abs() < 1.0
            && (updated.screen.h - prev_screen.h).abs() < 1.0
        {
            self.metrics.desktop_bg_rgb = updated.desktop_bg_rgb;
            return false;
        }
        self.metrics = updated;
        self.platform.set_window_frame(
            window.window_handle(),
            0.0,
            0.0,
            updated.screen.w.round() as u32,
            updated.screen.h.round() as u32,
        );
        if let Some((_, ref mut db_rect)) = self.deskbar {
            reanchor_deskbar_for_screen(db_rect, prev_screen, updated.screen, updated.deskbar);
            self.metrics.deskbar = Some(*db_rect);
        }
        true
    }

    fn sync_viewport_size(&mut self, window: &Window) {
        let vp = window.viewport_size();
        let vpw = f32::from(vp.width).round();
        let vph = f32::from(vp.height).round();
        if vpw < 320.0 || vph < 200.0 {
            return;
        }
        let prev = self.metrics.screen;
        if (vpw - prev.w).abs() < 1.0 && (vph - prev.h).abs() < 1.0 {
            return;
        }
        let new_screen = Rect::new(0.0, 0.0, vpw, vph);
        let sx = vpw / prev.w.max(1.0);
        let sy = vph / prev.h.max(1.0);
        self.metrics.screen = new_screen;
        if let Some((_, ref mut db_rect)) = self.deskbar {
            reanchor_deskbar_for_screen(db_rect, prev, new_screen, None);
            self.metrics.deskbar = Some(*db_rect);
        }
        if let Some(ref mut slide) = self.slide {
            for slot in &mut slide.outgoing_slots {
                slot.slot_rect = Rect::new(
                    slot.slot_rect.x * sx,
                    slot.slot_rect.y * sy,
                    slot.slot_rect.w * sx,
                    slot.slot_rect.h * sy,
                );
            }
        }
        self.recompute_layouts();
    }

    fn switch_workspace(&mut self, ws: usize, window: &mut Window, cx: &mut Context<Self>) {
        if ws >= self.grid.total() || ws == self.active_workspace {
            return;
        }
        let from_ws = self.active_workspace;
        let mut outgoing_slots = self.slots.clone();
        let outgoing_wallpaper = self.wallpapers_by_ws.get(&from_ws).cloned();
        let outgoing_bg_rgb = self
            .bg_rgb_by_ws
            .get(&from_ws)
            .copied()
            .unwrap_or(self.metrics.desktop_bg_rgb);
        let prev_screen = self.metrics.screen;

        bridge::activate_workspace(ws);

        // Immediately match the target workspace resolution (0 ms delay!) so our
        // fullscreen overlay never sits shrunk in the top-left corner or exceeds
        // the new screen bounds (which would demote the 3D underlay!).
        let updated_now = bridge::query_desktop_metrics();
        if self.apply_screen_resize_if_needed(prev_screen, updated_now, window) {
            let sx = updated_now.screen.w / prev_screen.w.max(1.0);
            let sy = updated_now.screen.h / prev_screen.h.max(1.0);
            for slot in &mut outgoing_slots {
                slot.slot_rect = Rect::new(
                    slot.slot_rect.x * sx,
                    slot.slot_rect.y * sy,
                    slot.slot_rect.w * sx,
                    slot.slot_rect.h * sy,
                );
            }
            self.recompute_layouts();
        }

        let has_cached_wp = self.wallpapers_by_ws.contains_key(&ws);
        let needs_window_capture = self.windows_by_ws.get(ws).is_some_and(|list| {
            list.iter()
                .any(|w| self.visuals.get(&w.token).is_none_or(|v| v.preview.is_none()))
        });

        if has_cached_wp && !needs_window_capture {
            self.finish_workspace_switch(
                from_ws,
                ws,
                outgoing_slots,
                outgoing_wallpaper,
                outgoing_bg_rgb,
                window,
                cx,
            );
            return;
        }

        // Unvisited workspace: keep the already-resized fullscreen outgoing
        // space cleanly visible for 35 ms while app_server repaints the
        // incoming Desktop wallpaper & windows, then glide seamlessly.
        cx.notify();
        self.pending_switch_ws = Some(ws);
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(35))
                .await;
            let _ = this.update_in(cx, |view, window, cx| {
                if view.pending_switch_ws != Some(ws) {
                    return;
                }
                view.pending_switch_ws = None;
                view.finish_workspace_switch(
                    from_ws,
                    ws,
                    outgoing_slots,
                    outgoing_wallpaper,
                    outgoing_bg_rgb,
                    window,
                    cx,
                );
            });
        })
        .detach();
    }

    #[allow(clippy::too_many_arguments)]
    fn finish_workspace_switch(
        &mut self,
        from_ws: usize,
        ws: usize,
        outgoing_slots: Vec<ExposeSlot>,
        outgoing_wallpaper: Option<Arc<RenderImage>>,
        outgoing_bg_rgb: u32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.active_workspace = ws;
        let prev_screen = self.metrics.screen;
        let updated_metrics = bridge::query_desktop_metrics();
        self.bg_rgb_by_ws.insert(ws, updated_metrics.desktop_bg_rgb);
        self.apply_screen_resize_if_needed(prev_screen, updated_metrics, window);

        // Capture live incoming Desktop wallpaper if not already cached so the
        // space slide glides cleanly between real workspace backgrounds.
        if !self.wallpapers_by_ws.contains_key(&ws)
            && let Some(wp) = bridge::capture_special_window(false, 1280, 800)
                .and_then(|(c, _)| bgra_to_render_image(c.width, c.height, c.bgra))
        {
            self.wallpapers_by_ws.insert(ws, wp);
        }

        // Capture any newly available live previews for this workspace.
        if let Some(list) = self.windows_by_ws.get(ws) {
            for win in list {
                let needs_preview = self
                    .visuals
                    .get(&win.token)
                    .is_none_or(|v| v.preview.is_none());
                if needs_preview
                    && let Some(cap) =
                        bridge::capture_window_preview(win.token, PREVIEW_MAX_W, PREVIEW_MAX_H)
                    && let Some(entry) = self.visuals.get_mut(&win.token)
                {
                    let hash = sampled_bgra_hash(cap.width, cap.height, &cap.bgra);
                    if let Some(img) = bgra_to_render_image(cap.width, cap.height, cap.bgra) {
                        entry.preview_w = cap.width as f32;
                        entry.preview_h = cap.height as f32;
                        entry.preview_hash = hash;
                        if let Some(old_img) = entry.preview.replace(img) {
                            let _ = window.drop_image(old_img);
                        }
                    }
                }
            }
        }
        self.recompute_layouts();
        self.selected_idx = if self.slots.is_empty() { None } else { Some(0) };

        // Launch a fluid macOS-style horizontal/vertical workspace slide across
        // the Exposé viewport and glide the active workspace ring in the top bar.
        if self.reduce_motion {
            self.slide = None;
        } else {
            let (dir_x, dir_y) = slide_vector_for_transition(self.grid, from_ws, ws);
            let tl = WorkspaceSlideTimeline::new_slide(
                dir_x,
                dir_y,
                self.metrics.screen.w,
                self.metrics.screen.h,
                false,
                0,
            );
            let pose = tl.current_pose();
            self.slide = Some(WorkspaceSlideState {
                from_ws,
                to_ws: ws,
                outgoing_slots,
                outgoing_wallpaper,
                outgoing_bg_rgb,
                timeline: tl,
                pose,
                last_frame_at: Instant::now(),
                frozen_progress: None,
            });
        }
        cx.notify();
    }

    fn step_workspace_dir(
        &mut self,
        dir: SwitchDirection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(next_ws) = step_workspace(self.grid, self.active_workspace, dir) {
            self.switch_workspace(next_ws, window, cx);
        } else if !self.reduce_motion {
            // Elastic macOS rubber-band edge bounce at Space 1 or last Space.
            let tl = WorkspaceSlideTimeline::new_bounce(
                dir.dx() as f32,
                dir.dy() as f32,
                false,
                0,
            );
            let pose = tl.current_pose();
            self.slide = Some(WorkspaceSlideState {
                from_ws: self.active_workspace,
                to_ws: self.active_workspace,
                outgoing_slots: Vec::new(),
                outgoing_wallpaper: None,
                outgoing_bg_rgb: self.metrics.desktop_bg_rgb,
                timeline: tl,
                pose,
                last_frame_at: Instant::now(),
                frozen_progress: None,
            });
            let _ = window;
            cx.notify();
        }
    }

    fn on_scroll(&mut self, event: &ScrollEvent, window: &mut Window, cx: &mut Context<Self>) {
        let dx = match event.delta {
            ScrollDelta::Lines(p) => p.x,
            ScrollDelta::Pixels(p) => f32::from(p.x) / 36.0,
        };
        if dx.abs() < 0.05 {
            return;
        }
        let now = Instant::now();
        if now.duration_since(self.last_swipe_at) < Duration::from_millis(SWIPE_COOLDOWN_MS) {
            return;
        }
        // Reset accumulator if swipe direction reverses.
        if (self.scroll_swipe_accum > 0.0 && dx < 0.0)
            || (self.scroll_swipe_accum < 0.0 && dx > 0.0)
        {
            self.scroll_swipe_accum = 0.0;
        }
        self.scroll_swipe_accum += dx;
        if self.scroll_swipe_accum.abs() >= SWIPE_SCROLL_THRESHOLD {
            let dir = if self.scroll_swipe_accum < 0.0 {
                SwitchDirection::Right
            } else {
                SwitchDirection::Left
            };
            self.scroll_swipe_accum = 0.0;
            self.last_swipe_at = now;
            self.step_workspace_dir(dir, window, cx);
        }
    }

    fn resize_grid(&mut self, new_cols: usize, new_rows: usize, cx: &mut Context<Self>) -> bool {
        if new_cols == 0
            || new_rows == 0
            || new_cols.saturating_mul(new_rows) > renku_mission_control::workspaces::MAX_WORKSPACES
        {
            return false;
        }
        let next = WorkspaceGrid::new(new_cols, new_rows);
        if next == self.grid {
            return false;
        }
        let old_total = self.grid.total();
        let new_total = next.total();

        // Migrate any windows beyond the new total onto the last surviving workspace.
        if new_total < old_total {
            let fallback = new_total - 1;
            for src_ws in new_total..old_total {
                if let Some(list) = self.windows_by_ws.get(src_ws).cloned() {
                    for mut win in list {
                        bridge::move_window_to_workspace(win.token, fallback);
                        win.workspaces = 1u32 << (fallback as u32);
                        if let Some(vis) = self.visuals.get_mut(&win.token) {
                            vis.info.workspaces = win.workspaces;
                        }
                        self.windows_by_ws[fallback].push(win);
                    }
                }
            }
            self.windows_by_ws.truncate(new_total);
        } else {
            self.windows_by_ws.resize_with(new_total, Vec::new);
        }

        bridge::set_workspace_layout(next);
        self.grid = next;
        if self.active_workspace >= new_total {
            self.active_workspace = new_total - 1;
            bridge::activate_workspace(self.active_workspace);
        }
        self.recompute_layouts();
        cx.notify();
        true
    }

    fn add_column(&mut self, cx: &mut Context<Self>) -> Option<usize> {
        if !self.grid.can_add_column() {
            return None;
        }
        let target_row = self.active_workspace / self.grid.columns;
        let new_cols = self.grid.columns + 1;
        if !self.resize_grid(new_cols, self.grid.rows, cx) {
            return None;
        }
        Some(target_row * new_cols + (new_cols - 1))
    }

    fn remove_empty_workspace(&mut self, ws: usize, cx: &mut Context<Self>) {
        if self.grid.rows != 1 || self.grid.columns <= 1 || ws >= self.grid.total() {
            return;
        }
        if !self.windows_by_ws[ws].is_empty() {
            return;
        }
        let total = self.grid.total();
        for (src_ws, list) in self
            .windows_by_ws
            .iter()
            .enumerate()
            .take(total)
            .skip(ws + 1)
        {
            for win in list {
                bridge::move_window_to_workspace(win.token, src_ws - 1);
            }
        }
        self.windows_by_ws.remove(ws);
        let next = WorkspaceGrid::new(self.grid.columns - 1, 1);
        self.grid = next;
        bridge::set_workspace_layout(next);
        if self.active_workspace >= next.total() {
            self.active_workspace = next.total() - 1;
            bridge::activate_workspace(self.active_workspace);
        } else if ws < self.active_workspace {
            self.active_workspace -= 1;
            bridge::activate_workspace(self.active_workspace);
        }
        self.recompute_layouts();
        cx.notify();
    }

    fn move_window_card(&mut self, token: i32, target_ws: usize, cx: &mut Context<Self>) {
        if target_ws >= self.grid.total() || target_ws == self.active_workspace {
            return;
        }
        bridge::move_window_to_workspace(token, target_ws);

        let mut extracted: Option<NativeWindowInfo> = None;
        for list in &mut self.windows_by_ws {
            if let Some(pos) = list.iter().position(|w| w.token == token) {
                extracted = Some(list.remove(pos));
                break;
            }
        }
        if let Some(mut win) = extracted {
            win.workspaces = 1u32 << (target_ws as u32);
            self.windows_by_ws[target_ws].push(win);
            if let Some(vis) = self.visuals.get_mut(&token) {
                vis.info.workspaces = 1u32 << (target_ws as u32);
            }
        }
        self.recompute_layouts();
        cx.notify();
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        let ctrl = event.keystroke.modifiers.control
            && !event.keystroke.modifiers.alt
            && !event.keystroke.modifiers.platform;
        if ctrl {
            match key {
                "left" => {
                    self.step_workspace_dir(SwitchDirection::Left, window, cx);
                    return;
                }
                "right" => {
                    self.step_workspace_dir(SwitchDirection::Right, window, cx);
                    return;
                }
                "up" => {
                    self.begin_exit(None, window, cx);
                    return;
                }
                "down" => {
                    self.step_workspace_dir(SwitchDirection::Down, window, cx);
                    return;
                }
                _ => {}
            }
        }
        match key {
            "escape" | "f3" => {
                self.begin_exit(None, window, cx);
            }
            "enter" | "space" => {
                let tok = self
                    .selected_idx
                    .and_then(|i| self.slots.get(i))
                    .map(|s| s.token);
                self.begin_exit(tok, window, cx);
            }
            "left" => {
                self.selected_idx =
                    navigate_slots(&self.slots, self.selected_idx, NavDirection::Left);
                cx.notify();
            }
            "right" => {
                self.selected_idx =
                    navigate_slots(&self.slots, self.selected_idx, NavDirection::Right);
                cx.notify();
            }
            "up" => {
                self.selected_idx =
                    navigate_slots(&self.slots, self.selected_idx, NavDirection::Up);
                cx.notify();
            }
            "down" => {
                self.selected_idx =
                    navigate_slots(&self.slots, self.selected_idx, NavDirection::Down);
                cx.notify();
            }
            "tab" => {
                let dir = if event.keystroke.modifiers.shift {
                    NavDirection::Prev
                } else {
                    NavDirection::Next
                };
                self.selected_idx = navigate_slots(&self.slots, self.selected_idx, dir);
                cx.notify();
            }
            k if k.len() == 1 => {
                if let Some(d) = k.chars().next().and_then(|c| c.to_digit(10))
                    && d >= 1
                {
                    let ws = (d - 1) as usize;
                    if ws < self.grid.total() {
                        self.switch_workspace(ws, window, cx);
                    }
                }
            }
            _ => {}
        }
    }

    fn on_mouse_move(&mut self, event: &MouseMoveEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let Some(drag) = self.drag.as_mut() else {
            return;
        };
        let mx: f32 = event.position.x.into();
        let my: f32 = event.position.y.into();
        drag.cur_x = mx;
        drag.cur_y = my;
        if !drag.active {
            let dx = mx - drag.start_x;
            let dy = my - drag.start_y;
            if (dx * dx + dy * dy).sqrt() >= DRAG_THRESHOLD_PX {
                drag.active = true;
            }
        }
        if drag.active {
            drag.drop_target = hit_test_strip_drop(&self.strip_layout, mx, my);
            cx.notify();
        }
    }

    fn on_mouse_up(&mut self, _event: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(drag) = self.drag.take() else {
            return;
        };
        if drag.active {
            match drag.drop_target {
                Some(StripDropTarget::Workspace(ws)) => {
                    self.move_window_card(drag.token, ws, cx);
                }
                Some(StripDropTarget::CreateWorkspace) => {
                    if let Some(new_ws) = self.add_column(cx) {
                        self.move_window_card(drag.token, new_ws, cx);
                    }
                }
                None => {
                    cx.notify();
                }
            }
        } else {
            // Simple click on window card -> focus window with smooth exit morph!
            self.begin_exit(Some(drag.token), window, cx);
        }
    }

    fn render_workspace_strip(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = &self.palette;
        let strip_h = self.strip_layout.strip_rect.h;
        let compact = self.strip_layout.compact_labels;
        let active_drop = self.drag.as_ref().and_then(|d| d.drop_target);
        let is_dragging = self.drag.as_ref().is_some_and(|d| d.active);

        let mut bar = div()
            .id("mc-workspace-strip")
            .absolute()
            .left(px(0.0))
            .top(px(self.pose.strip_offset_y))
            .w(px(self.metrics.screen.w))
            .h(px(strip_h))
            .opacity(self.pose.strip_alpha)
            .bg(rgba(p.strip_bg_rgba))
            .border_b_1()
            .border_color(rgba(p.strip_border_rgba))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());

        for tile in &self.strip_layout.tiles {
            let ws_idx = tile.index;
            let is_drop = active_drop == Some(StripDropTarget::Workspace(ws_idx));
            let is_hovered = self.hovered_ws == Some(ws_idx);
            let target_scale: f32 = if is_drop {
                1.07
            } else if is_hovered {
                1.04
            } else {
                1.0
            };

            let slide_ring_active = self
                .slide
                .as_ref()
                .is_some_and(|s| !s.pose.is_bouncing && !s.pose.finished && s.from_ws != s.to_ws);
            let show_static_gold = is_drop || (tile.is_active && !slide_ring_active);
            let border_color_rgba = if show_static_gold {
                rgb_alpha(HAIKU_GOLD_HEX, 1.0)
            } else if is_hovered {
                p.thumb_hover_border_rgba
            } else {
                p.thumb_inactive_border_rgba
            };
            let border_w = if show_static_gold { 2.5 } else { 1.0 };

            let thumb_bg_rgb = self
                .bg_rgb_by_ws
                .get(&ws_idx)
                .copied()
                .unwrap_or(self.metrics.desktop_bg_rgb);
            let mut thumb = div()
                .relative()
                .w(px(tile.rect.w))
                .h(px(tile.rect.h))
                .rounded(px(3.0))
                .border(px(border_w))
                .border_color(rgba(border_color_rgba))
                .overflow_hidden();

            if let Some(wp) = self.wallpapers_by_ws.get(&ws_idx) {
                thumb = thumb.child(
                    img(ImageSource::Render(wp.clone()))
                        .w_full()
                        .h_full(),
                );
            } else {
                thumb = thumb.bg(rgb(thumb_bg_rgb));
            }

            // Miniature window rectangles inside each workspace 16:9 thumbnail
            // (drawn back-to-front so the active frontmost window sits on top).
            for mw in tile.mini_windows.iter().rev() {
                let inset_x = mw.rect.x.clamp(2.0, (tile.rect.w - 8.0).max(2.0));
                let inset_y = mw.rect.y.clamp(2.0, (tile.rect.h - 7.0).max(2.0));
                let inset_w = mw.rect.w.min((tile.rect.w - inset_x - 2.0).max(5.0));
                let inset_h = mw.rect.h.min((tile.rect.h - inset_y - 2.0).max(4.0));
                let tab_w = (inset_w * 0.42).clamp(5.0, 26.0);
                let mini_bg = if p.is_dark { 0x2F2F2F } else { 0xF5F5F5 };
                let mini_border = if p.is_dark { 0x5E5E5E } else { 0x555555 };
                thumb = thumb.child(
                    div()
                        .absolute()
                        .left(px(inset_x))
                        .top(px(inset_y))
                        .w(px(inset_w))
                        .h(px(inset_h))
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .w(px(tab_w))
                                .h(px(if tile.rect.h >= 44.0 { 3.0 } else { 2.0 }))
                                .bg(rgb(if mw.is_active { HAIKU_GOLD_HEX } else { 0xD8B43C })),
                        )
                        .child(
                            div()
                                .flex_1()
                                .w_full()
                                .bg(rgb(mini_bg))
                                .border_1()
                                .border_color(rgb(mini_border)),
                        ),
                );
            }

            // Compact numbered badge inside multi-row or dense thumbnails so
            // arbitrary `cols × rows` grids (up to 32) stay crisp and unclipped.
            if compact && tile.rect.h >= 24.0 && tile.rect.w >= 40.0 {
                thumb = thumb.child(
                    div()
                        .absolute()
                        .right(px(3.0))
                        .bottom(px(3.0))
                        .px(px(5.0))
                        .py(px(1.0))
                        .rounded(px(3.0))
                        .bg(rgba(if tile.is_active {
                            rgb_alpha(HAIKU_GOLD_HEX, 0.92)
                        } else {
                            rgb_alpha(0x0B1420, 0.68)
                        }))
                        .text_size(px(10.0))
                        .text_color(rgb(if tile.is_active { 0x111111 } else { 0xFFFFFF }))
                        .child(SharedString::from(format!("{}", ws_idx + 1))),
                );
            }

            // Drop-target golden tint overlay during window drag
            if is_drop {
                thumb = thumb.child(
                    div()
                        .absolute()
                        .inset_0()
                        .bg(rgba(rgb_alpha(HAIKU_GOLD_HEX, 0.24))),
                );
            }

            // Hover close button for empty workspaces on single-row strips
            if tile.can_remove && is_hovered && !is_dragging {
                let close_ws = ws_idx;
                thumb = thumb.child(
                    div()
                        .id(("mc-ws-close", ws_idx))
                        .cursor_pointer()
                        .absolute()
                        .right(px(3.0))
                        .top(px(3.0))
                        .w(px(16.0))
                        .h(px(16.0))
                        .rounded(px(8.0))
                        .bg(rgba(0x181818D8))
                        .border_1()
                        .border_color(rgb(0x909090))
                        .flex()
                        .items_center()
                        .justify_center()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.remove_empty_workspace(close_ws, cx);
                            }),
                        )
                        .child(
                            img(mc_icon_image(McIcon::Close, 10, 0xFFFFFF))
                                .w(px(10.0))
                                .h(px(10.0)),
                        ),
                );
            }

            let tile_x = tile.rect.x;
            let tile_y = tile.rect.y;
            let tile_w = tile.rect.w;
            let tile_h = tile.rect.h;
            let text_col = if tile.is_active || is_drop {
                p.strip_text
            } else {
                p.strip_subtext
            };

            let spring = SpringAnimation::new(SpringConfig::new(380.0, 26.0, 1.0))
                .to(target_scale)
                .with_epsilon(0.002);

            let mut slot_inner = div()
                .id(("mc-ws-tile", ws_idx))
                .cursor_pointer()
                .absolute()
                .on_hover(cx.listener(move |this, hovering: &bool, _, cx| {
                    if *hovering {
                        this.hovered_ws = Some(ws_idx);
                    } else if this.hovered_ws == Some(ws_idx) {
                        this.hovered_ws = None;
                    }
                    cx.notify();
                }))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.switch_workspace(ws_idx, window, cx);
                    }),
                )
                .flex()
                .flex_col()
                .items_center()
                .gap(px(5.0))
                .child(thumb);

            if !compact {
                let label = self.catalog.workspace_label(ws_idx + 1);
                slot_inner = slot_inner.child(
                    div()
                        .text_size(px(11.5))
                        .text_color(rgb(text_col))
                        .whitespace_nowrap()
                        .child(SharedString::from(label)),
                );
            }

            let extra_h = if compact { 0.0 } else { 20.0 };
            let slot_node: gpui::AnyElement =
                if self.timeline.is_animating() || self.slide.is_some() {
                    slot_inner
                        .left(px(tile_x))
                        .top(px(tile_y))
                        .w(px(tile_w))
                        .h(px(tile_h + extra_h))
                        .into_any_element()
                } else {
                    slot_inner
                        .with_spring(
                            ("mc-ws-spring", ws_idx),
                            spring,
                            move |el, scale| {
                                let lift = (scale - 1.0) * 28.0;
                                el.left(px(tile_x - (scale - 1.0) * tile_w * 0.5))
                                    .top(px(tile_y - lift))
                                    .w(px(tile_w * scale))
                                    .h(px((tile_h + extra_h) * scale))
                            },
                        )
                        .into_any_element()
                };

            bar = bar.child(slot_node);
        }

        // Gliding golden Haiku active selection ring while sliding workspaces
        if let Some(slide) = &self.slide
            && !slide.pose.is_bouncing
            && slide.from_ws != slide.to_ws
            && let (Some(from_tile), Some(to_tile)) = (
                self.strip_layout.tiles.get(slide.from_ws),
                self.strip_layout.tiles.get(slide.to_ws),
            )
        {
            let r = interpolate_rect(from_tile.rect, to_tile.rect, slide.pose.ring_t);
            bar = bar.child(
                div()
                    .absolute()
                    .left(px(r.x))
                    .top(px(r.y))
                    .w(px(r.w))
                    .h(px(r.h))
                    .rounded(px(3.0))
                    .border(px(2.5))
                    .border_color(rgb(HAIKU_GOLD_HEX)),
            );
        }

        // Quick `+` add-column / drop-to-create button beside the grid
        if let Some(add_rect) = self.strip_layout.add_button_rect {
            let is_drop = active_drop == Some(StripDropTarget::CreateWorkspace);
            bar = bar.child(
                div()
                    .id("mc-ws-add")
                    .cursor_pointer()
                    .absolute()
                    .left(px(add_rect.x))
                    .top(px(add_rect.y))
                    .w(px(add_rect.w))
                    .h(px(add_rect.h))
                    .rounded(px(4.0))
                    .bg(rgba(if is_drop {
                        rgb_alpha(HAIKU_GOLD_HEX, 0.95)
                    } else {
                        p.btn_bg_rgba
                    }))
                    .hover(|s| s.bg(rgba(p.btn_hover_rgba)))
                    .border_1()
                    .border_color(rgba(if is_drop {
                        rgb_alpha(HAIKU_GOLD_HEX, 1.0)
                    } else {
                        p.btn_border_rgba
                    }))
                    .flex()
                    .items_center()
                    .justify_center()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            let _ = this.add_column(cx);
                        }),
                    )
                    .child(
                        img(mc_icon_image(
                            McIcon::Plus,
                            14,
                            if is_drop { 0x111111 } else { p.strip_text },
                        ))
                        .w(px(14.0))
                        .h(px(14.0)),
                    ),
            );
        }

        // Frosted right-aligned `Columns − N +` / `Rows − M +` grid stepper so
        // users can shape any RenkuOS workspace matrix (up to 32 workspaces).
        bar = bar.child(self.render_grid_controls(strip_h, cx));

        bar
    }

    fn render_grid_controls(&self, strip_h: f32, cx: &mut Context<Self>) -> impl IntoElement {
        let p = &self.palette;
        let g = self.grid;
        let cols_minus_ok = g.can_remove_column();
        let cols_plus_ok = g.can_add_column();
        let rows_minus_ok = g.can_remove_row();
        let rows_plus_ok = g.can_add_row();

        let make_stepper_btn = |id: &'static str, icon: McIcon, enabled: bool| {
            let fg = if enabled { p.strip_text } else { 0x808A96 };
            div()
                .id(id)
                .w(px(22.0))
                .h(px(22.0))
                .rounded(px(3.0))
                .bg(rgba(if enabled {
                    p.btn_bg_rgba
                } else {
                    rgb_alpha(0xFFFFFF, 0.05)
                }))
                .border_1()
                .border_color(rgba(if enabled {
                    p.btn_border_rgba
                } else {
                    rgb_alpha(0xFFFFFF, 0.12)
                }))
                .flex()
                .items_center()
                .justify_center()
                .child(img(mc_icon_image(icon, 11, fg)).w(px(11.0)).h(px(11.0)))
        };

        let col_minus = make_stepper_btn("mc-cols-minus", McIcon::Minus, cols_minus_ok)
            .when(cols_minus_ok, |d| {
                d.cursor_pointer()
                    .hover(|s| s.bg(rgba(p.btn_hover_rgba)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.resize_grid(this.grid.columns - 1, this.grid.rows, cx);
                        }),
                    )
            });

        let col_plus = make_stepper_btn("mc-cols-plus", McIcon::Plus, cols_plus_ok)
            .when(cols_plus_ok, |d| {
                d.cursor_pointer()
                    .hover(|s| s.bg(rgba(p.btn_hover_rgba)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.resize_grid(this.grid.columns + 1, this.grid.rows, cx);
                        }),
                    )
            });

        let row_minus = make_stepper_btn("mc-rows-minus", McIcon::Minus, rows_minus_ok)
            .when(rows_minus_ok, |d| {
                d.cursor_pointer()
                    .hover(|s| s.bg(rgba(p.btn_hover_rgba)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.resize_grid(this.grid.columns, this.grid.rows - 1, cx);
                        }),
                    )
            });

        let row_plus = make_stepper_btn("mc-rows-plus", McIcon::Plus, rows_plus_ok)
            .when(rows_plus_ok, |d| {
                d.cursor_pointer()
                    .hover(|s| s.bg(rgba(p.btn_hover_rgba)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.resize_grid(this.grid.columns, this.grid.rows + 1, cx);
                        }),
                    )
            });

        let make_row = |label: String, value: usize, minus_btn, plus_btn| {
            div()
                .w_full()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(rgb(p.strip_subtext))
                        .whitespace_nowrap()
                        .child(SharedString::from(label)),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(4.0))
                        .child(minus_btn)
                        .child(
                            div()
                                .w(px(22.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(px(12.0))
                                .text_color(rgb(p.strip_text))
                                .child(SharedString::from(format!("{value}"))),
                        )
                        .child(plus_btn),
                )
        };

        let box_h = 66.0f32;
        let top_y = ((strip_h - box_h) * 0.5).max(8.0);
        div()
            .id("mc-grid-controls")
            .absolute()
            .right(px(16.0))
            .top(px(top_y))
            .w(px(174.0))
            .px(px(10.0))
            .py(px(8.0))
            .rounded(px(5.0))
            .bg(rgba(rgb_alpha(0xFFFFFF, if p.is_dark { 0.06 } else { 0.10 })))
            .border_1()
            .border_color(rgba(p.strip_border_rgba))
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(make_row(
                self.catalog.tr("Columns").to_string(),
                g.columns,
                col_minus,
                col_plus,
            ))
            .child(make_row(
                self.catalog.tr("Rows").to_string(),
                g.rows,
                row_minus,
                row_plus,
            ))
    }

    fn render_sliding_outgoing_cards(&self, slide: &WorkspaceSlideState) -> Vec<gpui::AnyElement> {
        let p = &self.palette;
        let dx = slide.pose.outgoing_dx;
        let dy = slide.pose.outgoing_dy;
        let scale = slide.pose.outgoing_scale;
        let alpha = slide.pose.outgoing_alpha;
        let mut out = Vec::with_capacity(slide.outgoing_slots.len());
        for slot in &slide.outgoing_slots {
            let Some(vis) = self.visuals.get(&slot.token) else {
                continue;
            };
            let w = slot.slot_rect.w * scale;
            let h = slot.slot_rect.h * scale;
            let x = slot.slot_rect.x + dx + (slot.slot_rect.w - w) * 0.5;
            let y = slot.slot_rect.y + dy + (slot.slot_rect.h - h) * 0.5;
            let body: gpui::AnyElement = if let Some(preview_img) = vis.preview.clone() {
                img(ImageSource::Render(preview_img))
                    .w_full()
                    .h_full()
                    .into_any_element()
            } else {
                div()
                    .w_full()
                    .h_full()
                    .bg(rgb(p.card_fallback_bg))
                    .border_1()
                    .border_color(rgb(p.card_fallback_border))
                    .into_any_element()
            };
            out.push(
                div()
                    .absolute()
                    .left(px(x))
                    .top(px(y))
                    .w(px(w))
                    .h(px(h))
                    .rounded(px(3.0))
                    .overflow_hidden()
                    .opacity(alpha)
                    .child(body)
                    .into_any_element(),
            );
        }
        out
    }

    fn render_window_cards(&self, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        let p = &self.palette;
        let dragging_token = self
            .drag
            .as_ref()
            .filter(|d| d.active)
            .map(|d| d.token);
        let (slide_dx, slide_dy, slide_scale, slide_alpha, is_sliding) = match &self.slide {
            Some(s) => (
                s.pose.incoming_dx,
                s.pose.incoming_dy,
                s.pose.incoming_scale,
                s.pose.incoming_alpha,
                true,
            ),
            None => (0.0, 0.0, 1.0, 1.0, false),
        };

        let front_to_back_tokens: Vec<i32> = self
            .windows_by_ws
            .get(self.active_workspace)
            .map(|list| list.iter().map(|w| w.token).collect())
            .unwrap_or_default();
        let top_token = match self.pose.phase {
            TimelinePhase::Exiting { focus_token } | TimelinePhase::Dismissed { focus_token } => {
                focus_token
            }
            TimelinePhase::Entering => None,
            TimelinePhase::Open => dragging_token.or(self.hovered_token).or_else(|| {
                self.selected_idx
                    .and_then(|i| self.slots.get(i))
                    .map(|s| s.token)
            }),
        };
        let paint_order = sort_slots_for_paint(&self.slots, &front_to_back_tokens, top_token);
        let highlight_alpha = self.pose.morph_t.clamp(0.0, 1.0);

        let mut elements = Vec::with_capacity(self.slots.len());
        for idx in paint_order {
            let slot = &self.slots[idx];
            let token = slot.token;
            let Some(vis) = self.visuals.get(&token) else {
                continue;
            };
            let is_selected = self.selected_idx == Some(idx);
            let is_hovered = self.hovered_token == Some(token);
            let is_highlighted = (is_hovered || is_selected) && highlight_alpha > 0.02;
            let is_dragged_source = dragging_token == Some(token);

            // Keyframe-eased rect morph between desktop frame and Exposé slot!
            let base_rect = interpolate_rect(slot.desktop_rect, slot.slot_rect, self.pose.morph_t);

            // GPUI analytical SpringAnimation for hover / keyboard-focus lift!
            let hover_target: f32 = if is_dragged_source {
                0.94
            } else if is_hovered {
                1.028
            } else if is_selected {
                1.016
            } else {
                1.0
            };
            let spring = SpringAnimation::new(SpringConfig::new(420.0, 28.0, 1.0))
                .to(hover_target)
                .with_epsilon(0.0015);

            let title = if vis.info.title.trim().is_empty() {
                if vis.info.app_name.trim().is_empty() {
                    self.catalog.tr("Untitled Window").to_string()
                } else {
                    vis.info.app_name.clone()
                }
            } else {
                vis.info.title.clone()
            };

            let title_for_drag = title.clone();
            let preview_for_drag = vis.preview.clone();
            let pw_for_drag = vis.preview_w;
            let ph_for_drag = vis.preview_h;

            let card_body: gpui::AnyElement = if let Some(preview_img) = vis.preview.clone() {
                div()
                    .relative()
                    .w_full()
                    .h_full()
                    .rounded(px(3.0 * highlight_alpha))
                    .border(px(if is_highlighted { 2.5 } else { 0.0 }))
                    .border_color(if is_highlighted {
                        rgba(rgb_alpha(HAIKU_GOLD_HEX, highlight_alpha))
                    } else {
                        rgba(0x00000000)
                    })
                    .overflow_hidden()
                    .child(
                        img(ImageSource::Render(preview_img))
                            .w_full()
                            .h_full(),
                    )
                    .into_any_element()
            } else {
                let mut fallback = div()
                    .w_full()
                    .h_full()
                    .rounded(px(3.0))
                    .bg(rgb(p.card_fallback_bg))
                    .border(px(if is_highlighted { 2.5 } else { 1.0 }))
                    .border_color(if is_highlighted {
                        rgba(rgb_alpha(HAIKU_GOLD_HEX, highlight_alpha))
                    } else {
                        rgba(rgb_alpha(p.card_fallback_border, 1.0))
                    })
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(8.0));
                if let Some(ic) = vis.icon.clone() {
                    fallback = fallback.child(
                        img(ImageSource::Render(ic))
                            .w(px(32.0))
                            .h(px(32.0)),
                    );
                }
                if vis.info.is_minimized {
                    fallback = fallback.child(
                        div()
                            .px(px(8.0))
                            .py(px(2.0))
                            .rounded(px(3.0))
                            .bg(rgb(p.pill_bg))
                            .border_1()
                            .border_color(rgb(p.pill_border))
                            .text_size(px(11.0))
                            .text_color(rgb(p.pill_text))
                            .child(SharedString::from(self.catalog.tr("Minimized").to_string())),
                    );
                }
                fallback.into_any_element()
            };

            // Centered beveled title pill floating cleanly below the exact w×h
            // window card so the window image is never vertically compressed at
            // morph_t == 0.0 (pixel-exact match with desktop frame!).
            let mut pill = div()
                .max_w(px((base_rect.w + 48.0).clamp(160.0, 420.0)))
                .h(px(24.0))
                .px(px(10.0))
                .rounded(px(3.0))
                .opacity(self.pose.pill_alpha)
                .bg(rgba(rgb_alpha(p.pill_bg, 0.96)))
                .border_1()
                .border_color(rgb(if is_highlighted {
                    HAIKU_GOLD_HEX
                } else {
                    p.pill_border
                }))
                .flex()
                .flex_row()
                .items_center()
                .gap(px(6.0));

            if let Some(ic) = vis.icon.clone() {
                pill = pill.child(
                    img(ImageSource::Render(ic))
                        .w(px(15.0))
                        .h(px(15.0))
                        .flex_shrink_0(),
                );
            }
            pill = pill.child(
                div()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_size(px(12.0))
                    .text_color(rgb(p.pill_text))
                    .child(SharedString::from(title)),
            );

            let pill_holder = div()
                .absolute()
                .left(px(-24.0))
                .right(px(-24.0))
                .bottom(px(-32.0 - self.pose.pill_offset_y))
                .h(px(24.0))
                .flex()
                .items_center()
                .justify_center()
                .child(pill);

            let card_el = div()
                .id(("mc-win-card", token as usize))
                .cursor_pointer()
                .absolute()
                .opacity(if is_dragged_source { 0.35 } else { 1.0 })
                .on_hover(cx.listener(move |this, hovering: &bool, _, cx| {
                    if *hovering {
                        this.hovered_token = Some(token);
                        this.selected_idx = Some(idx);
                    } else if this.hovered_token == Some(token) {
                        this.hovered_token = None;
                    }
                    cx.notify();
                }))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        let sx: f32 = ev.position.x.into();
                        let sy: f32 = ev.position.y.into();
                        this.selected_idx = Some(idx);
                        this.drag = Some(DragState {
                            token,
                            title: title_for_drag.clone(),
                            preview: preview_for_drag.clone(),
                            preview_w: pw_for_drag,
                            preview_h: ph_for_drag,
                            start_x: sx,
                            start_y: sy,
                            cur_x: sx,
                            cur_y: sy,
                            active: false,
                            drop_target: None,
                        });
                        cx.notify();
                    }),
                )
                .child(card_body)
                .child(pill_holder);

            let card = if self.timeline.is_animating() || is_sliding {
                let w = base_rect.w * slide_scale;
                let h = base_rect.h * slide_scale;
                let x = base_rect.x + slide_dx + (base_rect.w - w) * 0.5;
                let y = base_rect.y + slide_dy + (base_rect.h - h) * 0.5;
                card_el
                    .left(px(x))
                    .top(px(y))
                    .w(px(w))
                    .h(px(h))
                    .opacity(if is_dragged_source { 0.35 } else { slide_alpha })
                    .into_any_element()
            } else {
                card_el
                    .with_spring(("mc-card-spring", token as usize), spring, move |el, scale| {
                        let w = base_rect.w * scale;
                        let h = base_rect.h * scale;
                        let x = base_rect.x - (w - base_rect.w) * 0.5;
                        let y = base_rect.y - (h - base_rect.h) * 0.5;
                        el.left(px(x)).top(px(y)).w(px(w)).h(px(h))
                    })
                    .into_any_element()
            };

            elements.push(card);
        }
        elements
    }

    fn render_empty_state(&self, offset_x: f32, offset_y: f32, alpha_mul: f32) -> impl IntoElement {
        let p = &self.palette;
        let alpha = self.pose.pill_alpha * alpha_mul;
        let strip_h = self.strip_layout.strip_rect.h;
        div()
            .absolute()
            .left(px(offset_x))
            .top(px(strip_h + offset_y))
            .w(px(self.metrics.screen.w))
            .h(px((self.metrics.screen.h - strip_h).max(200.0)))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(10.0))
            .opacity(alpha)
            .child(
                div()
                    .px(px(28.0))
                    .py(px(22.0))
                    .rounded(px(6.0))
                    .bg(rgba(rgb_alpha(p.pill_bg, 0.92)))
                    .border_1()
                    .border_color(rgb(p.pill_border))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        img(mc_icon_image(McIcon::DesktopGrid, 32, p.pill_text))
                            .w(px(32.0))
                            .h(px(32.0)),
                    )
                    .child(
                        div()
                            .text_size(px(15.0))
                            .text_color(rgb(p.pill_text))
                            .child(SharedString::from(
                                self.catalog.tr("No open windows").to_string(),
                            )),
                    )
                    .child(
                        div()
                            .text_size(px(12.0))
                            .text_color(rgb(p.pill_subtext))
                            .child(SharedString::from(
                                self.catalog
                                    .tr("Open an application or switch workspaces above.")
                                    .to_string(),
                            )),
                    ),
            )
    }

    fn render_drag_ghost(&self) -> Option<gpui::AnyElement> {
        let drag = self.drag.as_ref().filter(|d| d.active)?;
        let aspect = (drag.preview_w / drag.preview_h.max(1.0)).clamp(0.5, 2.5);
        // Shrink smoothly when hovering over the workspace strip!
        let ghost_w = if drag.drop_target.is_some() {
            136.0
        } else {
            210.0
        };
        let ghost_h = (ghost_w / aspect).clamp(76.0, 150.0);

        let inner: gpui::AnyElement = if let Some(preview_img) = drag.preview.clone() {
            img(ImageSource::Render(preview_img))
                .w_full()
                .h_full()
                .into_any_element()
        } else {
            div()
                .w_full()
                .h_full()
                .bg(rgb(self.palette.card_fallback_bg))
                .flex()
                .items_center()
                .justify_center()
                .px(px(8.0))
                .text_size(px(11.5))
                .text_color(rgb(self.palette.pill_text))
                .child(SharedString::from(drag.title.clone()))
                .into_any_element()
        };

        Some(
            div()
                .absolute()
                .left(px(drag.cur_x - ghost_w * 0.5))
                .top(px(drag.cur_y - ghost_h * 0.5))
                .w(px(ghost_w))
                .h(px(ghost_h))
                .rounded(px(4.0))
                .border_2()
                .border_color(rgb(HAIKU_GOLD_HEX))
                .overflow_hidden()
                .opacity(0.92)
                .child(inner)
                .into_any_element(),
        )
    }
}

impl Render for MissionControlView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Keep layout synchronized immediately if ScreenChanged resized the
        // native window before our switch timer fired (prevents cropped frames).
        self.sync_viewport_size(window);

        // Advance keyframe enter/exit morph timeline on every animation frame.
        if self.timeline.is_animating() {
            let now = Instant::now();
            let dt = now.duration_since(self.last_frame_at).as_secs_f32();
            self.last_frame_at = now;
            self.pose = self.timeline.advance(dt);
            if self.trace_enabled {
                self.trace_frame += 1;
                eprintln!(
                    "[mc-trace] f={} t={:.1}ms dt={:.1}ms morph={:.3} strip_y={:.1} phase={:?}",
                    self.trace_frame,
                    now.duration_since(self.started_at).as_secs_f64() * 1000.0,
                    dt * 1000.0,
                    self.pose.morph_t,
                    self.pose.strip_offset_y,
                    self.pose.phase,
                );
            }
            if self.timeline.is_animating() {
                window.request_animation_frame();
            } else {
                self.finish_dismiss_if_ready(cx);
            }
        }

        // Advance fluid workspace slide / elastic boundary bounce timeline.
        let mut clear_slide = false;
        if let Some(slide) = self.slide.as_mut() {
            if let Some(frozen) = slide.frozen_progress {
                slide.pose = slide.timeline.sample_at(frozen);
            } else {
                let now = Instant::now();
                let dt = now.duration_since(slide.last_frame_at).as_secs_f32();
                slide.last_frame_at = now;
                slide.pose = slide.timeline.advance(dt);
                if slide.timeline.is_animating() {
                    window.request_animation_frame();
                } else {
                    clear_slide = true;
                }
            }
        }
        if clear_slide {
            self.slide = None;
        }

        let p = &self.palette;
        let is_dragging = self.drag.as_ref().is_some_and(|d| d.active);
        let hint_text = if is_dragging {
            self.catalog.tr("Drop on a workspace to move")
        } else {
            self.catalog.tr("Click a window to switch · Esc to close")
        };

        let sw = self.metrics.screen.w;
        let sh = self.metrics.screen.h;
        let active_bg_rgb = self
            .bg_rgb_by_ws
            .get(&self.active_workspace)
            .copied()
            .unwrap_or(self.metrics.desktop_bg_rgb);
        let active_wp = self.wallpapers_by_ws.get(&self.active_workspace).cloned();

        let mut root = div()
            .id("mc-root")
            .track_focus(&self.focus_handle)
            .relative()
            .size_full()
            .overflow_hidden()
            .bg(rgb(SPACE_BACKDROP_HEX))
            .on_key_down(cx.listener(Self::on_key_down))
            .on_scroll(cx.listener(Self::on_scroll))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    // Clicking the empty desktop backdrop smoothly dismisses Mission Control.
                    if this.drag.is_none() {
                        this.begin_exit(None, window, cx);
                    }
                }),
            );

        // Keep the user's real desktop background completely as-is (no solid
        // tint or dimming flash), sliding seamlessly between workspaces!
        let make_bg_pane = |dx: f32, dy: f32, bg_rgb: u32, wp: Option<Arc<RenderImage>>| {
            let mut pane = div()
                .absolute()
                .left(px(dx))
                .top(px(dy))
                .w(px(sw))
                .h(px(sh))
                .overflow_hidden();
            if let Some(wp_img) = wp {
                pane = pane.child(
                    img(ImageSource::Render(wp_img))
                        .w_full()
                        .h_full(),
                );
            } else {
                pane = pane.bg(rgb(bg_rgb));
            }
            pane
        };

        if let Some(slide) = &self.slide {
            if slide.pose.is_bouncing {
                root = root.child(make_bg_pane(
                    slide.pose.outgoing_dx,
                    slide.pose.outgoing_dy,
                    active_bg_rgb,
                    active_wp,
                ));
            } else {
                root = root.child(make_bg_pane(
                    slide.pose.outgoing_dx,
                    slide.pose.outgoing_dy,
                    slide.outgoing_bg_rgb,
                    slide.outgoing_wallpaper.clone(),
                ));
                root = root.child(make_bg_pane(
                    slide.pose.incoming_dx,
                    slide.pose.incoming_dy,
                    active_bg_rgb,
                    active_wp,
                ));
            }
        } else {
            root = root.child(make_bg_pane(0.0, 0.0, active_bg_rgb, active_wp));
        }

        // Smoothly dissolve the real Deskbar out on open and back in on close
        // so Frame 0 and final close frame match the live desktop pixel-for-pixel.
        if self.slide.is_none()
            && let Some((db_img, db_rect)) = &self.deskbar
        {
            let db_alpha = (1.0 - self.pose.morph_t).clamp(0.0, 1.0);
            if db_alpha > 0.01 {
                root = root.child(
                    img(ImageSource::Render(db_img.clone()))
                        .absolute()
                        .left(px(db_rect.x))
                        .top(px(db_rect.y))
                        .w(px(db_rect.w))
                        .h(px(db_rect.h))
                        .opacity(db_alpha),
                );
            }
        }

        // Render outgoing sliding workspace cards if mid-transition.
        if let Some(slide) = &self.slide
            && !slide.pose.is_bouncing
        {
            if slide.outgoing_slots.is_empty() {
                root = root.child(self.render_empty_state(
                    slide.pose.outgoing_dx,
                    slide.pose.outgoing_dy,
                    slide.pose.outgoing_alpha,
                ));
            } else {
                for card in self.render_sliding_outgoing_cards(slide) {
                    root = root.child(card);
                }
            }
        }

        let (in_dx, in_dy, in_alpha) = match &self.slide {
            Some(s) => (s.pose.incoming_dx, s.pose.incoming_dy, s.pose.incoming_alpha),
            None => (0.0, 0.0, 1.0),
        };
        if self.slots.is_empty() {
            root = root.child(self.render_empty_state(in_dx, in_dy, in_alpha));
        } else {
            for card in self.render_window_cards(cx) {
                root = root.child(card);
            }
        }

        // Top workspace strip (slides down smoothly from top edge)
        root = root.child(self.render_workspace_strip(cx));

        // Subtle bottom navigation/drag hint pill
        root = root.child(
            div()
                .absolute()
                .left(px(0.0))
                .bottom(px(10.0))
                .w(px(self.metrics.screen.w))
                .flex()
                .items_center()
                .justify_center()
                .opacity(self.pose.pill_alpha * 0.88)
                .child(
                    div()
                        .px(px(12.0))
                        .py(px(4.0))
                        .rounded(px(4.0))
                        .bg(rgba(rgb_alpha(p.hint_bg, 0.72)))
                        .text_size(px(11.5))
                        .text_color(rgb(p.hint_text))
                        .child(SharedString::from(hint_text.to_string())),
                ),
        );

        // Floating dragged window preview ghost on top of everything
        if let Some(ghost) = self.render_drag_ghost() {
            root = root.child(ghost);
        }

        root
    }
}

struct IncomingWindowLayer {
    frame: Rect,
    image: Option<Arc<RenderImage>>,
    title: String,
    is_active: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SpaceSwitchPhase {
    Warmup(u8),
    WaitingForTarget,
    Animating,
    Done,
}

struct SpaceSwitchConfig {
    platform: std::rc::Rc<gpui_renku::RenkuPlatform>,
    grid: WorkspaceGrid,
    from_ws: usize,
    target_ws: Option<usize>,
    dir: SwitchDirection,
    metrics: DesktopMetrics,
    from_screen: Option<Arc<RenderImage>>,
    wallpaper: Option<Arc<RenderImage>>,
    deskbar: Option<(Arc<RenderImage>, Rect)>,
    palette: Palette,
    catalog: Catalog,
    reduce_motion: bool,
    keep_open: bool,
    preview_progress: Option<f32>,
}

/// Fullscreen macOS-style Space Slide / Elastic Edge Bounce overlay launched
/// via `--switch-workspace left|right|up|down` when native `app_server`
/// Compositor workspace slide is not active.
struct SpaceSwitchView {
    platform: std::rc::Rc<gpui_renku::RenkuPlatform>,
    grid: WorkspaceGrid,
    from_ws: usize,
    target_ws: Option<usize>,
    metrics: DesktopMetrics,
    from_screen: Option<Arc<RenderImage>>,
    wallpaper: Option<Arc<RenderImage>>,
    deskbar: Option<(Arc<RenderImage>, Rect)>,
    incoming_windows: Vec<IncomingWindowLayer>,
    palette: Palette,
    catalog: Catalog,
    timeline: WorkspaceSlideTimeline,
    pose: SlidePose,
    phase: SpaceSwitchPhase,
    last_frame_at: Instant,
    reduce_motion: bool,
    keep_open: bool,
    preview_progress: Option<f32>,
    focus_handle: FocusHandle,
}

impl SpaceSwitchView {
    fn new(cfg: SpaceSwitchConfig, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus_handle = cx.focus_handle();
        window.focus(&focus_handle, cx);

        let timeline = if let Some(next_ws) = cfg.target_ws {
            let (dx, dy) = slide_vector_for_transition(cfg.grid, cfg.from_ws, next_ws);
            WorkspaceSlideTimeline::new_slide(
                dx,
                dy,
                cfg.metrics.screen.w,
                cfg.metrics.screen.h,
                cfg.reduce_motion,
                0,
            )
        } else {
            WorkspaceSlideTimeline::new_bounce(
                cfg.dir.dx() as f32,
                cfg.dir.dy() as f32,
                cfg.reduce_motion,
                0,
            )
        };
        let pose = if let Some(u) = cfg.preview_progress {
            timeline.sample_at(u)
        } else {
            timeline.current_pose()
        };

        let mut view = Self {
            platform: cfg.platform,
            grid: cfg.grid,
            from_ws: cfg.from_ws,
            target_ws: cfg.target_ws,
            metrics: cfg.metrics,
            from_screen: cfg.from_screen,
            wallpaper: cfg.wallpaper,
            deskbar: cfg.deskbar,
            incoming_windows: Vec::new(),
            palette: cfg.palette,
            catalog: cfg.catalog,
            timeline,
            pose,
            phase: if cfg.preview_progress.is_some() {
                SpaceSwitchPhase::Warmup(1)
            } else {
                SpaceSwitchPhase::Warmup(2)
            },
            last_frame_at: Instant::now(),
            reduce_motion: cfg.reduce_motion,
            keep_open: cfg.keep_open,
            preview_progress: cfg.preview_progress,
            focus_handle,
        };
        if cfg.reduce_motion && cfg.preview_progress.is_none() {
            if let Some(next_ws) = cfg.target_ws {
                bridge::activate_workspace(next_ws);
            }
            view.phase = SpaceSwitchPhase::Done;
        }
        view
    }

    fn capture_incoming_windows(&mut self, target_ws: usize) {
        let list = bridge::list_windows(target_ws as i32);
        let mut layers = Vec::with_capacity(list.len());
        // `list_windows` returns front-to-back order; reverse so back-to-front paints naturally.
        for win in list.into_iter().rev() {
            if win.is_minimized {
                continue;
            }
            let image = bridge::capture_window_preview(win.token, 960, 640)
                .and_then(|c| bgra_to_render_image(c.width, c.height, c.bgra));
            layers.push(IncomingWindowLayer {
                frame: win.frame,
                image,
                title: win.title,
                is_active: win.is_active,
            });
        }
        self.incoming_windows = layers;
    }

    fn render_space_indicator_pill(&self) -> impl IntoElement {
        let p = &self.palette;
        let display_ws = self.target_ws.unwrap_or(self.from_ws);
        let total = self.grid.total().min(12);
        let label = self.catalog.workspace_label(display_ws + 1);

        let pill_bg = if p.is_dark {
            rgb_alpha(0x161B24, 0.86)
        } else {
            rgb_alpha(0xF0F4F8, 0.90)
        };
        let pill_border = if p.is_dark {
            rgb_alpha(0xFFFFFF, 0.16)
        } else {
            rgb_alpha(0x162436, 0.22)
        };
        let pill_fg = if p.is_dark { 0xF4F7FB } else { 0x16202C };
        let dot_idle = if p.is_dark {
            rgb_alpha(0xFFFFFF, 0.30)
        } else {
            rgb_alpha(0x162436, 0.28)
        };

        let mut dots = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(6.0));
        for i in 0..total {
            let active = i == display_ws;
            dots = dots.child(
                div()
                    .w(px(if active { 20.0 } else { 7.0 }))
                    .h(px(7.0))
                    .rounded(px(3.5))
                    .bg(if active {
                        rgba(rgb_alpha(HAIKU_GOLD_HEX, 1.0))
                    } else {
                        rgba(dot_idle)
                    }),
            );
        }

        // Smooth fade in / out near endpoints unless frozen for audit
        let alpha = if self.preview_progress.is_some() {
            1.0
        } else if self.pose.is_bouncing {
            let u = self.pose.progress;
            (1.0 - ((u - 0.5).abs() * 1.6)).clamp(0.35, 1.0)
        } else {
            let u = self.pose.progress;
            if u < 0.15 {
                (u / 0.15).clamp(0.4, 1.0)
            } else if u > 0.85 {
                ((1.0 - u) / 0.15).clamp(0.2, 1.0)
            } else {
                1.0
            }
        };

        // Sit cleanly above a bottom Deskbar when present
        let bottom_offset = match self.metrics.deskbar {
            Some(db) if db.y > self.metrics.screen.h * 0.5 => db.h + 22.0,
            _ => 28.0,
        };

        div()
            .absolute()
            .left(px(0.0))
            .bottom(px(bottom_offset))
            .w(px(self.metrics.screen.w))
            .flex()
            .items_center()
            .justify_center()
            .opacity(alpha)
            .child(
                div()
                    .px(px(16.0))
                    .py(px(8.0))
                    .rounded(px(12.0))
                    .bg(rgba(pill_bg))
                    .border_1()
                    .border_color(rgba(pill_border))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(12.0))
                    .child(
                        div()
                            .text_size(px(13.5))
                            .text_color(rgb(pill_fg))
                            .whitespace_nowrap()
                            .child(SharedString::from(label)),
                    )
                    .child(dots),
            )
    }
}

impl Render for SpaceSwitchView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let vp = window.viewport_size();
        let vpw = f32::from(vp.width).round();
        let vph = f32::from(vp.height).round();
        if vpw >= 320.0
            && vph >= 200.0
            && ((vpw - self.metrics.screen.w).abs() >= 1.0
                || (vph - self.metrics.screen.h).abs() >= 1.0)
        {
            let prev = self.metrics.screen;
            let new_screen = Rect::new(0.0, 0.0, vpw, vph);
            self.metrics.screen = new_screen;
            if let Some((_, ref mut db_rect)) = self.deskbar {
                reanchor_deskbar_for_screen(db_rect, prev, new_screen, None);
                self.metrics.deskbar = Some(*db_rect);
            }
            if self.phase != SpaceSwitchPhase::Animating
                && let Some(target_ws) = self.target_ws
            {
                let (dx, dy) = slide_vector_for_transition(self.grid, self.from_ws, target_ws);
                self.timeline = WorkspaceSlideTimeline::new_slide(
                    dx,
                    dy,
                    vpw,
                    vph,
                    self.reduce_motion,
                    0,
                );
            }
        }
        match self.phase {
            SpaceSwitchPhase::Warmup(rem) => {
                if rem > 1 {
                    self.phase = SpaceSwitchPhase::Warmup(rem - 1);
                    window.request_animation_frame();
                } else if let Some(target_ws) = self.target_ws {
                    // Overlay is now visibly covering Workspace A with exact `from_screen`
                    // pixels -> activate target workspace and immediately match any
                    // per-workspace resolution change on the next microtask (0 ms,
                    // safely outside Render::render()!).
                    self.phase = SpaceSwitchPhase::WaitingForTarget;
                    let preview_u = self.preview_progress;
                    cx.spawn_in(window, async move |this, cx| {
                        let mut prev_screen = Rect::new(0.0, 0.0, 1280.0, 800.0);
                        let _ = this.update_in(cx, |view, window, cx| {
                            prev_screen = view.metrics.screen;
                            bridge::activate_workspace(target_ws);
                            let updated_now = bridge::query_desktop_metrics();
                            if (updated_now.screen.w - prev_screen.w).abs() >= 1.0
                                || (updated_now.screen.h - prev_screen.h).abs() >= 1.0
                            {
                                view.metrics = updated_now;
                                view.platform.set_window_frame(
                                    window.window_handle(),
                                    0.0,
                                    0.0,
                                    updated_now.screen.w.round() as u32,
                                    updated_now.screen.h.round() as u32,
                                );
                                let (dx, dy) = slide_vector_for_transition(
                                    view.grid,
                                    view.from_ws,
                                    target_ws,
                                );
                                view.timeline = WorkspaceSlideTimeline::new_slide(
                                    dx,
                                    dy,
                                    updated_now.screen.w,
                                    updated_now.screen.h,
                                    view.reduce_motion,
                                    0,
                                );
                                cx.notify();
                            }
                        });
                        // Allow newly activated windows ~40ms to paint their WindowBuffers.
                        cx.background_executor()
                            .timer(Duration::from_millis(40))
                            .await;
                        let _ = this.update_in(cx, |view, window, cx| {
                            let updated = bridge::query_desktop_metrics();
                            if (updated.screen.w - view.metrics.screen.w).abs() >= 1.0
                                || (updated.screen.h - view.metrics.screen.h).abs() >= 1.0
                            {
                                view.metrics = updated;
                                view.platform.set_window_frame(
                                    window.window_handle(),
                                    0.0,
                                    0.0,
                                    updated.screen.w.round() as u32,
                                    updated.screen.h.round() as u32,
                                );
                                let (dx, dy) = slide_vector_for_transition(
                                    view.grid,
                                    view.from_ws,
                                    target_ws,
                                );
                                view.timeline = WorkspaceSlideTimeline::new_slide(
                                    dx,
                                    dy,
                                    updated.screen.w,
                                    updated.screen.h,
                                    view.reduce_motion,
                                    0,
                                );
                            }
                            if let Some(wp) = bridge::capture_special_window(false, 1280, 800)
                                .and_then(|(c, _)| bgra_to_render_image(c.width, c.height, c.bgra))
                            {
                                view.wallpaper = Some(wp);
                            }
                            if let Some((db_img, db_rect)) =
                                bridge::capture_special_window(true, 1280, 120).and_then(
                                    |(c, r)| {
                                        bgra_to_render_image(c.width, c.height, c.bgra)
                                            .map(|i| (i, r))
                                    },
                                )
                            {
                                view.deskbar = Some((db_img, db_rect));
                            }
                            if let Some((_, ref mut db_rect)) = view.deskbar {
                                reanchor_deskbar_for_screen(
                                    db_rect,
                                    prev_screen,
                                    updated.screen,
                                    updated.deskbar,
                                );
                                view.metrics.deskbar = Some(*db_rect);
                            }
                            view.capture_incoming_windows(target_ws);
                            view.phase = SpaceSwitchPhase::Animating;
                            view.last_frame_at = Instant::now();
                            if let Some(u) = preview_u {
                                view.pose = view.timeline.sample_at(u);
                            }
                            cx.notify();
                        });
                    })
                    .detach();
                } else {
                    // Elastic edge bounce: no workspace activation needed.
                    self.phase = SpaceSwitchPhase::Animating;
                    self.last_frame_at = Instant::now();
                    if let Some(u) = self.preview_progress {
                        self.pose = self.timeline.sample_at(u);
                    } else {
                        window.request_animation_frame();
                    }
                }
            }
            SpaceSwitchPhase::WaitingForTarget => {}
            SpaceSwitchPhase::Animating => {
                if let Some(u) = self.preview_progress {
                    self.pose = self.timeline.sample_at(u);
                } else {
                    let now = Instant::now();
                    let dt = now.duration_since(self.last_frame_at).as_secs_f32();
                    self.last_frame_at = now;
                    self.pose = self.timeline.advance(dt);
                    if self.timeline.is_animating() {
                        window.request_animation_frame();
                    } else {
                        self.phase = SpaceSwitchPhase::Done;
                        if !self.keep_open {
                            cx.quit();
                        }
                    }
                }
            }
            SpaceSwitchPhase::Done => {
                if !self.keep_open {
                    cx.quit();
                }
            }
        }

        let sw = self.metrics.screen.w;
        let sh = self.metrics.screen.h;

        let mut root = div()
            .id("mc-space-switch-root")
            .track_focus(&self.focus_handle)
            .relative()
            .size_full()
            .overflow_hidden()
            .bg(rgb(SPACE_BACKDROP_HEX))
            .on_key_down(cx.listener(|_, ev: &KeyDownEvent, _, cx| {
                if ev.keystroke.key.as_str() == "escape" {
                    cx.quit();
                }
            }));

        // Outgoing Space (pixel-identical capture of previous workspace)
        let mut outgoing_space = div()
            .absolute()
            .left(px(self.pose.outgoing_dx))
            .top(px(self.pose.outgoing_dy))
            .w(px(sw))
            .h(px(sh))
            .overflow_hidden()
            .bg(rgb(self.metrics.desktop_bg_rgb));
        if let Some(from_img) = self.from_screen.clone() {
            outgoing_space = outgoing_space.child(
                img(ImageSource::Render(from_img))
                    .w(px(sw))
                    .h(px(sh)),
            );
        }
        root = root.child(outgoing_space);

        // Incoming Space (wallpaper + live exact-frame windows + Deskbar across 28px dark gutter)
        if !self.pose.is_bouncing && self.target_ws.is_some() {
            let mut incoming_space = div()
                .absolute()
                .left(px(self.pose.incoming_dx))
                .top(px(self.pose.incoming_dy))
                .w(px(sw))
                .h(px(sh))
                .overflow_hidden()
                .bg(rgb(self.metrics.desktop_bg_rgb));

            if let Some(wp) = self.wallpaper.clone() {
                incoming_space = incoming_space.child(
                    img(ImageSource::Render(wp))
                        .absolute()
                        .left(px(0.0))
                        .top(px(0.0))
                        .w(px(sw))
                        .h(px(sh)),
                );
            }

            for wlayer in &self.incoming_windows {
                if let Some(wimg) = wlayer.image.clone() {
                    incoming_space = incoming_space.child(
                        img(ImageSource::Render(wimg))
                            .absolute()
                            .left(px(wlayer.frame.x))
                            .top(px(wlayer.frame.y))
                            .w(px(wlayer.frame.w))
                            .h(px(wlayer.frame.h)),
                    );
                } else {
                    incoming_space = incoming_space.child(
                        div()
                            .absolute()
                            .left(px(wlayer.frame.x))
                            .top(px(wlayer.frame.y))
                            .w(px(wlayer.frame.w))
                            .h(px(wlayer.frame.h))
                            .bg(rgb(self.palette.card_fallback_bg))
                            .border_1()
                            .border_color(rgb(if wlayer.is_active {
                                HAIKU_GOLD_HEX
                            } else {
                                self.palette.card_fallback_border
                            }))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(13.0))
                            .text_color(rgb(self.palette.pill_text))
                            .child(SharedString::from(wlayer.title.clone())),
                    );
                }
            }

            if let Some((db_img, db_rect)) = &self.deskbar {
                incoming_space = incoming_space.child(
                    img(ImageSource::Render(db_img.clone()))
                        .absolute()
                        .left(px(db_rect.x))
                        .top(px(db_rect.y))
                        .w(px(db_rect.w))
                        .h(px(db_rect.h)),
                );
            }

            root = root.child(incoming_space);
        }

        // Sleek floating Space Indicator Pill
        if matches!(
            self.phase,
            SpaceSwitchPhase::Animating | SpaceSwitchPhase::Done
        ) || self.preview_progress.is_some()
        {
            root = root.child(self.render_space_indicator_pill());
        }

        root
    }
}

fn run_switch_workspace_cli(
    dir_arg: &str,
    force_dark: Option<bool>,
    locale_override: Option<String>,
    reduce_motion: bool,
    keep_open: bool,
    force_overlay: bool,
    preview_progress: Option<f32>,
) -> i32 {
    let Some(dir) = SwitchDirection::parse(dir_arg) else {
        eprintln!("Unknown direction '{dir_arg}'. Valid: left, right, up, down");
        return 2;
    };

    // Create the single process-lifetime BApplication BEFORE any app_server /
    // BScreen / BBitmap / BMessenger calls (Haiku forbids recreating BApplication).
    let platform =
        gpui_renku::RenkuPlatform::new("application/x-vnd.RenkuOS-MissionControl")
            .expect("failed to initialize RenkuPlatform");
    let platform_for_run = platform.clone();
    let app = Application::with_platform(platform);
    app.run(move |cx: &mut App| {
        // 1. If Mission Control Exposé overlay is currently open, glide inside it!
        if preview_progress.is_none()
            && !force_overlay
            && bridge::send_workspace_switch_to_running(dir.dx(), dir.dy())
        {
            cx.quit();
            return;
        }

        let (grid, current_ws) = bridge::workspace_layout();
        let target_ws = step_workspace(grid, current_ws, dir);

        // 2. If native app_server Compositor Space Slide is available, delegate
        //    directly (< 3 ms VSync-locked slide, zero double-animation!).
        if !force_overlay
            && !keep_open
            && preview_progress.is_none()
            && bridge::has_native_workspace_transition()
        {
            if let Some(next_ws) = target_ws {
                bridge::activate_workspace(next_ws);
            } else {
                bridge::bounce_workspace_edge(dir.dx(), dir.dy());
            }
            cx.quit();
            return;
        }

        // 3. Instant snap when --reduce-motion is set without visual preview.
        if reduce_motion && preview_progress.is_none() && !keep_open {
            if let Some(next_ws) = target_ws {
                bridge::activate_workspace(next_ws);
            }
            cx.quit();
            return;
        }

        // 4. Capture outgoing screen + wallpaper + Deskbar BEFORE opening overlay.
        let metrics = bridge::query_desktop_metrics();
        let from_screen = bridge::capture_screen_scaled(1280, 800)
            .and_then(|c| bgra_to_render_image(c.width, c.height, c.bgra));
        let wallpaper = bridge::capture_special_window(false, 1280, 800)
            .and_then(|(c, _)| bgra_to_render_image(c.width, c.height, c.bgra));
        let deskbar = bridge::capture_special_window(true, 1280, 120)
            .and_then(|(c, r)| bgra_to_render_image(c.width, c.height, c.bgra).map(|i| (i, r)));

        let theme = HaikuTheme::from_system();
        let palette = Palette::from_theme(&theme, force_dark);
        let catalog = match &locale_override {
            Some(loc) => Catalog::for_locale(loc),
            None => Catalog::from_system_locale(),
        };

        let screen = metrics.screen;
        platform_for_run.set_next_window_flags(WindowFlags(
            WindowFlags::BORDERLESS.0
                | WindowFlags::FLOATING.0
                | WindowFlags::ALL_WORKSPACES.0
                | WindowFlags::MATCH_SCREEN.0,
        ));
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                point(px(0.0), px(0.0)),
                size(px(screen.w), px(screen.h)),
            ))),
            titlebar: None,
            kind: WindowKind::PopUp,
            ..Default::default()
        };

        let platform_for_view = platform_for_run.clone();
        let open_task = cx.open_window(options, move |window, cx| {
            cx.new(|cx| {
                SpaceSwitchView::new(
                    SpaceSwitchConfig {
                        platform: platform_for_view,
                        grid,
                        from_ws: current_ws,
                        target_ws,
                        dir,
                        metrics,
                        from_screen,
                        wallpaper,
                        deskbar,
                        palette,
                        catalog,
                        reduce_motion,
                        keep_open,
                        preview_progress,
                    },
                    window,
                    cx,
                )
            })
        });
        cx.spawn(async move |_| {
            if let Err(err) = open_task.await {
                eprintln!("[RenkuMissionControl] SpaceSwitchView open_window failed: {err:#}");
            }
        })
        .detach();
    });
    0
}

fn run_snap_cli(zone_arg: &str) -> i32 {
    let Some(cmd) = SnapCommand::parse(zone_arg) else {
        eprintln!(
            "Unknown snap zone '{zone_arg}'. Valid: left, right, top-left, top-right, bottom-left, bottom-right, maximize, center"
        );
        return 2;
    };
    let metrics = bridge::query_desktop_metrics();
    let work = usable_work_area(metrics.screen, metrics.deskbar);
    let target = compute_snap_rect(cmd, work);
    match bridge::snap_active_window(target) {
        Ok(()) => 0,
        Err(rc) => {
            eprintln!("Snap failed (code {rc}); ensure an active resizable window exists and RenkuOS app_server supports AS_SNAP_WINDOW_BY_TOKEN.");
            1
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();

    if args.iter().any(|a| a == "--install-shortcuts") {
        match shortcuts::install_shortcuts() {
            Ok(lines) => {
                for line in lines {
                    println!("{line}");
                }
                return;
            }
            Err(err) => {
                eprintln!("{err}");
                std::process::exit(1);
            }
        }
    }

    if let Some(pos) = args.iter().position(|a| a == "--snap") {
        let zone = args.get(pos + 1).map(String::as_str).unwrap_or("");
        std::process::exit(run_snap_cli(zone));
    }

    let keep_open = args.iter().any(|a| a == "--keep-open");
    let reduce_motion = args.iter().any(|a| a == "--reduce-motion");
    let force_overlay = args.iter().any(|a| a == "--force-overlay");
    let preview_progress = args
        .iter()
        .position(|a| a == "--preview-progress")
        .and_then(|i| args.get(i + 1))
        .and_then(|v| v.parse::<f32>().ok())
        .map(|v| v.clamp(0.0, 1.0));
    let locale_override = args
        .iter()
        .position(|a| a == "--locale")
        .and_then(|i| args.get(i + 1))
        .cloned();
    let force_dark = args
        .iter()
        .position(|a| a == "--appearance")
        .and_then(|i| args.get(i + 1))
        .and_then(|v| match v.to_ascii_lowercase().as_str() {
            "dark" => Some(true),
            "light" => Some(false),
            _ => None,
        });

    if let Some(pos) = args.iter().position(|a| a == "--switch-workspace") {
        let dir_arg = args.get(pos + 1).map(String::as_str).unwrap_or("");
        std::process::exit(run_switch_workspace_cli(
            dir_arg,
            force_dark,
            locale_override,
            reduce_motion,
            keep_open,
            force_overlay,
            preview_progress,
        ));
    }

    let initial_workspace = args
        .iter()
        .position(|a| a == "--workspace")
        .and_then(|i| args.get(i + 1))
        .and_then(|v| v.parse::<usize>().ok())
        .filter(|&n| n >= 1)
        .map(|n| n - 1);
    let grid_override = args
        .iter()
        .position(|a| a == "--grid")
        .and_then(|i| args.get(i + 1))
        .and_then(|s| WorkspaceGrid::parse(s));

    let pid_path = pid_file_path();
    // Prefer smooth animated IPC dismiss ('MCtg') over SIGTERM when another
    // Mission Control instance is open so F3 / Ctrl+Up glides cleanly back to
    // the desktop with zero black flash! Only check IPC if PID is live so fresh
    // launches never construct a temporary ScopedBApp before RenkuPlatform.
    if is_other_instance_running(&pid_path) && bridge::send_dismiss_to_running() {
        return;
    }

    let (action, _guard) = toggle_acquire(pid_path);
    if action == ToggleAction::ClosedExisting {
        return;
    }

    let platform = gpui_renku::RenkuPlatform::new("application/x-vnd.RenkuOS-MissionControl")
        .expect("failed to initialize RenkuPlatform");
    let platform_for_run = platform.clone();
    let app = Application::with_platform(platform);
    app.run(move |cx: &mut App| {
        let theme = HaikuTheme::from_system();
        let catalog = match &locale_override {
            Some(loc) => Catalog::for_locale(loc),
            None => Catalog::from_system_locale(),
        };

        // Capture live window previews BEFORE our fullscreen overlay opens!
        let snapshot = capture_initial_snapshot(grid_override, initial_workspace);
        let screen = snapshot.metrics.screen;

        // Pin Mission Control across ALL workspaces as a borderless floating
        // overlay so switching workspaces inside Exposé never hides or flashes
        // the window.
        platform_for_run.set_next_window_flags(WindowFlags(
            WindowFlags::BORDERLESS.0
                | WindowFlags::FLOATING.0
                | WindowFlags::ALL_WORKSPACES.0
                | WindowFlags::MATCH_SCREEN.0,
        ));
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                point(px(0.0), px(0.0)),
                size(px(screen.w), px(screen.h)),
            ))),
            titlebar: None,
            kind: WindowKind::PopUp,
            ..Default::default()
        };

        let platform_for_view = platform_for_run.clone();
        let open_task = cx.open_window(options, move |window, cx| {
            cx.new(|cx| {
                MissionControlView::new(
                    snapshot,
                    theme,
                    catalog,
                    MissionControlConfig {
                        platform: platform_for_view,
                        force_dark,
                        reduce_motion,
                        keep_open,
                        initial_workspace,
                    },
                    window,
                    cx,
                )
            })
        });
        cx.spawn(async move |_| {
            if let Err(err) = open_task.await {
                eprintln!("[RenkuMissionControl] MissionControlView open_window failed: {err:#}");
            }
        })
        .detach();
    });
}
