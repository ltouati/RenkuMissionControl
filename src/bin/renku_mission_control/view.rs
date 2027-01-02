// Copyright 2026, RenkuOS Contributors.
// SPDX-License-Identifier: MIT

//! Interactive state machine, workspace management, live preview refresh pump,
//! and input handlers for `MissionControlView`.

use crate::types::{
    DRAG_THRESHOLD_PX, DragState, InitialSnapshot, LIVE_REFRESH_MAX_BATCH, MissionControlConfig,
    PREVIEW_MAX_H, PREVIEW_MAX_W, Palette, SWIPE_COOLDOWN_MS, SWIPE_SCROLL_THRESHOLD, WindowVisual,
    WorkspaceSlideState, bgra_to_render_image, reanchor_deskbar_for_screen,
};
use gpui::{
    Context, FocusHandle, KeyDownEvent, MouseMoveEvent, MouseUpEvent, RenderImage, ScrollDelta,
    ScrollEvent, Window,
};
use renku_kit::HaikuTheme;
use renku_kit::animation::Motion;
use renku_mission_control::animation::{
    AddedWorkspaceTracker, MissionTimeline, TimelinePhase, TimelinePose, WorkspaceSlideTimeline,
    drag_ghost_target_size, selection_highlight_alpha,
};
use renku_mission_control::bridge::{self, DesktopMetrics, NativeWindowInfo};
use renku_mission_control::expose_layout::{
    ExposeConfig, ExposeSlot, NavDirection, Rect, WindowCardInput, navigate_slots,
    solve_expose_layout, solve_quick_zoom_rect,
};
use renku_mission_control::i18n::Catalog;
use renku_mission_control::live_refresh::{
    LiveRefreshSchedule, LiveRefreshWorker, sampled_bgra_hash, should_capture_sync_on_wake,
};
use renku_mission_control::workspaces::{
    StripDropTarget, SwitchDirection, WorkspaceGrid, WorkspaceStripLayout,
    compute_workspace_strip_for_scale, hit_test_strip_drop, shift_workspace_mask_after_removal,
    slide_vector_for_transition, step_workspace,
};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

pub struct MissionControlView {
    pub platform: std::rc::Rc<gpui_renku::RenkuPlatform>,
    pub palette: Palette,
    pub force_dark: Option<bool>,
    pub grid_override: Option<WorkspaceGrid>,
    pub resident_mode: bool,
    pub live_compositor_zoom: bool,
    pub pending_compositor_clear: Option<(u32, u8)>,
    pub is_hidden: bool,
    pub force_initial_live_refresh: bool,
    pub live_pump_gen: u64,
    pub capture_session: bridge::PreviewCaptureSession,
    pub team_icon_cache: HashMap<i32, Option<Arc<RenderImage>>>,
    pub catalog: Catalog,
    pub metrics: DesktopMetrics,
    pub grid: WorkspaceGrid,
    pub active_workspace: usize,
    pub windows_by_ws: Vec<Vec<NativeWindowInfo>>,
    pub visuals: HashMap<i32, WindowVisual>,
    pub wallpapers_by_ws: HashMap<usize, Arc<RenderImage>>,
    pub bg_rgb_by_ws: HashMap<usize, u32>,
    pub deskbar: Option<(Arc<RenderImage>, Rect)>,
    pub pending_switch_ws: Option<(usize, u64)>,
    pub switch_gen: u64,
    pub slots: Vec<ExposeSlot>,
    pub strip_layout: WorkspaceStripLayout,
    pub selected_idx: Option<usize>,
    pub hovered_token: Option<i32>,
    pub hovered_ws: Option<usize>,
    pub quick_zoom_token: Option<i32>,
    pub quick_zoom_hires: Option<(i32, Arc<RenderImage>)>,
    pub added_ws: AddedWorkspaceTracker,
    pub drag: Option<DragState>,
    pub timeline: MissionTimeline,
    pub pose: TimelinePose,
    pub slide: Option<WorkspaceSlideState>,
    pub scroll_swipe_accum: f32,
    pub last_swipe_at: Instant,
    pub last_frame_at: Instant,
    pub started_at: Instant,
    pub trace_enabled: bool,
    pub trace_frame: u32,
    pub focus_handle: FocusHandle,
    pub reduce_motion: bool,
    pub dismiss_dispatched: bool,
    pub live_worker: LiveRefreshWorker,
    pub native_cleaned_up: bool,
    pub stale_images: Vec<Arc<RenderImage>>,
}

impl MissionControlView {
    /// Synchronously joins the live-refresh capture thread (destroying its
    /// owned `PreviewCaptureSession`/`BBitmap*`), removes the IPC filter, and
    /// releases `keep_window_previews` BEFORE `BApplication` tears down
    /// (eliminating CRIT-08 shutdown UAF).
    pub fn shutdown_native_resources(&mut self) {
        if self.native_cleaned_up {
            return;
        }
        self.native_cleaned_up = true;
        self.dismiss_dispatched = true;
        self.pending_compositor_clear = None;
        self.live_worker.shutdown();
        if self.live_compositor_zoom {
            bridge::clear_window_transforms(0);
        }
        bridge::uninstall_ipc_filter();
        bridge::keep_window_previews(false);
    }
}

impl Drop for MissionControlView {
    fn drop(&mut self) {
        self.shutdown_native_resources();
    }
}


impl MissionControlView {
    pub fn new(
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

        let initial_strip = compute_workspace_strip_for_scale(
            snapshot.metrics.screen.w,
            snapshot.metrics.screen.h,
            snapshot.grid,
            active_workspace,
            &[],
            palette.font_scale(),
        );
        let timeline = if config.start_hidden {
            MissionTimeline::new_immediate(initial_strip.strip_rect.h, true)
        } else {
            MissionTimeline::new(initial_strip.strip_rect.h, config.reduce_motion)
        };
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
        let mut team_icon_cache: HashMap<i32, Option<Arc<RenderImage>>> = HashMap::new();
        for vis in snapshot.visuals.values() {
            if vis.icon.is_some() {
                team_icon_cache
                    .entry(vis.info.team)
                    .or_insert_with(|| vis.icon.clone());
            }
        }

        let mut view = Self {
            platform: config.platform,
            palette,
            force_dark: config.force_dark,
            grid_override: config.grid_override,
            resident_mode: config.resident_mode,
            live_compositor_zoom: config.live_compositor_zoom,
            pending_compositor_clear: None,
            is_hidden: config.start_hidden,
            force_initial_live_refresh: false,
            live_pump_gen: 0,
            capture_session: bridge::PreviewCaptureSession::new(PREVIEW_MAX_W, PREVIEW_MAX_H),
            team_icon_cache,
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
            switch_gen: 0,
            slots: Vec::new(),
            strip_layout: initial_strip,
            selected_idx: None,
            hovered_token: None,
            hovered_ws: None,
            quick_zoom_token: None,
            quick_zoom_hires: None,
            added_ws: AddedWorkspaceTracker::new(),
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
            dismiss_dispatched: false,
            live_worker: LiveRefreshWorker::spawn(PREVIEW_MAX_W, PREVIEW_MAX_H),
            native_cleaned_up: false,
            stale_images: Vec::new(),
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

        // Install 0-Hz event-driven native IPC filter so F3 / Ctrl+Up toggle
        // open/close instantaneously and Ctrl+Left/Right routes into Exposé
        // only when visible (falling through to native slide while hidden).
        bridge::set_overlay_visible_ipc(!config.start_hidden);
        bridge::install_ipc_filter();
        cx.spawn_in(window, async move |this, cx| {
            loop {
                if bridge::poll_quit_ipc() {
                    let _ = this.update_in(cx, |view, _, cx| {
                        view.shutdown_native_resources();
                        cx.quit();
                    });
                    break;
                }
                if bridge::poll_dismiss_ipc() {
                    let res = this.update_in(cx, |view, window, cx| {
                        view.handle_toggle_ipc(window, cx);
                    });
                    if res.is_err() {
                        break;
                    }
                }
                if bridge::poll_quick_zoom_ipc() {
                    let res = this.update_in(cx, |view, _window, cx| {
                        if !view.is_hidden {
                            view.toggle_quick_zoom(None, cx);
                        }
                    });
                    if res.is_err() {
                        break;
                    }
                }
                while let Some((dx, dy)) = bridge::poll_workspace_switch_ipc() {
                    let Some(dir) = SwitchDirection::from_delta(dx, dy) else {
                        continue;
                    };
                    let res = this.update_in(cx, |view, window, cx| {
                        if !view.is_hidden {
                            view.step_workspace_dir(dir, window, cx);
                        }
                    });
                    if res.is_err() {
                        return;
                    }
                }
                let alive = this.update(cx, |view, _| !view.native_cleaned_up);
                if !matches!(alive, Ok(true)) {
                    break;
                }
                bridge::wait_for_ipc_event().await;
            }
        })
        .detach();

        if !config.start_hidden {
            if view.live_compositor_zoom {
                view.sync_compositor_transforms(if view.reduce_motion { 0 } else { 220 });
            } else {
                view.spawn_live_refresh_pump(window, cx);
            }
        }

        view
    }

    pub fn spawn_live_refresh_pump(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.live_pump_gen = self.live_pump_gen.wrapping_add(1);
        let my_gen = self.live_pump_gen;
        // Live background preview refresh pump: drives `view.live_worker` via
        // bounded channels while visible, and terminates immediately on hide
        // so resident standby consumes literal 0 Hz CPU.
        cx.spawn_in(window, async move |this, cx| {
            let mut schedule = LiveRefreshSchedule::new();
            loop {
                let tick_start = Instant::now();
                let mut total_windows = 0usize;
                let mut stop = false;

                let step_res = this.update_in(cx, |view, window, cx| {
                    if view.dismiss_dispatched
                        || view.native_cleaned_up
                        || view.is_hidden
                        || view.live_pump_gen != my_gen
                    {
                        stop = true;
                        return;
                    }
                    // 1. Apply any completed frames from the worker channel
                    let updates = view.live_worker.drain_updates();
                    if !updates.is_empty() && view.drag.is_none() {
                        let mut any_applied = false;
                        for upd in updates {
                            let Some(entry) = view.visuals.get_mut(&upd.token) else {
                                continue;
                            };
                            if entry.preview_hash == upd.hash {
                                continue;
                            }
                            let Some(img) = bgra_to_render_image(
                                upd.preview.width,
                                upd.preview.height,
                                upd.preview.bgra,
                            ) else {
                                continue;
                            };
                            entry.preview_w = upd.preview.width as f32;
                            entry.preview_h = upd.preview.height as f32;
                            entry.preview_hash = upd.hash;
                            if let Some(old_img) = entry.preview.replace(img) {
                                let _ = window.drop_image(old_img);
                            }
                            any_applied = true;
                        }
                        if any_applied {
                            cx.notify();
                        }
                    }

                    // 2. Enqueue the next round-robin batch when not animating/dragging
                    // (or allow a single parallel first-pass burst right after resident
                    // wake so cached previews refresh in parallel during the enter glide).
                    let is_initial_burst = view.force_initial_live_refresh;
                    let can_submit = LiveRefreshSchedule::should_submit_batch(
                        view.timeline.is_animating(),
                        view.slide.is_some() || view.pending_switch_ws.is_some(),
                        view.drag.is_some(),
                        view.dismiss_dispatched,
                        is_initial_burst,
                    );
                    if can_submit {
                        if is_initial_burst {
                            view.force_initial_live_refresh = false;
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
                        let batch_limit = if is_initial_burst {
                            total_windows.clamp(LIVE_REFRESH_MAX_BATCH, 8)
                        } else {
                            LIVE_REFRESH_MAX_BATCH
                        };
                        let batch: Vec<(i32, u64)> = schedule
                            .next_batch(&live_tokens, batch_limit)
                            .into_iter()
                            .map(|tok| {
                                let prev_hash = view
                                    .visuals
                                    .get(&tok)
                                    .map(|v| v.preview_hash)
                                    .unwrap_or(0);
                                (tok, prev_hash)
                            })
                            .collect();
                        let _ = view.live_worker.try_submit(batch);
                    }
                });
                if step_res.is_err() || stop {
                    break;
                }

                let target_ms = LiveRefreshSchedule::tick_interval_ms(total_windows);
                let target = Duration::from_millis(target_ms);
                let wait = target
                    .saturating_sub(tick_start.elapsed())
                    .max(Duration::from_millis(16));
                cx.background_executor().timer(wait).await;
            }
        })
        .detach();
    }

    pub fn handle_toggle_ipc(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_hidden {
            self.reopen_from_hidden(window, cx);
        } else if !matches!(
            self.timeline.phase(),
            TimelinePhase::Exiting { .. } | TimelinePhase::Dismissed { .. }
        ) {
            self.begin_exit(None, window, cx);
        }
    }

    pub fn enter_hidden_standby(&mut self, window: &mut Window) {
        self.is_hidden = true;
        self.pending_compositor_clear = None;
        self.force_initial_live_refresh = false;
        self.dismiss_dispatched = false;
        self.drag = None;
        self.slide = None;
        self.added_ws.clear();
        self.pending_switch_ws = None;
        self.hovered_token = None;
        self.hovered_ws = None;
        self.quick_zoom_token = None;
        if let Some((_, img)) = self.quick_zoom_hires.take() {
            self.stale_images.push(img);
        }
        self.live_pump_gen = self.live_pump_gen.wrapping_add(1);
        let _ = self.live_worker.drain_updates();
        if self.live_compositor_zoom {
            bridge::clear_window_transforms(0);
        }
        bridge::set_overlay_visible_ipc(false);
        bridge::keep_window_previews(false);
        self.platform.set_window_visible(window.window_handle(), false);
    }

    pub fn reopen_from_hidden(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let t_wake = Instant::now();
        let theme = HaikuTheme::from_system();
        self.palette = Palette::from_theme(&theme, self.force_dark);

        let prev_screen = self.metrics.screen;
        let updated_metrics = bridge::query_desktop_metrics();
        let screen_changed = (updated_metrics.screen.w - prev_screen.w).abs() >= 1.0
            || (updated_metrics.screen.h - prev_screen.h).abs() >= 1.0;
        if screen_changed {
            for (_, wp) in self.wallpapers_by_ws.drain() {
                self.stale_images.push(wp);
            }
            if let Some((db_img, _)) = self.deskbar.take() {
                self.stale_images.push(db_img);
            }
            self.apply_screen_resize_if_needed(prev_screen, updated_metrics, window);
        } else {
            self.metrics = updated_metrics;
        }

        let (live_grid, live_active) = bridge::workspace_layout();
        self.grid = self.grid_override.unwrap_or(live_grid);
        let workspace_count = self.grid.total();
        self.active_workspace = live_active.min(workspace_count.saturating_sub(1));

        if !self.live_compositor_zoom {
            bridge::keep_window_previews(true);

            // Reuse the cached wallpaper for this workspace in 0 ms (avoiding the
            // 5.18M-pixel CPU downscale on every F3 press); capture only if absent
            // or if the workspace solid background color changed.
            let prev_bg = self.bg_rgb_by_ws.insert(
                self.active_workspace,
                self.metrics.desktop_bg_rgb,
            );
            let bg_changed = prev_bg.is_some_and(|old| old != self.metrics.desktop_bg_rgb);
            if (bg_changed || !self.wallpapers_by_ws.contains_key(&self.active_workspace))
                && let Some(wp) = bridge::capture_special_window(false, 1280, 800)
                    .and_then(|(c, _)| bgra_to_render_image(c.width, c.height, c.bgra))
                && let Some(old_wp) = self.wallpapers_by_ws.insert(self.active_workspace, wp)
            {
                self.stale_images.push(old_wp);
            }
            if self.deskbar.is_none()
                && let Some((db_img, db_rect)) = bridge::capture_special_window(true, 1280, 120)
                    .and_then(|(c, r)| bgra_to_render_image(c.width, c.height, c.bgra).map(|i| (i, r)))
            {
                self.deskbar = Some((db_img, db_rect));
            }
        }

        // Refresh window list with zero-blocking wake: in live compositor zoom
        // mode, zero preview captures are needed (app_server scales live
        // WindowBuffers directly!); in overlay mode, reuse cached previews in
        // 0 ms and cap new sync captures at 2.
        let mut old_visuals = std::mem::take(&mut self.visuals);
        let mut windows_by_ws: Vec<Vec<NativeWindowInfo>> = Vec::with_capacity(workspace_count);
        let mut sync_captures = 0usize;
        for ws in 0..workspace_count {
            let list = if ws < live_grid.total() {
                bridge::list_windows(ws as i32)
            } else {
                Vec::new()
            };
            let is_active_ws = ws == self.active_workspace;
            for win in &list {
                if self.visuals.contains_key(&win.token) {
                    continue;
                }
                let prev = old_visuals.remove(&win.token);
                let icon = if is_active_ws {
                    self.team_icon_cache
                        .entry(win.team)
                        .or_insert_with(|| {
                            bridge::load_team_icon_bgra(win.team, 24)
                                .and_then(|bytes| bgra_to_render_image(24, 24, bytes))
                        })
                        .clone()
                } else {
                    prev.as_ref().and_then(|v| v.icon.clone())
                };

                let has_cached_preview = prev.as_ref().is_some_and(|v| v.preview.is_some());
                let (preview, pw, ph, preview_hash) = if self.live_compositor_zoom {
                    (None, win.frame.w.max(240.0), win.frame.h.max(160.0), 0)
                } else if is_active_ws
                    && should_capture_sync_on_wake(has_cached_preview, sync_captures)
                {
                    sync_captures += 1;
                    if let Some(cap) = self.capture_session.capture(win.token) {
                        let hash = sampled_bgra_hash(cap.width, cap.height, &cap.bgra);
                        let w = cap.width as f32;
                        let h = cap.height as f32;
                        (bgra_to_render_image(cap.width, cap.height, cap.bgra), w, h, hash)
                    } else {
                        (None, win.frame.w.max(240.0), win.frame.h.max(160.0), 0)
                    }
                } else if let Some(prev_vis) = prev {
                    (prev_vis.preview, prev_vis.preview_w, prev_vis.preview_h, prev_vis.preview_hash)
                } else {
                    (None, win.frame.w.max(240.0), win.frame.h.max(160.0), 0)
                };

                self.visuals.insert(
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
        // Release atlas tiles for any windows that closed while hidden.
        for (_, stale) in old_visuals {
            if let Some(img) = stale.preview {
                self.stale_images.push(img);
            }
        }
        self.windows_by_ws = windows_by_ws;

        self.recompute_layouts();
        self.selected_idx = if self.slots.is_empty() {
            None
        } else {
            self.slots
                .iter()
                .position(|s| {
                    self.visuals
                        .get(&s.token)
                        .is_some_and(|v| v.info.is_active)
                })
                .or(Some(0))
        };
        self.hovered_token = None;
        self.hovered_ws = None;
        self.quick_zoom_token = None;
        if let Some((_, img)) = self.quick_zoom_hires.take() {
            self.stale_images.push(img);
        }
        self.drag = None;
        self.slide = None;
        self.added_ws.clear();
        self.pending_compositor_clear = None;
        self.dismiss_dispatched = false;
        self.is_hidden = false;

        // GPU, shaders, and window are already warm — start gliding on Frame 1
        // with zero warmup hold!
        self.timeline =
            MissionTimeline::new_immediate(self.strip_layout.strip_rect.h, self.reduce_motion);
        self.pose = self.timeline.current_pose();
        self.started_at = t_wake;
        self.last_frame_at = Instant::now() - Duration::from_millis(16);
        self.trace_frame = 0;

        bridge::set_overlay_visible_ipc(true);
        self.platform.set_window_visible(window.window_handle(), true);
        if self.live_compositor_zoom {
            self.sync_compositor_transforms(if self.reduce_motion { 0 } else { 220 });
        } else {
            self.force_initial_live_refresh = true;
            self.spawn_live_refresh_pump(window, cx);
        }
        window.focus(&self.focus_handle, cx);
        cx.notify();

        if self.trace_enabled {
            eprintln!(
                "[mc-trace] resident-wake ready in {:.1}ms (cached_wp={} wins={} sync_cap={} live_comp={})",
                t_wake.elapsed().as_secs_f64() * 1000.0,
                self.wallpapers_by_ws.contains_key(&self.active_workspace),
                self.slots.len(),
                sync_captures,
                self.live_compositor_zoom,
            );
        }
    }

    fn recompute_layouts(&mut self) {
        let sw = self.metrics.screen.w;
        let sh = self.metrics.screen.h;
        let font_scale = self.palette.font_scale();

        let mini_lists: Vec<Vec<(Rect, bool)>> = self
            .windows_by_ws
            .iter()
            .map(|list| list.iter().map(|w| (w.frame, w.is_active)).collect())
            .collect();
        self.strip_layout = compute_workspace_strip_for_scale(
            sw,
            sh,
            self.grid,
            self.active_workspace,
            &mini_lists,
            font_scale,
        );

        let viewport = self.expose_viewport();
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

        self.slots = solve_expose_layout(&inputs, viewport, ExposeConfig::for_font_scale(font_scale));
        if let Some(sel) = self.selected_idx
            && sel >= self.slots.len()
        {
            self.selected_idx = if self.slots.is_empty() { None } else { Some(0) };
        }
    }

    pub fn expose_viewport(&self) -> Rect {
        let strip_h = self.strip_layout.strip_rect.h;
        let hint_reserve_h = (36.0 * self.palette.font_scale()).round();
        Rect::new(
            0.0,
            strip_h,
            self.metrics.screen.w,
            (self.metrics.screen.h - strip_h - hint_reserve_h).max(200.0),
        )
    }

    pub fn quick_zoom_rect(&self, token: i32) -> Option<Rect> {
        let vis = self.visuals.get(&token)?;
        Some(solve_quick_zoom_rect(
            vis.preview_w.max(vis.info.frame.w),
            vis.preview_h.max(vis.info.frame.h),
            self.expose_viewport(),
        ))
    }

    pub fn build_compositor_transforms(&self) -> Vec<bridge::WindowTransformSpec> {
        let dragging_token = self.drag.as_ref().filter(|d| d.active).map(|d| d.token);
        let mut specs = Vec::with_capacity(self.slots.len());
        for slot in &self.slots {
            let Some(vis) = self.visuals.get(&slot.token) else {
                continue;
            };
            if vis.info.is_minimized {
                continue;
            }
            let (target, alpha, z_order) = if self.quick_zoom_token == Some(slot.token) {
                (
                    self.quick_zoom_rect(slot.token).unwrap_or(slot.slot_rect),
                    255u8,
                    100i32,
                )
            } else if self.quick_zoom_token.is_some() {
                (slot.slot_rect, 96u8, 0i32)
            } else {
                let a = if dragging_token == Some(slot.token) {
                    90u8
                } else {
                    255u8
                };
                let z = if self.hovered_token == Some(slot.token) {
                    10i32
                } else {
                    0i32
                };
                (slot.slot_rect, a, z)
            };
            specs.push(bridge::WindowTransformSpec {
                token: slot.token,
                target,
                alpha,
                z_order,
            });
        }
        specs
    }

    pub fn sync_compositor_transforms(&self, duration_ms: u32) {
        if !self.live_compositor_zoom || self.is_hidden {
            return;
        }
        let specs = self.build_compositor_transforms();
        let _ = bridge::set_window_transforms(&specs, duration_ms);
    }

    pub fn clear_quick_zoom(&mut self, cx: &mut Context<Self>) {
        if self.quick_zoom_token.is_none() && self.quick_zoom_hires.is_none() {
            return;
        }
        self.quick_zoom_token = None;
        if let Some((_, img)) = self.quick_zoom_hires.take() {
            self.stale_images.push(img);
        }
        self.sync_compositor_transforms(if self.reduce_motion { 0 } else { 180 });
        cx.notify();
    }

    pub fn set_quick_zoom_token(&mut self, token: i32, cx: &mut Context<Self>) {
        let Some(slot_idx) = self.slots.iter().position(|s| s.token == token) else {
            self.clear_quick_zoom(cx);
            return;
        };
        self.selected_idx = Some(slot_idx);
        self.drag = None;
        self.quick_zoom_token = Some(token);
        if self.live_compositor_zoom {
            self.sync_compositor_transforms(if self.reduce_motion { 0 } else { 180 });
        } else if self.quick_zoom_hires.as_ref().is_none_or(|(t, _)| *t != token) {
            if let Some((_, old)) = self.quick_zoom_hires.take() {
                self.stale_images.push(old);
            }
            if let Some(cap) = bridge::capture_window_preview(token, 1600, 1040)
                && let Some(img) = bgra_to_render_image(cap.width, cap.height, cap.bgra)
            {
                self.quick_zoom_hires = Some((token, img));
            }
        }
        cx.notify();
    }

    pub fn toggle_quick_zoom(&mut self, token: Option<i32>, cx: &mut Context<Self>) {
        if self.quick_zoom_token.is_some()
            && (token.is_none() || token == self.quick_zoom_token)
        {
            self.clear_quick_zoom(cx);
            return;
        }
        let target = token
            .or(self.hovered_token)
            .or_else(|| self.selected_idx.and_then(|i| self.slots.get(i)).map(|s| s.token));
        if let Some(tok) = target {
            self.set_quick_zoom_token(tok, cx);
        }
    }

    pub fn active_highlight_alpha(&self) -> f32 {
        selection_highlight_alpha(self.pose.phase, self.slide.is_some())
    }

    /// Advances the 1-frame pre-exit delay so GPUI paints and presents a
    /// borderless frame (with the golden active-window rectangle gone) BEFORE
    /// triggering the compositor Exposé-out zoom animation.
    pub fn step_pending_compositor_clear(&mut self) {
        if let Some((duration_ms, delay_frames)) = self.pending_compositor_clear {
            if delay_frames > 0 {
                self.pending_compositor_clear = Some((duration_ms, delay_frames - 1));
            } else {
                self.pending_compositor_clear = None;
                if self.live_compositor_zoom {
                    bridge::clear_window_transforms(duration_ms);
                }
            }
        }
    }

    pub fn begin_exit(&mut self, focus_token: Option<i32>, window: &mut Window, cx: &mut Context<Self>) {
        self.drag = None;
        self.quick_zoom_token = None;
        if let Some((_, img)) = self.quick_zoom_hires.take() {
            self.stale_images.push(img);
        }
        self.added_ws.clear();
        self.switch_gen = self.switch_gen.wrapping_add(1);
        self.pending_switch_ws = None;
        // Raise & unminimize the clicked target window NOW while Mission Control
        // covers the desktop, and immediately drop the selection rectangle
        // (`Exiting` pose) BEFORE starting the compositor Exposé-out zoom!
        if let Some(tok) = focus_token {
            bridge::focus_window(tok, self.active_workspace);
        }
        self.timeline.start_exit(focus_token);
        self.pose = self.timeline.current_pose();
        self.last_frame_at = Instant::now();
        if self.live_compositor_zoom {
            if self.reduce_motion {
                self.pending_compositor_clear = None;
                bridge::clear_window_transforms(0);
            } else {
                // Present 1 borderless frame first so the golden selection
                // rectangle disappears visibly before Exposé-out zoom starts.
                self.pending_compositor_clear = Some((150, 1));
            }
        }
        if self.reduce_motion {
            self.pose = self.timeline.advance(0.0);
            self.finish_dismiss_if_ready(window, cx);
        }
        cx.notify();
    }

    pub fn finish_dismiss_if_ready(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.dismiss_dispatched {
            return;
        }
        if let TimelinePhase::Dismissed { focus_token } = self.pose.phase {
            if let Some(tok) = focus_token {
                bridge::focus_window(tok, self.active_workspace);
            }
            if self.resident_mode {
                self.enter_hidden_standby(window);
            } else {
                self.dismiss_dispatched = true;
                self.shutdown_native_resources();
                cx.quit();
            }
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

    pub fn sync_viewport_size(&mut self, window: &Window) {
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

    pub fn switch_workspace(&mut self, ws: usize, window: &mut Window, cx: &mut Context<Self>) {
        if ws >= self.grid.total() || ws == self.active_workspace {
            return;
        }
        self.clear_quick_zoom(cx);
        self.added_ws.clear();
        let from_ws = self.active_workspace;
        let mut outgoing_slots = self.slots.clone();
        let outgoing_wallpaper = self.wallpapers_by_ws.get(&from_ws).cloned();
        let outgoing_bg_rgb = self
            .bg_rgb_by_ws
            .get(&from_ws)
            .copied()
            .unwrap_or(self.metrics.desktop_bg_rgb);
        let prev_screen = self.metrics.screen;

        // Sync target workspace display mode before activating so sliding
        // inside Mission Control never triggers a hardware display modeset.
        if self.live_compositor_zoom {
            bridge::clear_window_transforms(0);
        }
        bridge::sync_workspace_mode(from_ws, ws);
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

        let has_cached_wp = self.live_compositor_zoom || self.wallpapers_by_ws.contains_key(&ws);
        let needs_window_capture = !self.live_compositor_zoom
            && self.windows_by_ws.get(ws).is_some_and(|list| {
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
        self.switch_gen = self.switch_gen.wrapping_add(1);
        let switch_token = self.switch_gen;
        self.pending_switch_ws = Some((ws, switch_token));
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(35))
                .await;
            let _ = this.update_in(cx, |view, window, cx| {
                if view.pending_switch_ws != Some((ws, switch_token)) || ws >= view.grid.total() {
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
        if !self.live_compositor_zoom
            && !self.wallpapers_by_ws.contains_key(&ws)
            && let Some(wp) = bridge::capture_special_window(false, 1280, 800)
                .and_then(|(c, _)| bgra_to_render_image(c.width, c.height, c.bgra))
        {
            self.wallpapers_by_ws.insert(ws, wp);
        }

        // Capture any newly available live previews and lazy team icons for this workspace.
        if let Some(list) = self.windows_by_ws.get(ws) {
            for win in list {
                let (needs_preview, needs_icon) = self
                    .visuals
                    .get(&win.token)
                    .map(|v| (!self.live_compositor_zoom && v.preview.is_none(), v.icon.is_none()))
                    .unwrap_or((false, false));
                if needs_icon && let Some(entry) = self.visuals.get_mut(&win.token) {
                    entry.icon = self
                        .team_icon_cache
                        .entry(win.team)
                        .or_insert_with(|| {
                            bridge::load_team_icon_bgra(win.team, 24)
                                .and_then(|bytes| bgra_to_render_image(24, 24, bytes))
                        })
                        .clone();
                }
                if needs_preview
                    && let Some(cap) = self.capture_session.capture(win.token)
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
        if self.live_compositor_zoom {
            self.slide = None;
            self.sync_compositor_transforms(if self.reduce_motion { 0 } else { 180 });
        } else if self.reduce_motion {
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

    pub fn step_workspace_dir(
        &mut self,
        dir: SwitchDirection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.added_ws.clear();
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

    pub fn on_scroll(&mut self, event: &ScrollEvent, window: &mut Window, cx: &mut Context<Self>) {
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

    pub fn resize_grid(&mut self, new_cols: usize, new_rows: usize, cx: &mut Context<Self>) -> bool {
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
        self.switch_gen = self.switch_gen.wrapping_add(1);
        self.pending_switch_ws = None;
        if let Some(slide) = self.slide.take()
            && let Some(wp) = slide.outgoing_wallpaper
            && !self.wallpapers_by_ws.values().any(|v| Arc::ptr_eq(v, &wp))
        {
            self.stale_images.push(wp);
        }
        let old_total = self.grid.total();
        let new_total = next.total();

        // Migrate any windows beyond the new total onto the last surviving workspace,
        // avoiding duplicate entries for sticky multi-workspace windows.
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
                        if !self.windows_by_ws[fallback].iter().any(|w| w.token == win.token) {
                            self.windows_by_ws[fallback].push(win);
                        }
                    }
                }
            }
            self.windows_by_ws.truncate(new_total);
            let evicted_wp: Vec<Arc<RenderImage>> = self
                .wallpapers_by_ws
                .iter()
                .filter(|&(&idx, _)| idx >= new_total)
                .map(|(_, img)| Arc::clone(img))
                .collect();
            self.stale_images.extend(evicted_wp);
            self.wallpapers_by_ws.retain(|&idx, _| idx < new_total);
            self.bg_rgb_by_ws.retain(|&idx, _| idx < new_total);
        } else {
            self.windows_by_ws.resize_with(new_total, Vec::new);
        }
        self.added_ws.record_resize(old_total, new_total);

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

    pub fn add_column(&mut self, cx: &mut Context<Self>) -> Option<usize> {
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

    pub fn remove_empty_workspace(&mut self, ws: usize, cx: &mut Context<Self>) {
        if self.grid.rows != 1 || self.grid.columns <= 1 || ws >= self.grid.total() {
            return;
        }
        if !self.windows_by_ws[ws].is_empty() {
            return;
        }
        self.added_ws.clear();
        self.switch_gen = self.switch_gen.wrapping_add(1);
        self.pending_switch_ws = None;
        if let Some(slide) = self.slide.take()
            && let Some(wp) = slide.outgoing_wallpaper
            && !self.wallpapers_by_ws.values().any(|v| Arc::ptr_eq(v, &wp))
        {
            self.stale_images.push(wp);
        }
        let total = self.grid.total();
        // Compute exact shifted workspace bitmasks once per affected token
        // (preserving bits < ws and shifting bits > ws down by 1) so sticky
        // windows spanning both sides of `ws` keep all surviving workspaces.
        let mut shifted_masks: HashMap<i32, u32> = HashMap::new();
        for (src_ws, list) in self
            .windows_by_ws
            .iter()
            .enumerate()
            .take(total)
            .skip(ws + 1)
        {
            for win in list {
                if shifted_masks.contains_key(&win.token) {
                    continue;
                }
                let old_mask = self
                    .visuals
                    .get(&win.token)
                    .map(|v| v.info.workspaces)
                    .filter(|&m| m != 0)
                    .unwrap_or(win.workspaces);
                let mut new_mask = shift_workspace_mask_after_removal(old_mask, ws);
                if new_mask == 0 {
                    new_mask = 1u32 << ((src_ws - 1) as u32);
                }
                bridge::set_window_workspaces(win.token, new_mask);
                shifted_masks.insert(win.token, new_mask);
            }
        }
        self.windows_by_ws.remove(ws);
        for (&token, &new_mask) in &shifted_masks {
            if let Some(vis) = self.visuals.get_mut(&token) {
                vis.info.workspaces = new_mask;
            }
        }
        for list in &mut self.windows_by_ws {
            for win in list {
                if let Some(&new_mask) = shifted_masks.get(&win.token) {
                    win.workspaces = new_mask;
                }
            }
        }
        // Remap cached wallpapers & background colors after workspace index shift
        let mut stale_wp = Vec::new();
        self.wallpapers_by_ws = std::mem::take(&mut self.wallpapers_by_ws)
            .into_iter()
            .filter_map(|(k, v)| {
                if k == ws {
                    stale_wp.push(v);
                    None
                } else if k > ws {
                    Some((k - 1, v))
                } else {
                    Some((k, v))
                }
            })
            .collect();
        self.stale_images.extend(stale_wp);
        self.bg_rgb_by_ws = std::mem::take(&mut self.bg_rgb_by_ws)
            .into_iter()
            .filter_map(|(k, v)| {
                if k == ws {
                    None
                } else if k > ws {
                    Some((k - 1, v))
                } else {
                    Some((k, v))
                }
            })
            .collect();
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
        self.sync_compositor_transforms(if self.reduce_motion { 0 } else { 180 });
        cx.notify();
    }

    pub fn move_window_card(&mut self, token: i32, target_ws: usize, cx: &mut Context<Self>) {
        if target_ws >= self.grid.total() || target_ws == self.active_workspace {
            return;
        }
        bridge::move_window_to_workspace(token, target_ws);

        // Remove from ALL workspaces so sticky multi-workspace windows never duplicate.
        let mut extracted: Option<NativeWindowInfo> = None;
        for list in &mut self.windows_by_ws {
            if let Some(pos) = list.iter().position(|w| w.token == token) {
                let removed = list.remove(pos);
                if extracted.is_none() {
                    extracted = Some(removed);
                }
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
        self.sync_compositor_transforms(if self.reduce_motion { 0 } else { 180 });
        cx.notify();
    }

    pub fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        let mods = event.keystroke.modifiers;
        let ctrl = mods.control && !mods.alt && !mods.platform;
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
                    if self.grid.rows > 1 && self.active_workspace / self.grid.columns > 0 {
                        self.step_workspace_dir(SwitchDirection::Up, window, cx);
                    } else {
                        self.begin_exit(None, window, cx);
                    }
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
            "escape" => {
                if self.quick_zoom_token.is_some() {
                    self.clear_quick_zoom(cx);
                } else {
                    self.begin_exit(None, window, cx);
                }
            }
            "f3" => {
                self.begin_exit(None, window, cx);
            }
            "enter" => {
                let tok = self.quick_zoom_token.or_else(|| {
                    self.selected_idx
                        .and_then(|i| self.slots.get(i))
                        .map(|s| s.token)
                });
                self.begin_exit(tok, window, cx);
            }
            "space" => {
                let target = self
                    .hovered_token
                    .or_else(|| self.selected_idx.and_then(|i| self.slots.get(i)).map(|s| s.token));
                self.toggle_quick_zoom(target, cx);
            }
            "left" | "right" | "up" | "down" | "tab" => {
                let dir = match key {
                    "left" => NavDirection::Left,
                    "right" => NavDirection::Right,
                    "up" => NavDirection::Up,
                    "down" => NavDirection::Down,
                    _ if event.keystroke.modifiers.shift => NavDirection::Prev,
                    _ => NavDirection::Next,
                };
                self.selected_idx = navigate_slots(&self.slots, self.selected_idx, dir);
                if self.quick_zoom_token.is_some()
                    && let Some(tok) = self
                        .selected_idx
                        .and_then(|i| self.slots.get(i))
                        .map(|s| s.token)
                {
                    self.set_quick_zoom_token(tok, cx);
                } else {
                    cx.notify();
                }
            }
            k if k.len() == 1 => {
                if !mods.control
                    && !mods.alt
                    && !mods.platform
                    && let Some(d) = k.chars().next().and_then(|c| c.to_digit(10))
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

    pub fn on_mouse_move(&mut self, event: &MouseMoveEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let mut just_activated = false;
        let mut needs_notify = false;
        {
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
                    just_activated = true;
                    if drag.preview.is_none()
                        && let Some(cap) = bridge::capture_window_preview(drag.token, 260, 180)
                        && let Some(img) = bgra_to_render_image(cap.width, cap.height, cap.bgra)
                    {
                        drag.preview = Some(img);
                    }
                }
            }
            if drag.active {
                let prev_over = drag.drop_target.is_some();
                drag.drop_target = hit_test_strip_drop(&self.strip_layout, mx, my);
                let now_over = drag.drop_target.is_some();
                if now_over != prev_over {
                    let target = drag_ghost_target_size(drag.preview_w, drag.preview_h, now_over);
                    let motion = if self.reduce_motion {
                        Motion::instant()
                    } else {
                        Motion::interactive()
                    };
                    drag.ghost_size.animate_to(target, motion);
                }
                needs_notify = true;
            }
        }
        if just_activated && self.live_compositor_zoom {
            self.sync_compositor_transforms(0);
        }
        if needs_notify {
            cx.notify();
        }
    }

    pub fn on_mouse_up(&mut self, _event: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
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
                    if self.live_compositor_zoom {
                        self.sync_compositor_transforms(0);
                    }
                    cx.notify();
                }
            }
        } else {
            // Simple click on window card -> focus window with smooth exit morph!
            self.begin_exit(Some(drag.token), window, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{
        AppContext, Application, Bounds, Keystroke, Modifiers, MouseButton, MouseDownEvent,
        PlatformInput, Point, ScrollSource, TouchPhase, WindowBounds, WindowOptions, point, px, size,
    };
    use gpui_renku::RenkuPlatform;

    fn dummy_render_image() -> Arc<RenderImage> {
        bgra_to_render_image(2, 2, vec![0x88; 16]).expect("2x2 BGRA image must be valid")
    }

    fn make_window(
        token: i32,
        workspaces: u32,
        frame: Rect,
        is_active: bool,
        title: &str,
    ) -> NativeWindowInfo {
        NativeWindowInfo {
            token,
            team: token * 10,
            workspaces,
            frame,
            is_minimized: false,
            is_active,
            title: title.to_string(),
            app_name: format!("App{token}"),
        }
    }

    fn make_snapshot(
        grid: WorkspaceGrid,
        active_workspace: usize,
        windows_by_ws: Vec<Vec<NativeWindowInfo>>,
    ) -> InitialSnapshot {
        let mut visuals = HashMap::new();
        for list in &windows_by_ws {
            for win in list {
                visuals.entry(win.token).or_insert_with(|| WindowVisual {
                    info: win.clone(),
                    preview: Some(dummy_render_image()),
                    preview_w: win.frame.w.max(240.0),
                    preview_h: win.frame.h.max(160.0),
                    preview_hash: win.token as u64,
                    icon: None,
                });
            }
        }
        InitialSnapshot {
            metrics: DesktopMetrics {
                screen: Rect::new(0.0, 0.0, 1280.0, 800.0),
                deskbar: Some(Rect::new(0.0, 768.0, 1280.0, 32.0)),
                desktop_bg_rgb: 0x336698,
            },
            grid,
            active_workspace,
            windows_by_ws,
            visuals,
            wallpaper: Some(dummy_render_image()),
            deskbar: None,
        }
    }

    fn key_down(key: &str, modifiers: Modifiers) -> PlatformInput {
        PlatformInput::KeyDown(KeyDownEvent {
            keystroke: Keystroke {
                modifiers,
                key: key.to_string(),
                key_char: None,
            },
            is_held: false,
            prefer_character_input: false,
        })
    }

    fn mouse_down(button: MouseButton, x: f32, y: f32) -> PlatformInput {
        PlatformInput::MouseDown(MouseDownEvent {
            button,
            position: Point::new(px(x), px(y)),
            modifiers: Modifiers::default(),
            click_count: 1,
            first_mouse: false,
        })
    }

    fn mouse_move(pressed: Option<MouseButton>, x: f32, y: f32) -> PlatformInput {
        PlatformInput::MouseMove(MouseMoveEvent {
            position: Point::new(px(x), px(y)),
            pressed_button: pressed,
            modifiers: Modifiers::default(),
        })
    }

    fn mouse_up(button: MouseButton, x: f32, y: f32) -> PlatformInput {
        PlatformInput::MouseUp(MouseUpEvent {
            button,
            position: Point::new(px(x), px(y)),
            modifiers: Modifiers::default(),
            click_count: 1,
        })
    }

    fn scroll_horizontal(x: f32, y: f32, delta_x_lines: f32) -> PlatformInput {
        PlatformInput::Scroll(ScrollEvent {
            position: Point::new(px(x), px(y)),
            delta: ScrollDelta::Lines(Point::new(delta_x_lines, 0.0)),
            modifiers: Modifiers::default(),
            touch_phase: TouchPhase::Moved,
            source: ScrollSource::Pointer,
        })
    }

    fn settle_open(view: &mut MissionControlView) {
        view.timeline = MissionTimeline::new_immediate(view.strip_layout.strip_rect.h, false);
        for _ in 0..20 {
            view.pose = view.timeline.advance(0.032);
        }
        view.slide = None;
        assert_eq!(view.timeline.phase(), TimelinePhase::Open);
    }

    fn cache_all_wallpapers(view: &mut MissionControlView) {
        let wp = dummy_render_image();
        for ws in 0..view.grid.total() {
            view.wallpapers_by_ws.entry(ws).or_insert_with(|| Arc::clone(&wp));
        }
    }

    fn run_headless_view_test(
        snapshot: InitialSnapshot,
        body: impl FnOnce(gpui::WindowHandle<MissionControlView>, gpui::AnyWindowHandle, &mut gpui::AsyncApp)
            + 'static,
    ) {
        let platform = RenkuPlatform::new_headless_software(2);
        let platform_for_view = platform.clone();
        let passed = std::rc::Rc::new(std::cell::Cell::new(false));
        let passed_app = passed.clone();

        Application::with_platform(platform).run(move |cx| {
            let screen = snapshot.metrics.screen;
            let bounds = Bounds::new(point(px(0.0), px(0.0)), size(px(screen.w), px(screen.h)));
            let open_task = cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    titlebar: None,
                    ..Default::default()
                },
                move |window, cx| {
                    let theme = HaikuTheme::dark();
                    let catalog = Catalog::for_locale("en");
                    let cfg = MissionControlConfig {
                        platform: platform_for_view,
                        force_dark: Some(true),
                        reduce_motion: false,
                        initial_workspace: None,
                        grid_override: None,
                        resident_mode: false,
                        start_hidden: false,
                        live_compositor_zoom: false,
                    };
                    cx.new(|cx| {
                        let mut view =
                            MissionControlView::new(snapshot, theme, catalog, cfg, window, cx);
                        cache_all_wallpapers(&mut view);
                        settle_open(&mut view);
                        view
                    })
                },
            );

            let passed_win = passed_app.clone();
            cx.spawn(async move |cx| {
                let handle = open_task.await.expect("headless MissionControl window must open");
                let any_win: gpui::AnyWindowHandle = handle.into();
                body(handle, any_win, cx);
                let _ = handle.update(cx, |view, _, _| view.shutdown_native_resources());
                passed_win.set(true);
                cx.update(|cx| cx.quit());
            })
            .detach();
        });

        assert!(passed.get(), "headless GPUI test closure did not complete");
    }

    #[test]
    fn expose_keyboard_navigation_digit_modifiers_and_multirow_ctrl_up() {
        let w1 = make_window(101, 1 << 0, Rect::new(80.0, 140.0, 480.0, 260.0), true, "Terminal");
        let w2 = make_window(102, 1 << 0, Rect::new(640.0, 140.0, 480.0, 260.0), false, "StyledEdit");
        let w3 = make_window(103, 1 << 0, Rect::new(80.0, 440.0, 480.0, 260.0), false, "Mail");
        let w4 = make_window(104, 1 << 0, Rect::new(640.0, 440.0, 480.0, 260.0), false, "Tracker");
        let w5 = make_window(201, 1 << 2, Rect::new(200.0, 180.0, 520.0, 360.0), true, "WebPositive");
        let snapshot = make_snapshot(
            WorkspaceGrid::new(2, 2),
            0,
            vec![vec![w1, w2, w3, w4], vec![], vec![w5], vec![]],
        );

        run_headless_view_test(snapshot, |handle, any_win, cx| {
            let draw = |cx: &mut gpui::AsyncApp| {
                let _ = cx.update_window(any_win, |_, window, cx| {
                    let _ = window.draw(cx);
                });
            };
            let dispatch = |cx: &mut gpui::AsyncApp, ev: PlatformInput| {
                let _ = cx.update_window(any_win, |_, window, cx| {
                    window.dispatch_event(ev, cx);
                });
            };
            let reset_open = |cx: &mut gpui::AsyncApp| {
                let _ = handle.update(cx, |view, _, _| settle_open(view));
            };

            draw(cx);

            // 1. Arrow / Tab / Shift+Tab slot navigation + Enter / Space focus exit
            let initial_sel = handle.update(cx, |view, _, _| view.selected_idx).unwrap();
            assert_eq!(initial_sel, Some(0));

            dispatch(cx, key_down("right", Modifiers::default()));
            assert_eq!(handle.update(cx, |v, _, _| v.selected_idx).unwrap(), Some(1));

            dispatch(cx, key_down("left", Modifiers::default()));
            assert_eq!(handle.update(cx, |v, _, _| v.selected_idx).unwrap(), Some(0));

            dispatch(cx, key_down("down", Modifiers::default()));
            assert_eq!(handle.update(cx, |v, _, _| v.selected_idx).unwrap(), Some(2));

            dispatch(cx, key_down("up", Modifiers::default()));
            assert_eq!(handle.update(cx, |v, _, _| v.selected_idx).unwrap(), Some(0));

            dispatch(cx, key_down("tab", Modifiers::default()));
            assert_eq!(handle.update(cx, |v, _, _| v.selected_idx).unwrap(), Some(1));

            dispatch(
                cx,
                key_down(
                    "tab",
                    Modifiers {
                        shift: true,
                        ..Modifiers::default()
                    },
                ),
            );
            assert_eq!(handle.update(cx, |v, _, _| v.selected_idx).unwrap(), Some(0));

            let expected_tok0 = handle.update(cx, |v, _, _| v.slots[0].token).unwrap();
            dispatch(cx, key_down("enter", Modifiers::default()));
            assert_eq!(
                handle.update(cx, |v, _, _| v.timeline.phase()).unwrap(),
                TimelinePhase::Exiting {
                    focus_token: Some(expected_tok0)
                }
            );
            reset_open(cx);

            dispatch(cx, key_down("tab", Modifiers::default()));
            let expected_tok1 = handle.update(cx, |v, _, _| v.slots[1].token).unwrap();
            // Space toggles Quick-Zoom peek on the selected window (without dismissing!)
            dispatch(cx, key_down("space", Modifiers::default()));
            assert_eq!(
                handle.update(cx, |v, _, _| (v.quick_zoom_token, v.timeline.phase())).unwrap(),
                (Some(expected_tok1), TimelinePhase::Open)
            );
            // Arrow/Tab while zoomed cycles Quick-Zoom seamlessly to the next window
            dispatch(cx, key_down("tab", Modifiers::default()));
            let expected_tok2 = handle.update(cx, |v, _, _| v.slots[2].token).unwrap();
            assert_eq!(
                handle.update(cx, |v, _, _| v.quick_zoom_token).unwrap(),
                Some(expected_tok2)
            );
            // Escape while zoomed exits Quick-Zoom back to grid (stays Open!)
            dispatch(cx, key_down("escape", Modifiers::default()));
            assert_eq!(
                handle.update(cx, |v, _, _| (v.quick_zoom_token, v.timeline.phase())).unwrap(),
                (None, TimelinePhase::Open)
            );
            // Space again zooms in, Enter activates that zoomed window & exits
            dispatch(cx, key_down("space", Modifiers::default()));
            assert_eq!(
                handle.update(cx, |v, _, _| v.quick_zoom_token).unwrap(),
                Some(expected_tok2)
            );
            dispatch(cx, key_down("enter", Modifiers::default()));
            assert_eq!(
                handle.update(cx, |v, _, _| (v.quick_zoom_token, v.timeline.phase())).unwrap(),
                (None, TimelinePhase::Exiting { focus_token: Some(expected_tok2) })
            );
            reset_open(cx);

            // 2. Modified digit keys (Ctrl+2, Alt+2, Platform+2) must NOT switch workspace
            for mods in [
                Modifiers {
                    control: true,
                    ..Modifiers::default()
                },
                Modifiers {
                    alt: true,
                    ..Modifiers::default()
                },
                Modifiers {
                    platform: true,
                    ..Modifiers::default()
                },
            ] {
                dispatch(cx, key_down("2", mods));
                assert_eq!(
                    handle.update(cx, |v, _, _| v.active_workspace).unwrap(),
                    0,
                    "modified digit shortcut must be ignored (mods={mods:?})"
                );
            }

            // Bare digit '2' jumps directly to workspace index 1
            dispatch(cx, key_down("2", Modifiers::default()));
            assert_eq!(handle.update(cx, |v, _, _| v.active_workspace).unwrap(), 1);
            // Modified digit 'Ctrl+1' and 'Alt+1' must NOT jump back to workspace 0
            for mods in [
                Modifiers {
                    control: true,
                    ..Modifiers::default()
                },
                Modifiers {
                    alt: true,
                    ..Modifiers::default()
                },
            ] {
                dispatch(cx, key_down("1", mods));
                assert_eq!(
                    handle.update(cx, |v, _, _| v.active_workspace).unwrap(),
                    1,
                    "modified digit '1' must be ignored (mods={mods:?})"
                );
            }
            // Bare digit '1' returns to workspace index 0
            dispatch(cx, key_down("1", Modifiers::default()));
            assert_eq!(handle.update(cx, |v, _, _| v.active_workspace).unwrap(), 0);

            // 3. Ctrl+Left/Right/Down/Up on 2x2 grid
            let ctrl = Modifiers {
                control: true,
                ..Modifiers::default()
            };
            dispatch(cx, key_down("right", ctrl));
            assert_eq!(handle.update(cx, |v, _, _| v.active_workspace).unwrap(), 1);
            dispatch(cx, key_down("left", ctrl));
            assert_eq!(handle.update(cx, |v, _, _| v.active_workspace).unwrap(), 0);

            // Ctrl+Down moves from Row 0 (ws 0) -> Row 1 (ws 2)
            dispatch(cx, key_down("down", ctrl));
            assert_eq!(handle.update(cx, |v, _, _| v.active_workspace).unwrap(), 2);
            assert_eq!(
                handle.update(cx, |v, _, _| v.timeline.phase()).unwrap(),
                TimelinePhase::Open
            );

            // Esc and F3 exit unconditionally even from Row 1!
            dispatch(cx, key_down("escape", Modifiers::default()));
            assert_eq!(
                handle.update(cx, |v, _, _| v.timeline.phase()).unwrap(),
                TimelinePhase::Exiting { focus_token: None }
            );
            reset_open(cx);

            dispatch(cx, key_down("f3", Modifiers::default()));
            assert_eq!(
                handle.update(cx, |v, _, _| v.timeline.phase()).unwrap(),
                TimelinePhase::Exiting { focus_token: None }
            );
            reset_open(cx);

            // Ctrl+Up on Row 1 (ws 2) MUST move UP to Row 0 (ws 0), NOT exit!
            dispatch(cx, key_down("up", ctrl));
            assert_eq!(handle.update(cx, |v, _, _| v.active_workspace).unwrap(), 0);
            assert_eq!(
                handle.update(cx, |v, _, _| v.timeline.phase()).unwrap(),
                TimelinePhase::Open
            );

            // Ctrl+Up on Row 0 (ws 0) MUST cleanly exit Exposé with None
            dispatch(cx, key_down("up", ctrl));
            assert_eq!(
                handle.update(cx, |v, _, _| v.timeline.phase()).unwrap(),
                TimelinePhase::Exiting { focus_token: None }
            );
            reset_open(cx);

            // Ctrl+Up on a single-row grid (rows == 1) also exits unconditionally
            let _ = handle.update(cx, |v, _, cx| {
                v.resize_grid(3, 1, cx);
                cache_all_wallpapers(v);
            });
            dispatch(cx, key_down("3", Modifiers::default()));
            assert_eq!(handle.update(cx, |v, _, _| v.active_workspace).unwrap(), 2);
            dispatch(cx, key_down("up", ctrl));
            assert_eq!(
                handle.update(cx, |v, _, _| v.timeline.phase()).unwrap(),
                TimelinePhase::Exiting { focus_token: None }
            );
        });
    }

    #[test]
    fn expose_mouse_click_drag_drop_backdrop_and_scroll_swipe() {
        let w1 = make_window(11, 1 << 0, Rect::new(100.0, 160.0, 500.0, 340.0), true, "Terminal");
        let w2 = make_window(12, 1 << 0, Rect::new(660.0, 160.0, 500.0, 340.0), false, "Mail");
        let snapshot = make_snapshot(
            WorkspaceGrid::new(2, 1),
            0,
            vec![vec![w1, w2], vec![]],
        );

        run_headless_view_test(snapshot, |handle, any_win, cx| {
            let draw = |cx: &mut gpui::AsyncApp| {
                let _ = cx.update_window(any_win, |_, window, cx| {
                    let _ = window.draw(cx);
                });
            };
            let dispatch = |cx: &mut gpui::AsyncApp, ev: PlatformInput| {
                let _ = cx.update_window(any_win, |_, window, cx| {
                    window.dispatch_event(ev, cx);
                });
            };

            draw(cx);

            // 1. Click card (<8px move) -> focus exit with Some(token)
            let (slot0_rect, slot0_tok) = handle
                .update(cx, |v, _, _| (v.slots[0].slot_rect, v.slots[0].token))
                .unwrap();
            dispatch(cx, mouse_down(MouseButton::Left, slot0_rect.cx(), slot0_rect.cy()));
            dispatch(
                cx,
                mouse_move(Some(MouseButton::Left), slot0_rect.cx() + 3.0, slot0_rect.cy() + 2.0),
            );
            dispatch(
                cx,
                mouse_up(MouseButton::Left, slot0_rect.cx() + 3.0, slot0_rect.cy() + 2.0),
            );
            assert_eq!(
                handle.update(cx, |v, _, _| v.timeline.phase()).unwrap(),
                TimelinePhase::Exiting {
                    focus_token: Some(slot0_tok)
                }
            );
            let _ = handle.update(cx, |v, _, _| settle_open(v));
            draw(cx);

            // 2. Drag card (>=8px) over workspace 1 tile -> moves window & updates bitmasks
            let (card_rect, card_tok, ws1_rect) = handle
                .update(cx, |v, _, _| {
                    (
                        v.slots[0].slot_rect,
                        v.slots[0].token,
                        v.strip_layout.tiles[1].rect,
                    )
                })
                .unwrap();
            dispatch(cx, mouse_down(MouseButton::Left, card_rect.cx(), card_rect.cy()));
            dispatch(cx, mouse_move(Some(MouseButton::Left), ws1_rect.cx(), ws1_rect.cy()));
            assert_eq!(
                handle
                    .update(cx, |v, _, _| v.drag.as_ref().map(|d| (d.active, d.drop_target)))
                    .unwrap(),
                Some((true, Some(StripDropTarget::Workspace(1))))
            );
            dispatch(cx, mouse_up(MouseButton::Left, ws1_rect.cx(), ws1_rect.cy()));
            let _ = handle.update(cx, |v, _, _| {
                assert!(v.windows_by_ws[0].iter().all(|w| w.token != card_tok));
                let moved = v.windows_by_ws[1]
                    .iter()
                    .find(|w| w.token == card_tok)
                    .expect("dragged window must appear in workspace 1");
                assert_eq!(moved.workspaces, 1 << 1);
                assert_eq!(v.visuals[&card_tok].info.workspaces, 1 << 1);
                // Snap reflow animation instantly so the remaining card settles at its new slot
                v.reduce_motion = true;
            });
            draw(cx);
            let _ = handle.update(cx, |v, _, _| v.reduce_motion = false);

            // 3. Drag remaining card over '+' add button -> add_column + move to new workspace 2
            let (card2_rect, card2_tok, add_rect) = handle
                .update(cx, |v, _, _| {
                    (
                        v.slots[0].slot_rect,
                        v.slots[0].token,
                        v.strip_layout.add_button_rect.expect("add button visible"),
                    )
                })
                .unwrap();
            dispatch(cx, mouse_down(MouseButton::Left, card2_rect.cx(), card2_rect.cy()));
            dispatch(cx, mouse_move(Some(MouseButton::Left), add_rect.cx(), add_rect.cy()));
            assert_eq!(
                handle
                    .update(cx, |v, _, _| v.drag.as_ref().map(|d| (d.active, d.drop_target)))
                    .unwrap(),
                Some((true, Some(StripDropTarget::CreateWorkspace)))
            );
            dispatch(cx, mouse_up(MouseButton::Left, add_rect.cx(), add_rect.cy()));
            let _ = handle.update(cx, |v, _, _| {
                assert_eq!(v.grid, WorkspaceGrid::new(3, 1));
                assert!(v.windows_by_ws[0].is_empty());
                let moved = v.windows_by_ws[2]
                    .iter()
                    .find(|w| w.token == card2_tok)
                    .expect("dragged window must appear in newly created workspace 2");
                assert_eq!(moved.workspaces, 1 << 2);
                assert_eq!(v.visuals[&card2_tok].info.workspaces, 1 << 2);
                cache_all_wallpapers(v);
            });
            draw(cx);

            // 4. Clicking workspace tile switches workspace directly
            let ws2_rect = handle
                .update(cx, |v, _, _| v.strip_layout.tiles[2].rect)
                .unwrap();
            dispatch(cx, mouse_down(MouseButton::Left, ws2_rect.cx(), ws2_rect.cy()));
            assert_eq!(handle.update(cx, |v, _, _| v.active_workspace).unwrap(), 2);
            let _ = handle.update(cx, |v, _, _| v.slide = None);
            draw(cx);

            // 5. Horizontal scroll-swipe switches workspace (positive dx -> Left, negative dx -> Right)
            dispatch(cx, scroll_horizontal(640.0, 400.0, 2.0));
            assert_eq!(handle.update(cx, |v, _, _| v.active_workspace).unwrap(), 1);
            let _ = handle.update(cx, |v, _, _| {
                v.last_swipe_at = Instant::now() - Duration::from_secs(1);
                v.slide = None;
            });
            dispatch(cx, scroll_horizontal(640.0, 400.0, -2.0));
            assert_eq!(handle.update(cx, |v, _, _| v.active_workspace).unwrap(), 2);
            let _ = handle.update(cx, |v, _, _| v.slide = None);
            draw(cx);

            // 6. Clicking empty desktop backdrop dismisses Exposé with None
            dispatch(cx, mouse_down(MouseButton::Left, 24.0, 760.0));
            assert_eq!(
                handle.update(cx, |v, _, _| v.timeline.phase()).unwrap(),
                TimelinePhase::Exiting { focus_token: None }
            );
        });
    }

    #[test]
    fn workspace_strip_grid_stepper_and_remove_empty_workspace_bitmasks() {
        // Workspace 0: single window (10) + sticky window (20, on ws 0 & ws 2 & ws 3)
        // Workspace 1: empty (target for mc-ws-close removal!)
        // Workspace 2: sticky window (20) + single window (30) + upper-sticky window (40, on ws 2 & ws 3)
        // Workspace 3: sticky window (20) + upper-sticky window (40)
        let w_single0 = make_window(10, 1 << 0, Rect::new(60.0, 150.0, 400.0, 300.0), true, "Ws0");
        let w_sticky = make_window(
            20,
            (1 << 0) | (1 << 2) | (1 << 3),
            Rect::new(500.0, 150.0, 400.0, 300.0),
            false,
            "StickyAll",
        );
        let w_single2 = make_window(30, 1 << 2, Rect::new(100.0, 160.0, 420.0, 320.0), false, "Ws2");
        let w_upper_sticky = make_window(
            40,
            (1 << 2) | (1 << 3),
            Rect::new(560.0, 160.0, 420.0, 320.0),
            false,
            "StickyUpper",
        );
        let snapshot = make_snapshot(
            WorkspaceGrid::new(4, 1),
            0,
            vec![
                vec![w_single0, w_sticky.clone()],
                vec![],
                vec![w_sticky.clone(), w_single2, w_upper_sticky.clone()],
                vec![w_sticky, w_upper_sticky],
            ],
        );

        run_headless_view_test(snapshot, |handle, any_win, cx| {
            let draw = |cx: &mut gpui::AsyncApp| {
                let _ = cx.update_window(any_win, |_, window, cx| {
                    let _ = window.draw(cx);
                });
            };
            let dispatch = |cx: &mut gpui::AsyncApp, ev: PlatformInput| {
                let _ = cx.update_window(any_win, |_, window, cx| {
                    window.dispatch_event(ev, cx);
                });
            };

            draw(cx);

            // 1. Hover empty workspace 1 tile and click mc-ws-close
            let ws1_rect = handle
                .update(cx, |v, _, _| v.strip_layout.tiles[1].rect)
                .unwrap();
            dispatch(cx, mouse_move(None, ws1_rect.cx(), ws1_rect.cy()));
            draw(cx);
            assert_eq!(handle.update(cx, |v, _, _| v.hovered_ws).unwrap(), Some(1));
            dispatch(
                cx,
                mouse_down(MouseButton::Left, ws1_rect.right() - 10.0, ws1_rect.y + 10.0),
            );
            let _ = handle.update(cx, |v, _, _| {
                assert_eq!(v.grid, WorkspaceGrid::new(3, 1));
                assert_eq!(v.windows_by_ws.len(), 3);

                // Window 10 (only on ws 0) stays on bit 0
                let w10 = v.windows_by_ws[0].iter().find(|w| w.token == 10).unwrap();
                assert_eq!(w10.workspaces, 1 << 0);
                assert_eq!(v.visuals[&10].info.workspaces, 1 << 0);

                // Window 30 (was on ws 2) shifted down to bit 1 in BOTH windows_by_ws and visuals!
                let w30 = v.windows_by_ws[1].iter().find(|w| w.token == 30).unwrap();
                assert_eq!(w30.workspaces, 1 << 1);
                assert_eq!(v.visuals[&30].info.workspaces, 1 << 1);

                // Sticky window 20 (was on ws 0, 2, 3) MUST retain bit 0 AND shift bits 2,3 -> 1,2!
                let expected_sticky_mask = (1 << 0) | (1 << 1) | (1 << 2);
                for list in v.windows_by_ws.iter().take(3) {
                    let w20 = list.iter().find(|w| w.token == 20).unwrap();
                    assert_eq!(w20.workspaces, expected_sticky_mask);
                }
                assert_eq!(v.visuals[&20].info.workspaces, expected_sticky_mask);

                // Upper sticky window 40 (was on ws 2 & 3) shifts cleanly to ws 1 & 2!
                let expected_upper_mask = (1 << 1) | (1 << 2);
                for list in v.windows_by_ws.iter().skip(1).take(2) {
                    let w40 = list.iter().find(|w| w.token == 40).unwrap();
                    assert_eq!(w40.workspaces, expected_upper_mask);
                }
                assert_eq!(v.visuals[&40].info.workspaces, expected_upper_mask);
            });
            draw(cx);

            // 2. Click mc-ws-add -> adds a column (3x1 -> 4x1)
            let add_rect = handle
                .update(cx, |v, _, _| v.strip_layout.add_button_rect.unwrap())
                .unwrap();
            dispatch(cx, mouse_down(MouseButton::Left, add_rect.cx(), add_rect.cy()));
            assert_eq!(
                handle.update(cx, |v, _, _| v.grid).unwrap(),
                WorkspaceGrid::new(4, 1)
            );
            draw(cx);

            // 3. Grid stepper buttons: mc-cols-plus, mc-cols-minus, mc-rows-plus, mc-rows-minus
            let stepper_coords = |cx: &mut gpui::AsyncApp| {
                handle
                    .update(cx, |v, _, _| {
                        let sw = v.metrics.screen.w;
                        let strip_h = v.strip_layout.strip_rect.h;
                        let top_y = ((strip_h - 66.0) * 0.5).max(8.0);
                        let plus_x = sw - 38.0;
                        let minus_x = sw - 90.0;
                        let cols_y = top_y + 20.0;
                        let rows_y = top_y + 48.0;
                        (minus_x, plus_x, cols_y, rows_y)
                    })
                    .unwrap()
            };

            // mc-cols-plus: 4x1 -> 5x1
            let (_mx, px_x, cy, _ry) = stepper_coords(cx);
            dispatch(cx, mouse_down(MouseButton::Left, px_x, cy));
            assert_eq!(
                handle.update(cx, |v, _, _| v.grid).unwrap(),
                WorkspaceGrid::new(5, 1)
            );
            draw(cx);

            // mc-rows-plus: 5x1 -> 5x2 (10 workspaces); place a window in ws 9 to verify migration on shrink
            let (_mx, px_x, _cy, ry) = stepper_coords(cx);
            dispatch(cx, mouse_down(MouseButton::Left, px_x, ry));
            let _ = handle.update(cx, |v, _, _| {
                assert_eq!(v.grid, WorkspaceGrid::new(5, 2));
                let w_tail = make_window(99, 1 << 9, Rect::new(50.0, 50.0, 300.0, 200.0), false, "Tail");
                v.windows_by_ws[9].push(w_tail.clone());
                v.visuals.insert(
                    99,
                    WindowVisual {
                        info: w_tail,
                        preview: Some(dummy_render_image()),
                        preview_w: 300.0,
                        preview_h: 200.0,
                        preview_hash: 99,
                        icon: None,
                    },
                );
            });
            draw(cx);

            // mc-rows-minus: 5x2 -> 5x1 -> migrates ws 9 window onto fallback ws 4!
            let (mx, _px_x, _cy, ry) = stepper_coords(cx);
            dispatch(cx, mouse_down(MouseButton::Left, mx, ry));
            let _ = handle.update(cx, |v, _, _| {
                assert_eq!(v.grid, WorkspaceGrid::new(5, 1));
                let migrated = v.windows_by_ws[4]
                    .iter()
                    .find(|w| w.token == 99)
                    .expect("window from truncated row must migrate to fallback workspace 4");
                assert_eq!(migrated.workspaces, 1 << 4);
                assert_eq!(v.visuals[&99].info.workspaces, 1 << 4);
            });
            draw(cx);

            // mc-cols-minus: 5x1 -> 4x1 -> migrates ws 4 window onto fallback ws 3!
            let (mx, _px_x, cy, _ry) = stepper_coords(cx);
            dispatch(cx, mouse_down(MouseButton::Left, mx, cy));
            let _ = handle.update(cx, |v, _, _| {
                assert_eq!(v.grid, WorkspaceGrid::new(4, 1));
                let migrated = v.windows_by_ws[3]
                    .iter()
                    .find(|w| w.token == 99)
                    .expect("window from truncated col must migrate to fallback workspace 3");
                assert_eq!(migrated.workspaces, 1 << 3);
                assert_eq!(v.visuals[&99].info.workspaces, 1 << 3);
            });
        });
    }

    #[test]
    fn enter_animation_never_flashes_white_and_progresses_immediately() {
        use gpui::{
            AppContext, Application, Bounds, Platform, WindowBounds, WindowOptions, point, px, size,
        };

        let w1 = make_window(10, 1 << 0, Rect::new(120.0, 160.0, 520.0, 360.0), true, "Terminal");
        let snapshot = make_snapshot(WorkspaceGrid::new(3, 1), 0, vec![vec![w1], vec![], vec![]]);

        let plat = gpui_renku::RenkuPlatform::new_headless_software(4);
        let plat_for_run = plat.clone();
        let finished = std::rc::Rc::new(std::cell::Cell::new(false));
        let finished_cb = finished.clone();

        let screen = snapshot.metrics.screen;
        Application::with_platform(plat).run(move |cx| {
            let bounds = Bounds::new(point(px(0.0), px(0.0)), size(px(screen.w), px(screen.h)));
            let plat_for_view = plat_for_run.clone();
            let open_task = cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    ..Default::default()
                },
                move |window, cx| {
                    let theme = HaikuTheme::dark();
                    let catalog = Catalog::for_locale("en");
                    let cfg = MissionControlConfig {
                        platform: plat_for_view,
                        force_dark: Some(true),
                        reduce_motion: false,
                        initial_workspace: None,
                        grid_override: None,
                        resident_mode: false,
                        start_hidden: false,
                        live_compositor_zoom: false,
                    };
                    cx.new(|cx| MissionControlView::new(snapshot, theme, catalog, cfg, window, cx))
                },
            );
            cx.spawn(async move |cx| {
                let handle = open_task
                    .await
                    .expect("headless MissionControl window must open");
                let any_win: gpui::AnyWindowHandle = handle.into();
                let draw = |cx: &mut gpui::AsyncApp| {
                    let _ = cx.update_window(any_win, |_, window, cx| {
                        let _ = window.draw(cx);
                    });
                };

                // f1: pre-draw layout render (morph == 0.0, no white flash)
                draw(cx);
                let corner1 = plat_for_run
                    .primary_window_state()
                    .unwrap()
                    .lock()
                    .last_corner_bgra;
                assert!(
                    !(corner1[0] > 200 && corner1[1] > 200 && corner1[2] > 200),
                    "Frame 1 corner must never flash white/light-grey, got {corner1:?}"
                );

                // f2: first presented frame after 16ms must already start gliding (never frozen at 0)
                let _ = handle.update(cx, |v, _, _| {
                    v.last_frame_at = Instant::now() - Duration::from_millis(16);
                });
                draw(cx);
                let (morph2, phase2) = handle
                    .update(cx, |v, _, _| (v.pose.morph_t, v.pose.phase))
                    .unwrap();
                assert_eq!(phase2, TimelinePhase::Entering);
                assert!(
                    morph2 > 0.05,
                    "first presented frame must already begin moving, got morph={morph2}"
                );

                // Subsequent 100ms frames must reach Open promptly (<= 4 more frames)
                let mut extra = 0usize;
                while extra < 6 {
                    let done = handle
                        .update(cx, |v, _, _| v.pose.phase == TimelinePhase::Open)
                        .unwrap();
                    if done {
                        break;
                    }
                    let _ = handle.update(cx, |v, _, _| {
                        v.last_frame_at = Instant::now() - Duration::from_millis(100);
                    });
                    draw(cx);
                    extra += 1;
                }
                assert_eq!(
                    handle.update(cx, |v, _, _| v.pose.phase).unwrap(),
                    TimelinePhase::Open
                );
                assert!(
                    extra <= 4,
                    "enter animation must settle promptly on slow frames, took {extra} extra frames"
                );

                finished_cb.set(true);
                plat_for_run.quit();
            })
            .detach();
        });
        assert!(finished.get(), "headless enter-animation test did not run");
    }

    #[test]
    fn resident_mode_hides_on_dismiss_preserves_cached_wallpaper_and_reopens_cleanly() {
        use gpui::{
            AppContext, Application, Bounds, Platform, WindowBounds, WindowOptions, point, px, size,
        };

        let w1 = make_window(10, 1 << 0, Rect::new(120.0, 160.0, 520.0, 360.0), true, "Terminal");
        let mut snapshot = make_snapshot(WorkspaceGrid::new(3, 1), 0, vec![vec![w1], vec![], vec![]]);
        snapshot.metrics = bridge::query_desktop_metrics();
        snapshot.wallpaper = Some(dummy_render_image());

        let plat = gpui_renku::RenkuPlatform::new_headless_software(2);
        let plat_for_run = plat.clone();
        let finished = std::rc::Rc::new(std::cell::Cell::new(false));
        let finished_cb = finished.clone();

        let screen = snapshot.metrics.screen;
        Application::with_platform(plat).run(move |cx| {
            let bounds = Bounds::new(point(px(0.0), px(0.0)), size(px(screen.w), px(screen.h)));
            let plat_for_view = plat_for_run.clone();
            let open_task = plat_for_run.open_window_with_flags(
                gpui_renku::WindowFlags(
                    gpui_renku::WindowFlags::BORDERLESS.0
                        | gpui_renku::WindowFlags::START_HIDDEN.0,
                ),
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    ..Default::default()
                },
                cx,
                move |window, cx| {
                    let theme = HaikuTheme::dark();
                    let catalog = Catalog::for_locale("en");
                    let cfg = MissionControlConfig {
                        platform: plat_for_view,
                        force_dark: Some(true),
                        reduce_motion: false,
                        initial_workspace: None,
                        grid_override: Some(WorkspaceGrid::new(3, 1)),
                        resident_mode: true,
                        start_hidden: true,
                        live_compositor_zoom: false,
                    };
                    cx.new(|cx| MissionControlView::new(snapshot, theme, catalog, cfg, window, cx))
                },
            );
            cx.spawn(async move |cx| {
                let handle = open_task.await.expect("resident window must open");
                let _ = handle.update(cx, |v, _, _| {
                    assert!(v.is_hidden, "daemon mode must start hidden");
                    assert!(v.wallpapers_by_ws.contains_key(&0), "initial wallpaper must be cached");
                });

                // 1. First toggle wakes resident daemon immediately with cached wallpaper
                // and arms the parallel initial live-refresh burst.
                let _ = handle.update(cx, |v, window, cx| {
                    v.handle_toggle_ipc(window, cx);
                    assert!(!v.is_hidden);
                    assert_eq!(v.timeline.phase(), TimelinePhase::Entering);
                    assert!(v.force_initial_live_refresh, "resident wake must arm parallel initial refresh");
                    assert!(v.wallpapers_by_ws.contains_key(&0), "cached wallpaper must survive wake");
                });

                // 2. Second toggle begins exit and hides (NOT quits!) while preserving cached wallpaper
                let _ = handle.update(cx, |v, window, cx| {
                    let gen_before = v.live_pump_gen;
                    v.handle_toggle_ipc(window, cx);
                    assert!(matches!(v.timeline.phase(), TimelinePhase::Exiting { .. }));
                    for _ in 0..8 {
                        v.pose = v.timeline.advance(0.05);
                    }
                    assert!(matches!(v.pose.phase, TimelinePhase::Dismissed { .. }));
                    v.finish_dismiss_if_ready(window, cx);
                    assert!(v.is_hidden, "resident dismiss must enter hidden standby");
                    assert!(!v.force_initial_live_refresh, "standby must clear pending initial burst");
                    assert!(!v.native_cleaned_up, "resident standby must stay alive");
                    assert_ne!(v.live_pump_gen, gen_before, "standby must stop live refresh pump");
                    assert!(v.wallpapers_by_ws.contains_key(&0), "cached wallpaper must survive hide");
                });

                // 3. Third toggle re-opens instantaneously from warm hidden state
                // and reuses cached previews with zero synchronous re-capture.
                let _ = handle.update(cx, |v, window, cx| {
                    v.handle_toggle_ipc(window, cx);
                    assert!(!v.is_hidden);
                    assert!(v.timeline.is_animating());
                    assert!(v.force_initial_live_refresh);
                    assert!(v.wallpapers_by_ws.contains_key(&0));
                    assert!(
                        !should_capture_sync_on_wake(true, 0),
                        "cached previews must skip sync capture on warm wake"
                    );
                    v.shutdown_native_resources();
                });

                finished_cb.set(true);
                plat_for_run.quit();
            })
            .detach();
        });
        assert!(finished.get(), "resident daemon lifecycle test did not run");
    }

    #[test]
    fn build_compositor_transforms_lifts_quick_zoom_dims_siblings_and_skips_minimized() {
        let w1 = make_window(10, 1 << 0, Rect::new(40.0, 80.0, 500.0, 360.0), true, "Terminal");
        let w2 = make_window(20, 1 << 0, Rect::new(600.0, 80.0, 500.0, 360.0), false, "Mail");
        let mut w3 = make_window(30, 1 << 0, Rect::new(100.0, 400.0, 400.0, 300.0), false, "Mini");
        w3.is_minimized = true;
        let snapshot = make_snapshot(WorkspaceGrid::new(2, 1), 0, vec![vec![w1, w2, w3], vec![]]);

        run_headless_view_test(snapshot, |handle, _any_win, cx| {
            let _ = handle.update(cx, |v, _, cx| {
                v.live_compositor_zoom = true;

                // Grid mode: only non-minimized windows emitted at alpha 255
                let grid_specs = v.build_compositor_transforms();
                assert_eq!(grid_specs.len(), 2);
                assert!(grid_specs.iter().all(|s| s.token != 30 && s.alpha == 255));

                // Spacebar Quick-Zoom on token 10: lifts to z_order=100, dims sibling 20 to alpha=96
                v.toggle_quick_zoom(Some(10), cx);
                let zoom_specs = v.build_compositor_transforms();
                let s10 = zoom_specs.iter().find(|s| s.token == 10).unwrap();
                let s20 = zoom_specs.iter().find(|s| s.token == 20).unwrap();
                assert_eq!(s10.z_order, 100);
                assert_eq!(s10.alpha, 255);
                assert!(s10.target.w > v.slots[0].slot_rect.w, "quick-zoom must enlarge target rect");
                assert_eq!(s20.z_order, 0);
                assert_eq!(s20.alpha, 96);

                // Toggling Quick-Zoom off restores both to alpha 255 & grid slot_rect
                v.toggle_quick_zoom(Some(10), cx);
                let back_specs = v.build_compositor_transforms();
                assert!(back_specs.iter().all(|s| s.alpha == 255 && s.z_order == 0));
            });
        });
    }

    #[test]
    fn live_compositor_mode_emits_nonzero_alpha_and_handles_click_space_and_esc() {
        use gpui::{
            AppContext, Application, Bounds, Modifiers, MouseButton, Platform, WindowBounds,
            WindowOptions, point, px, size,
        };

        let w1 = make_window(10, 1 << 0, Rect::new(40.0, 80.0, 500.0, 360.0), true, "Terminal");
        let w2 = make_window(20, 1 << 0, Rect::new(600.0, 80.0, 500.0, 360.0), false, "Mail");
        let snapshot = make_snapshot(WorkspaceGrid::new(2, 1), 0, vec![vec![w1, w2], vec![]]);
        let screen = snapshot.metrics.screen;

        let plat = gpui_renku::RenkuPlatform::new_headless_software(8);
        let plat_for_run = plat.clone();
        let finished = std::rc::Rc::new(std::cell::Cell::new(false));
        let finished_cb = finished.clone();

        Application::with_platform(plat).run(move |cx| {
            let bounds = Bounds::new(point(px(0.0), px(0.0)), size(px(screen.w), px(screen.h)));
            let plat_for_view = plat_for_run.clone();
            let open_task = plat_for_run.open_window_with_flags(
                gpui_renku::WindowFlags(
                    gpui_renku::WindowFlags::BORDERLESS.0
                        | gpui_renku::WindowFlags::TRANSPARENT.0,
                ),
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    ..Default::default()
                },
                cx,
                move |window, cx| {
                    let theme = HaikuTheme::dark();
                    let catalog = Catalog::for_locale("en");
                    let cfg = MissionControlConfig {
                        platform: plat_for_view,
                        force_dark: Some(true),
                        reduce_motion: false,
                        initial_workspace: None,
                        grid_override: Some(WorkspaceGrid::new(2, 1)),
                        resident_mode: false,
                        start_hidden: false,
                        live_compositor_zoom: true,
                    };
                    cx.new(|cx| MissionControlView::new(snapshot, theme, catalog, cfg, window, cx))
                },
            );
            cx.spawn(async move |cx| {
                let handle = open_task.await.expect("live compositor window must open");
                let any_win: gpui::AnyWindowHandle = handle.into();
                let draw = |cx: &mut gpui::AsyncApp| {
                    let _ = cx.update_window(any_win, |_, window, cx| {
                        let _ = window.draw(cx);
                    });
                };
                let dispatch = |cx: &mut gpui::AsyncApp, ev: PlatformInput| {
                    let _ = cx.update_window(any_win, |_, window, cx| {
                        window.dispatch_event(ev, cx);
                    });
                };

                let _ = handle.update(cx, |v, _, cx| {
                    settle_open(v);
                    cx.notify();
                });
                // Yield once so RenkuPlatform's frame loop invokes platform_window.draw(&scene)
                cx.background_executor()
                    .timer(Duration::from_millis(25))
                    .await;
                draw(cx);

                // 1. Rendered center pixel (over live zoomed desktop) MUST have
                // non-zero alpha so app_server's Window::ShapeContains() never
                // treats live_compositor_zoom as click-through!
                let (frames, quads, corner, center) = {
                    let st = plat_for_run.primary_window_state().unwrap();
                    let g = st.lock();
                    (g.frames_drawn, g.last_quad_count, g.last_corner_bgra, g.last_center_bgra)
                };
                assert!(
                    frames > 0 && quads > 0 && corner[3] > 0 && center[3] > 0,
                    "live_compositor_zoom must emit non-zero alpha for hit-capture: frames={frames} quads={quads} corner={corner:?} center={center:?}"
                );

                // 2. Space toggles Quick-Zoom on, Escape closes Quick-Zoom, second Escape exits
                let tok0 = handle.update(cx, |v, _, _| v.slots[0].token).unwrap();
                dispatch(cx, key_down("space", Modifiers::default()));
                assert_eq!(
                    handle.update(cx, |v, _, _| v.quick_zoom_token).unwrap(),
                    Some(tok0)
                );
                dispatch(cx, key_down("escape", Modifiers::default()));
                assert_eq!(
                    handle.update(cx, |v, _, _| (v.quick_zoom_token, v.timeline.phase())).unwrap(),
                    (None, TimelinePhase::Open)
                );
                dispatch(cx, key_down("escape", Modifiers::default()));
                assert_eq!(
                    handle.update(cx, |v, _, _| v.timeline.phase()).unwrap(),
                    TimelinePhase::Exiting { focus_token: None }
                );

                // 3. Clicking a zoomed window slot selects and dismisses with focus_token
                let _ = handle.update(cx, |v, _, _| settle_open(v));
                draw(cx);
                let (slot1_rect, slot1_tok) = handle
                    .update(cx, |v, _, _| (v.slots[1].slot_rect, v.slots[1].token))
                    .unwrap();
                dispatch(cx, mouse_down(MouseButton::Left, slot1_rect.cx(), slot1_rect.cy()));
                dispatch(cx, mouse_up(MouseButton::Left, slot1_rect.cx(), slot1_rect.cy()));
                assert_eq!(
                    handle.update(cx, |v, _, _| v.timeline.phase()).unwrap(),
                    TimelinePhase::Exiting {
                        focus_token: Some(slot1_tok)
                    }
                );

                finished_cb.set(true);
                plat_for_run.quit();
            })
            .detach();
        });
        assert!(finished.get(), "live compositor interaction test did not run");
    }

    #[test]
    fn active_window_highlight_appears_only_at_end_of_enter_and_disappears_before_exit() {
        use gpui::{
            AppContext, Application, Bounds, Modifiers, Platform, WindowBounds, WindowOptions,
            point, px, size,
        };

        let w1 = make_window(10, 1 << 0, Rect::new(40.0, 80.0, 500.0, 360.0), true, "Terminal");
        let w2 = make_window(20, 1 << 0, Rect::new(600.0, 80.0, 500.0, 360.0), false, "Mail");
        let snapshot = make_snapshot(WorkspaceGrid::new(2, 1), 0, vec![vec![w1, w2], vec![]]);
        let screen = snapshot.metrics.screen;

        let plat = gpui_renku::RenkuPlatform::new_headless_software(8);
        let plat_for_run = plat.clone();
        let finished = std::rc::Rc::new(std::cell::Cell::new(false));
        let finished_cb = finished.clone();

        Application::with_platform(plat).run(move |cx| {
            let bounds = Bounds::new(point(px(0.0), px(0.0)), size(px(screen.w), px(screen.h)));
            let plat_for_view = plat_for_run.clone();
            let open_task = plat_for_run.open_window_with_flags(
                gpui_renku::WindowFlags(
                    gpui_renku::WindowFlags::BORDERLESS.0
                        | gpui_renku::WindowFlags::TRANSPARENT.0,
                ),
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    ..Default::default()
                },
                cx,
                move |window, cx| {
                    let theme = HaikuTheme::dark();
                    let catalog = Catalog::for_locale("en");
                    let cfg = MissionControlConfig {
                        platform: plat_for_view,
                        force_dark: Some(true),
                        reduce_motion: false,
                        initial_workspace: None,
                        grid_override: Some(WorkspaceGrid::new(2, 1)),
                        resident_mode: false,
                        start_hidden: false,
                        live_compositor_zoom: true,
                    };
                    cx.new(|cx| MissionControlView::new(snapshot, theme, catalog, cfg, window, cx))
                },
            );
            cx.spawn(async move |cx| {
                let handle = open_task.await.expect("window must open");
                let any_win: gpui::AnyWindowHandle = handle.into();
                let draw = |cx: &mut gpui::AsyncApp| {
                    let _ = cx.update_window(any_win, |_, window, cx| {
                        let _ = window.draw(cx);
                    });
                };
                let dispatch = |cx: &mut gpui::AsyncApp, ev: PlatformInput| {
                    let _ = cx.update_window(any_win, |_, window, cx| {
                        window.dispatch_event(ev, cx);
                    });
                };

                // 1. Mid-enter: morph_t > 0.5, phase is still Entering -> highlight MUST be 0.0
                let mid_hl = handle
                    .update(cx, |v, _, _| {
                        v.pose = v.timeline.advance(0.001); // warmup
                        v.pose = v.timeline.advance(0.060);
                        v.pose = v.timeline.advance(0.060);
                        assert_eq!(v.pose.phase, TimelinePhase::Entering);
                        assert!(v.pose.morph_t > 0.5);
                        v.active_highlight_alpha()
                    })
                    .unwrap();
                assert_eq!(mid_hl, 0.0, "active rectangle must stay hidden while Entering");

                // 2. End of enter animation (Open): highlight MUST appear (1.0)
                let open_hl = handle
                    .update(cx, |v, _, _| {
                        settle_open(v);
                        assert_eq!(v.pose.phase, TimelinePhase::Open);
                        v.active_highlight_alpha()
                    })
                    .unwrap();
                assert_eq!(open_hl, 1.0, "active rectangle must appear once Open");

                // 3. Pressing Escape starts exit: highlight MUST drop to 0.0 IMMEDIATELY,
                // and live compositor exit zoom stays deferred by 1 frame so the
                // borderless frame renders BEFORE Exposé-out begins!
                dispatch(cx, key_down("escape", Modifiers::default()));
                let (exit_phase, exit_hl, pending_clear) = handle
                    .update(cx, |v, _, _| {
                        (
                            v.pose.phase,
                            v.active_highlight_alpha(),
                            v.pending_compositor_clear,
                        )
                    })
                    .unwrap();
                assert_eq!(exit_phase, TimelinePhase::Exiting { focus_token: None });
                assert_eq!(
                    exit_hl, 0.0,
                    "active rectangle must disappear immediately before Exposé-out"
                );
                assert!(
                    pending_clear.is_some(),
                    "compositor exit zoom must wait 1 frame so borderless frame presents first"
                );

                // First render presents the borderless frame (still waiting 1 frame);
                // second render dispatches clear_window_transforms and clears pending flag.
                draw(cx);
                let after_first = handle
                    .update(cx, |v, _, _| v.pending_compositor_clear)
                    .unwrap();
                assert!(
                    after_first.is_some(),
                    "first exit render must paint borderless frame before starting compositor zoom-out"
                );
                draw(cx);
                let after_second = handle
                    .update(cx, |v, _, _| v.pending_compositor_clear)
                    .unwrap();
                assert!(
                    after_second.is_none(),
                    "second exit render must dispatch the deferred compositor zoom-out"
                );

                finished_cb.set(true);
                plat_for_run.quit();
            })
            .detach();
        });
        assert!(finished.get(), "highlight timing test did not run");
    }

    #[test]
    fn hidpi_18pt_scales_strip_stepper_pills_and_interactive_buttons() {
        use gpui::{
            AppContext, Application, Bounds, Platform, WindowBounds, WindowOptions, point, px,
            size,
        };
        use renku_mission_control::expose_layout::scaled_pill_metrics;
        use renku_mission_control::workspaces::{
            scaled_grid_controls_metrics, scaled_strip_metrics,
        };

        let w1 = make_window(10, 1 << 0, Rect::new(40.0, 80.0, 520.0, 360.0), true, "Terminal");
        let w2 = make_window(20, 1 << 0, Rect::new(620.0, 80.0, 520.0, 360.0), false, "StyledEdit");
        let w3 = make_window(30, 1 << 0, Rect::new(40.0, 460.0, 520.0, 320.0), false, "WebPositive");
        let w4 = make_window(40, 1 << 0, Rect::new(620.0, 460.0, 520.0, 320.0), false, "Mail");
        let snapshot = make_snapshot(
            WorkspaceGrid::new(3, 1),
            0,
            vec![vec![w1, w2, w3, w4], vec![], vec![]],
        );
        let screen = snapshot.metrics.screen;

        let plat = gpui_renku::RenkuPlatform::new_headless_software(8);
        let plat_for_run = plat.clone();
        let finished = std::rc::Rc::new(std::cell::Cell::new(false));
        let finished_cb = finished.clone();

        Application::with_platform(plat).run(move |cx| {
            let bounds = Bounds::new(point(px(0.0), px(0.0)), size(px(screen.w), px(screen.h)));
            let plat_for_view = plat_for_run.clone();
            let open_task = plat_for_run.open_window_with_flags(
                gpui_renku::WindowFlags(gpui_renku::WindowFlags::BORDERLESS.0),
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    ..Default::default()
                },
                cx,
                move |window, cx| {
                    let mut theme = HaikuTheme::dark();
                    theme.plain_font_size = 18.0;
                    let catalog = Catalog::for_locale("de");
                    let cfg = MissionControlConfig {
                        platform: plat_for_view,
                        force_dark: Some(true),
                        reduce_motion: true,
                        initial_workspace: None,
                        grid_override: Some(WorkspaceGrid::new(3, 1)),
                        resident_mode: false,
                        start_hidden: false,
                        live_compositor_zoom: false,
                    };
                    cx.new(|cx| MissionControlView::new(snapshot, theme, catalog, cfg, window, cx))
                },
            );
            cx.spawn(async move |cx| {
                let handle = open_task.await.expect("18pt window must open");
                let any_win: gpui::AnyWindowHandle = handle.into();
                let draw = |cx: &mut gpui::AsyncApp| {
                    let _ = cx.update_window(any_win, |_, window, cx| {
                        let _ = window.draw(cx);
                    });
                };
                let dispatch = |cx: &mut gpui::AsyncApp, ev: PlatformInput| {
                    let _ = cx.update_window(any_win, |_, window, cx| {
                        window.dispatch_event(ev, cx);
                    });
                };

                let _ = handle.update(cx, |v, _, _| settle_open(v));
                draw(cx);

                // 1. Verify 18pt font_scale (1.5x) scales strip, label_h, and pill reserves.
                let expected_strip = scaled_strip_metrics(1.5);
                let expected_gc = scaled_grid_controls_metrics(1.5);
                let expected_pill = scaled_pill_metrics(1.5);
                let _ = handle.update(cx, |v, _, _| {
                    assert!((v.palette.font_scale() - 1.5).abs() < 0.001);
                    assert_eq!(v.strip_layout.strip_rect.h, expected_strip.strip_height);
                    assert_eq!(v.strip_layout.label_h, expected_strip.label_h_single);
                    assert!(!v.strip_layout.compact_labels);
                    assert_eq!(v.slots.len(), 4);
                    let vp = v.expose_viewport();
                    for s in &v.slots {
                        assert!(
                            s.slot_rect.bottom() + expected_pill.label_reserve_h <= vp.bottom(),
                            "18pt pill must stay above bottom hint"
                        );
                    }
                });

                // 2. Hover + button (tooltip wired) and click it -> adds column (3x1 -> 4x1).
                let add_rect = handle
                    .update(cx, |v, _, _| v.strip_layout.add_button_rect.unwrap())
                    .unwrap();
                dispatch(cx, mouse_move(None, add_rect.cx(), add_rect.cy()));
                draw(cx);
                dispatch(cx, mouse_down(MouseButton::Left, add_rect.cx(), add_rect.cy()));
                assert_eq!(
                    handle.update(cx, |v, _, _| v.grid).unwrap(),
                    WorkspaceGrid::new(4, 1)
                );
                draw(cx);

                // 3. Hover empty workspace 1 -> click scaled mc-ws-close (tooltip wired) -> 3x1.
                let ws1_rect = handle
                    .update(cx, |v, _, _| v.strip_layout.tiles[1].rect)
                    .unwrap();
                dispatch(cx, mouse_move(None, ws1_rect.cx(), ws1_rect.cy()));
                draw(cx);
                let close_x = ws1_rect.right() - 3.0 - expected_strip.close_btn_size * 0.5;
                let close_y = ws1_rect.y + 3.0 + expected_strip.close_btn_size * 0.5;
                dispatch(cx, mouse_move(None, close_x, close_y));
                draw(cx);
                dispatch(cx, mouse_down(MouseButton::Left, close_x, close_y));
                assert_eq!(
                    handle.update(cx, |v, _, _| v.grid).unwrap(),
                    WorkspaceGrid::new(3, 1)
                );
                draw(cx);

                // 4. Click scaled mc-cols-plus inside the 18pt grid stepper -> 4x1.
                let (plus_x, cols_y) = handle
                    .update(cx, |v, _, _| {
                        let sw = v.metrics.screen.w;
                        let strip_h = v.strip_layout.strip_rect.h;
                        let top_y = ((strip_h - expected_gc.panel_h) * 0.5).max(8.0);
                        let px_x = sw - 16.0 - expected_gc.pad_x - expected_gc.btn_size * 0.5;
                        let cy = top_y + expected_gc.pad_y + expected_gc.btn_size * 0.5;
                        (px_x, cy)
                    })
                    .unwrap();
                dispatch(cx, mouse_down(MouseButton::Left, plus_x, cols_y));
                assert_eq!(
                    handle.update(cx, |v, _, _| v.grid).unwrap(),
                    WorkspaceGrid::new(4, 1)
                );

                finished_cb.set(true);
                plat_for_run.quit();
            })
            .detach();
        });
        assert!(finished.get(), "18pt HiDPI interaction test did not run");
    }
}

