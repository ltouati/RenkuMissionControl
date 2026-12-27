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
    drag_ghost_target_size,
};
use renku_mission_control::bridge::{self, DesktopMetrics, NativeWindowInfo};
use renku_mission_control::expose_layout::{
    ExposeConfig, ExposeSlot, NavDirection, Rect, WindowCardInput, navigate_slots,
    solve_expose_layout,
};
use renku_mission_control::i18n::Catalog;
use renku_mission_control::live_refresh::{LiveRefreshSchedule, LiveRefreshWorker, sampled_bgra_hash};
use renku_mission_control::workspaces::{
    StripDropTarget, SwitchDirection, WorkspaceGrid, WorkspaceStripLayout, compute_workspace_strip,
    hit_test_strip_drop, slide_vector_for_transition, step_workspace,
};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

pub struct MissionControlView {
    pub platform: std::rc::Rc<gpui_renku::RenkuPlatform>,
    pub palette: Palette,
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
        self.live_worker.shutdown();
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
            switch_gen: 0,
            slots: Vec::new(),
            strip_layout: initial_strip,
            selected_idx: None,
            hovered_token: None,
            hovered_ws: None,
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

        // Install native IPC filter so Ctrl+Left/Right, 4-finger trackpad swipes,
        // and F3 / Ctrl+Up toggle-close animate cleanly with zero flash.
        bridge::install_ipc_filter();
        cx.spawn_in(window, async move |this, cx| {
            let mut poll_ms = 50u64;
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(poll_ms))
                    .await;
                let alive = this.update(cx, |view, _| {
                    poll_ms = if view.timeline.is_animating() || view.slide.is_some() {
                        16
                    } else {
                        50
                    };
                });
                if alive.is_err() {
                    break;
                }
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

        // Live background preview refresh pump: drives `view.live_worker` via
        // bounded channels (zero `Arc<AtomicBool>`, synchronous join on quit).
        cx.spawn_in(window, async move |this, cx| {
            let mut schedule = LiveRefreshSchedule::new();
            loop {
                let tick_start = Instant::now();
                let mut total_windows = 0usize;
                let mut stop = false;

                let step_res = this.update_in(cx, |view, window, cx| {
                    if view.dismiss_dispatched || view.native_cleaned_up {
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
                    let paused = LiveRefreshSchedule::is_paused(
                        view.timeline.is_animating(),
                        view.slide.is_some() || view.pending_switch_ws.is_some(),
                        view.drag.is_some(),
                        view.dismiss_dispatched,
                    );
                    if !paused {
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
                        let batch: Vec<(i32, u64)> = schedule
                            .next_batch(&live_tokens, LIVE_REFRESH_MAX_BATCH)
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

    pub fn begin_exit(&mut self, focus_token: Option<i32>, _window: &mut Window, cx: &mut Context<Self>) {
        self.drag = None;
        self.added_ws.clear();
        self.switch_gen = self.switch_gen.wrapping_add(1);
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

    pub fn finish_dismiss_if_ready(&mut self, cx: &mut Context<Self>) {
        if self.dismiss_dispatched {
            return;
        }
        if let TimelinePhase::Dismissed { focus_token } = self.pose.phase {
            self.dismiss_dispatched = true;
            if let Some(tok) = focus_token {
                bridge::focus_window(tok, self.active_workspace);
            }
            self.shutdown_native_resources();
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
        cx.notify();
    }

    pub fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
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

    pub fn on_mouse_move(&mut self, event: &MouseMoveEvent, _window: &mut Window, cx: &mut Context<Self>) {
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
                    cx.notify();
                }
            }
        } else {
            // Simple click on window card -> focus window with smooth exit morph!
            self.begin_exit(Some(drag.token), window, cx);
        }
    }
}

