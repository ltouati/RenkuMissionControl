// Copyright 2026, RenkuOS Contributors.
// SPDX-License-Identifier: MIT

//! Safe FFI façade for RenkuOS Mission Control & Window Snapping native APIs.

use crate::expose_layout::Rect;
use crate::workspaces::WorkspaceGrid;

#[derive(Debug, Clone)]
pub struct NativeWindowInfo {
    pub token: i32,
    pub team: i32,
    pub workspaces: u32,
    pub frame: Rect,
    pub is_minimized: bool,
    pub is_active: bool,
    pub title: String,
    pub app_name: String,
}

#[derive(Debug, Clone)]
pub struct PreviewImage {
    pub width: u32,
    pub height: u32,
    /// Tightly packed BGRA pixel buffer matching GPUI `RenderImage`.
    pub bgra: Vec<u8>,
}

#[derive(Debug, Clone, Copy)]
pub struct DesktopMetrics {
    pub screen: Rect,
    pub deskbar: Option<Rect>,
    pub desktop_bg_rgb: u32,
}

impl Default for DesktopMetrics {
    fn default() -> Self {
        Self {
            screen: Rect::new(0.0, 0.0, 1920.0, 1080.0),
            deskbar: Some(Rect::new(0.0, 1048.0, 1920.0, 32.0)),
            desktop_bg_rgb: 0x336698,
        }
    }
}

#[cfg_attr(not(target_os = "haiku"), allow(dead_code))]
mod abi {
    use std::ffi::c_char;

    #[repr(C)]
    #[derive(Clone, Copy)]
    pub struct RenkuMcWindowTransform {
        pub token: i32,
        pub left: f32,
        pub top: f32,
        pub right: f32,
        pub bottom: f32,
        pub alpha: u8,
        pub z_order: i32,
    }

    #[repr(C)]
    #[derive(Default)]
    pub struct McDesktopMetrics {
        pub screen_w: f32,
        pub screen_h: f32,
        pub deskbar_x: f32,
        pub deskbar_y: f32,
        pub deskbar_w: f32,
        pub deskbar_h: f32,
        pub has_deskbar: u8,
        pub desktop_bg_r: u8,
        pub desktop_bg_g: u8,
        pub desktop_bg_b: u8,
    }

    #[repr(C)]
    pub struct McWindowInfo {
        pub token: i32,
        pub team: i32,
        pub workspaces: u32,
        pub frame_x: f32,
        pub frame_y: f32,
        pub frame_w: f32,
        pub frame_h: f32,
        pub is_minimized: u8,
        pub is_active: u8,
        pub title: [c_char; 256],
        pub app_name: [c_char; 128],
    }

    impl Default for McWindowInfo {
        fn default() -> Self {
            Self {
                token: 0,
                team: 0,
                workspaces: 0,
                frame_x: 0.0,
                frame_y: 0.0,
                frame_w: 0.0,
                frame_h: 0.0,
                is_minimized: 0,
                is_active: 0,
                title: [0; 256],
                app_name: [0; 128],
            }
        }
    }

    const _: () = {
        assert!(std::mem::size_of::<McDesktopMetrics>() == 28);
        assert!(std::mem::align_of::<McDesktopMetrics>() == 4);
        assert!(std::mem::offset_of!(McDesktopMetrics, has_deskbar) == 24);
        assert!(std::mem::size_of::<McWindowInfo>() == 416);
        assert!(std::mem::align_of::<McWindowInfo>() == 4);
        assert!(std::mem::offset_of!(McWindowInfo, frame_x) == 12);
        assert!(std::mem::offset_of!(McWindowInfo, title) == 30);
        assert!(std::mem::offset_of!(McWindowInfo, app_name) == 286);
    };
}

#[cfg(target_os = "haiku")]
mod ffi {
    pub use super::abi::{McDesktopMetrics, McWindowInfo};
    use std::ffi::c_char;

    unsafe extern "C" {
        pub fn renku_mc_cli_app_begin() -> i32;
        pub fn renku_mc_cli_app_end();
        pub fn renku_mc_query_desktop_metrics(out: *mut McDesktopMetrics) -> i32;
        pub fn renku_mc_workspace_layout(
            out_cols: *mut i32,
            out_rows: *mut i32,
            out_current: *mut i32,
        ) -> i32;
        pub fn renku_mc_activate_workspace(index: i32) -> i32;
        pub fn renku_mc_sync_workspace_mode(from_ws: i32, to_ws: i32, make_default: u8) -> i32;
        pub fn renku_mc_set_deskbar_hidden(hidden: u8) -> i32;
        pub fn renku_mc_run_native_workspace_slide(
            from_ws: i32,
            target_ws: i32,
            dir_x: f32,
            dir_y: f32,
            total_workspaces: i32,
            label: *const c_char,
            is_dark: u8,
            preview_progress: f32,
            keep_open: u8,
            reduce_motion: u8,
            force_overlay: u8,
        ) -> i32;
        pub fn renku_mc_set_workspace_layout(cols: i32, rows: i32) -> i32;
        pub fn renku_mc_keep_previews(keep: u8) -> i32;
        pub fn renku_mc_list_windows(
            workspace: i32,
            out: *mut McWindowInfo,
            max_count: i32,
        ) -> i32;
        pub fn renku_mc_capture_window_preview(
            token: i32,
            max_w: i32,
            max_h: i32,
            out_bgra: *mut u8,
            out_cap: i32,
            out_w: *mut i32,
            out_h: *mut i32,
        ) -> i32;
        pub fn renku_mc_preview_session_create(
            max_w: i32,
            max_h: i32,
        ) -> *mut std::ffi::c_void;
        pub fn renku_mc_preview_session_capture(
            session: *mut std::ffi::c_void,
            token: i32,
            out_bgra: *mut u8,
            out_cap: i32,
            out_w: *mut i32,
            out_h: *mut i32,
        ) -> i32;
        pub fn renku_mc_preview_session_destroy(session: *mut std::ffi::c_void);
        pub fn renku_mc_load_team_icon_bgra(
            team: i32,
            dim: i32,
            out_bgra: *mut u8,
            out_cap: i32,
        ) -> i32;
        pub fn renku_mc_focus_window(token: i32, workspace: i32) -> i32;
        pub fn renku_mc_set_window_workspaces(token: i32, workspaces: u32) -> i32;
        pub fn renku_mc_move_window_to_workspace(token: i32, workspace: i32) -> i32;
        pub fn renku_mc_snap_active_window(
            left: f32,
            top: f32,
            right: f32,
            bottom: f32,
        ) -> i32;
        pub fn renku_mc_install_global_shortcut(
            settings_path: *const c_char,
            command_display: *const c_char,
            argv: *const *const c_char,
            argc: i32,
            match_substr: *const c_char,
            key_code: u32,
            required_mods: u32,
            forbidden_mods: u32,
        ) -> i32;
        pub fn renku_mc_install_ipc_filter() -> i32;
        pub fn renku_mc_uninstall_ipc_filter();
        pub fn renku_mc_set_overlay_visible(visible: u8);
        pub fn renku_mc_set_ipc_wakeup(
            cb: Option<extern "C" fn(*mut std::ffi::c_void)>,
            user_data: *mut std::ffi::c_void,
        );
        pub fn renku_mc_poll_workspace_switch(out_dx: *mut i32, out_dy: *mut i32) -> i32;
        pub fn renku_mc_poll_dismiss() -> i32;
        pub fn renku_mc_poll_quit() -> i32;
        pub fn renku_mc_poll_quick_zoom() -> i32;
        pub fn renku_mc_is_team_mission_control(team: i32) -> i32;
        pub fn renku_mc_send_dismiss_to_running(team_hint: i32) -> i32;
        pub fn renku_mc_send_quit_to_running(team_hint: i32) -> i32;
        pub fn renku_mc_send_quick_zoom_to_running(team_hint: i32) -> i32;
        pub fn renku_mc_send_workspace_switch_to_running(dx: i32, dy: i32) -> i32;
        pub fn renku_mc_has_native_workspace_transition() -> i32;
        pub fn renku_mc_bounce_workspace_edge(dx: i32, dy: i32) -> i32;
        pub fn renku_mc_has_window_transforms() -> i32;
        pub fn renku_mc_set_window_transforms(
            items: *const super::abi::RenkuMcWindowTransform,
            count: i32,
            duration_ms: u32,
        ) -> i32;
        pub fn renku_mc_capture_screen_scaled(
            max_w: i32,
            max_h: i32,
            out_bgra: *mut u8,
            out_cap: i32,
            out_w: *mut i32,
            out_h: *mut i32,
        ) -> i32;
        pub fn renku_mc_capture_special_window(
            kind: i32,
            max_w: i32,
            max_h: i32,
            out_bgra: *mut u8,
            out_cap: i32,
            out_w: *mut i32,
            out_h: *mut i32,
            out_x: *mut f32,
            out_y: *mut f32,
            out_fw: *mut f32,
            out_fh: *mut f32,
        ) -> i32;
    }

    pub fn cstr_buf_to_string(buf: &[c_char]) -> String {
        let bytes: Vec<u8> = buf
            .iter()
            .take_while(|&&c| c != 0)
            .map(|&c| c as u8)
            .collect();
        String::from_utf8_lossy(&bytes).into_owned()
    }
}

/// Validates FFI BGRA output dimensions against `cap` and `MAX_CAPTURE_DIM`
/// using checked arithmetic so malformed C++ dimensions can never overflow or
/// read/truncate out of bounds.
pub fn validated_bgra_len(out_w: i32, out_h: i32, cap: usize) -> Option<usize> {
    const MAX_CAPTURE_DIM: i32 = 4096;
    if out_w <= 0 || out_h <= 0 || out_w > MAX_CAPTURE_DIM || out_h > MAX_CAPTURE_DIM {
        return None;
    }
    let used = (out_w as usize)
        .checked_mul(out_h as usize)?
        .checked_mul(4)?;
    (used <= cap).then_some(used)
}

#[cfg(target_os = "haiku")]
fn sanitize_rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect::new(
        if x.is_finite() { x.clamp(-32_768.0, 32_768.0) } else { 0.0 },
        if y.is_finite() { y.clamp(-32_768.0, 32_768.0) } else { 0.0 },
        if w.is_finite() { w.clamp(0.0, 32_768.0) } else { 0.0 },
        if h.is_finite() { h.clamp(0.0, 32_768.0) } else { 0.0 },
    )
}

pub fn query_desktop_metrics() -> DesktopMetrics {
    #[cfg(target_os = "haiku")]
    {
        let mut raw = ffi::McDesktopMetrics::default();
        // SAFETY: `raw` is a valid aligned `McDesktopMetrics` buffer verified by ABI asserts.
        if unsafe { ffi::renku_mc_query_desktop_metrics(&mut raw) } == 0
            && raw.screen_w.is_finite()
            && raw.screen_h.is_finite()
            && raw.screen_w > 64.0
            && raw.screen_h > 64.0
        {
            let screen_w = raw.screen_w.clamp(64.0, 16_384.0);
            let screen_h = raw.screen_h.clamp(64.0, 16_384.0);
            let deskbar = if raw.has_deskbar != 0
                && raw.deskbar_w.is_finite()
                && raw.deskbar_h.is_finite()
                && raw.deskbar_w > 0.0
                && raw.deskbar_h > 0.0
            {
                Some(sanitize_rect(
                    raw.deskbar_x,
                    raw.deskbar_y,
                    raw.deskbar_w,
                    raw.deskbar_h,
                ))
            } else {
                None
            };
            let bg = ((raw.desktop_bg_r as u32) << 16)
                | ((raw.desktop_bg_g as u32) << 8)
                | (raw.desktop_bg_b as u32);
            return DesktopMetrics {
                screen: Rect::new(0.0, 0.0, screen_w, screen_h),
                deskbar,
                desktop_bg_rgb: bg,
            };
        }
    }
    DesktopMetrics::default()
}

pub fn workspace_layout() -> (WorkspaceGrid, usize) {
    #[cfg(target_os = "haiku")]
    {
        let mut cols: i32 = 2;
        let mut rows: i32 = 1;
        let mut current: i32 = 0;
        // SAFETY: valid out pointers.
        if unsafe { ffi::renku_mc_workspace_layout(&mut cols, &mut rows, &mut current) } == 0
            && cols > 0
            && rows > 0
        {
            let grid = WorkspaceGrid::new(cols as usize, rows as usize);
            let cur = (current.max(0) as usize).min(grid.total() - 1);
            return (grid, cur);
        }
    }
    (WorkspaceGrid::new(3, 1), 0)
}

pub fn activate_workspace(index: usize) -> bool {
    let Ok(idx) = i32::try_from(index) else {
        return false;
    };
    #[cfg(target_os = "haiku")]
    {
        // SAFETY: validated i32 workspace index bounds-checked in C++.
        unsafe { ffi::renku_mc_activate_workspace(idx) == 0 }
    }
    #[cfg(not(target_os = "haiku"))]
    {
        let _ = idx;
        false
    }
}

/// RAII guard that holds a single process-lifetime CLI `BApplication` across
/// multi-step CLI commands like `--snap` (preventing sequential double
/// `BApplication` construction, MC-H4).
pub struct CliAppGuard {
    _private: (),
}

impl CliAppGuard {
    #[must_use]
    pub fn new() -> Self {
        #[cfg(target_os = "haiku")]
        // SAFETY: Reference-counted CLI BApplication begin paired with `Drop`.
        unsafe {
            let _ = ffi::renku_mc_cli_app_begin();
        }
        Self { _private: () }
    }
}

impl Default for CliAppGuard {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for CliAppGuard {
    fn drop(&mut self) {
        #[cfg(target_os = "haiku")]
        // SAFETY: Matches `renku_mc_cli_app_begin` called in `CliAppGuard::new`.
        unsafe {
            ffi::renku_mc_cli_app_end();
        }
    }
}

/// Ensures `to_ws` matches `from_ws`'s display mode before activation without
/// clobbering the user's persisted per-workspace resolution on disk (`make_default = false`).
pub fn sync_workspace_mode(from_ws: usize, to_ws: usize) -> bool {
    let (Ok(from_i), Ok(to_i)) = (i32::try_from(from_ws), i32::try_from(to_ws)) else {
        return false;
    };
    #[cfg(target_os = "haiku")]
    {
        // SAFETY: validated i32 workspace indices bounds-checked in C++.
        unsafe { ffi::renku_mc_sync_workspace_mode(from_i, to_i, 0) == 0 }
    }
    #[cfg(not(target_os = "haiku"))]
    {
        let _ = (from_i, to_i);
        false
    }
}

/// Temporarily hides or restores Deskbar (`RenkuDeskbar` or legacy `Deskbar`).
pub fn set_deskbar_hidden(hidden: bool) -> bool {
    #[cfg(target_os = "haiku")]
    {
        // SAFETY: plain boolean FFI.
        unsafe { ffi::renku_mc_set_deskbar_hidden(u8::from(hidden)) == 0 }
    }
    #[cfg(not(target_os = "haiku"))]
    {
        let _ = hidden;
        false
    }
}

/// Runs a zero-flash, VSync-locked 60 FPS native 2D `BWindow` + `BBitmap`
/// workspace slide (or elastic boundary bounce when at the edge of the grid),
/// syncing target workspace display mode beforehand and hiding both old and
/// new Deskbar for the duration of the slide.
#[expect(clippy::too_many_arguments, reason = "mirrors C ABI renku_mc_run_native_workspace_slide")]
pub fn run_native_workspace_slide(
    dir_x: f32,
    dir_y: f32,
    label_prefix: &str,
    force_dark: Option<bool>,
    preview_progress: Option<f32>,
    keep_open: bool,
    reduce_motion: bool,
    force_overlay: bool,
) -> bool {
    let safe_dx = if dir_x.is_finite() {
        dir_x.clamp(-1.0, 1.0)
    } else {
        0.0
    };
    let safe_dy = if dir_y.is_finite() {
        dir_y.clamp(-1.0, 1.0)
    } else {
        0.0
    };
    let safe_prog = preview_progress
        .filter(|v| v.is_finite())
        .map(|v| v.clamp(0.0, 1.0))
        .unwrap_or(-1.0);
    #[cfg(target_os = "haiku")]
    {
        let Ok(c_label) = std::ffi::CString::new(label_prefix) else {
            return false;
        };
        let dark_mode: u8 = match force_dark {
            Some(true) => 1,
            Some(false) => 0,
            None => 2, // auto-detect via ui_color inside single BApplication
        };
        // SAFETY: valid CString pointer and sanitized finite scalar parameters.
        unsafe {
            ffi::renku_mc_run_native_workspace_slide(
                -2,
                -2,
                safe_dx,
                safe_dy,
                0,
                c_label.as_ptr(),
                dark_mode,
                safe_prog,
                u8::from(keep_open),
                u8::from(reduce_motion),
                u8::from(force_overlay),
            ) == 0
        }
    }
    #[cfg(not(target_os = "haiku"))]
    {
        let _ = (
            safe_dx,
            safe_dy,
            safe_prog,
            label_prefix,
            force_dark,
            keep_open,
            reduce_motion,
            force_overlay,
        );
        false
    }
}

pub fn set_workspace_layout(grid: WorkspaceGrid) -> bool {
    #[cfg(target_os = "haiku")]
    {
        // SAFETY: bounds checked in C++.
        unsafe {
            ffi::renku_mc_set_workspace_layout(grid.columns as i32, grid.rows as i32) == 0
        }
    }
    #[cfg(not(target_os = "haiku"))]
    {
        let _ = grid;
        false
    }
}

pub fn keep_window_previews(keep: bool) -> bool {
    #[cfg(target_os = "haiku")]
    {
        // SAFETY: trivial boolean FFI.
        unsafe { ffi::renku_mc_keep_previews(u8::from(keep)) == 0 }
    }
    #[cfg(not(target_os = "haiku"))]
    {
        let _ = keep;
        false
    }
}

pub fn list_windows(workspace: i32) -> Vec<NativeWindowInfo> {
    #[cfg(target_os = "haiku")]
    {
        const MAX_WINS: usize = 64;
        let mut buf: Vec<ffi::McWindowInfo> = (0..MAX_WINS)
            .map(|_| ffi::McWindowInfo::default())
            .collect();
        // SAFETY: valid buffer of MAX_WINS entries.
        let n = unsafe { ffi::renku_mc_list_windows(workspace, buf.as_mut_ptr(), MAX_WINS as i32) };
        if n <= 0 {
            return Vec::new();
        }
        buf.into_iter()
            .take((n as usize).min(MAX_WINS))
            .map(|w| NativeWindowInfo {
                token: w.token,
                team: w.team,
                workspaces: w.workspaces,
                frame: sanitize_rect(w.frame_x, w.frame_y, w.frame_w, w.frame_h),
                is_minimized: w.is_minimized != 0,
                is_active: w.is_active != 0,
                title: ffi::cstr_buf_to_string(&w.title),
                app_name: ffi::cstr_buf_to_string(&w.app_name),
            })
            .collect()
    }
    #[cfg(not(target_os = "haiku"))]
    {
        let _ = workspace;
        Vec::new()
    }
}

pub fn capture_window_preview(token: i32, max_w: u32, max_h: u32) -> Option<PreviewImage> {
    #[cfg(target_os = "haiku")]
    {
        let mw = max_w.clamp(32, 1024);
        let mh = max_h.clamp(32, 768);
        let cap = (mw as usize).checked_mul(mh as usize)?.checked_mul(4)?;
        let cap_i32 = i32::try_from(cap).ok()?;
        let mut bgra = vec![0u8; cap];
        let mut out_w: i32 = 0;
        let mut out_h: i32 = 0;
        // SAFETY: `bgra` has exact byte capacity `cap_i32`.
        let rc = unsafe {
            ffi::renku_mc_capture_window_preview(
                token,
                mw as i32,
                mh as i32,
                bgra.as_mut_ptr(),
                cap_i32,
                &mut out_w,
                &mut out_h,
            )
        };
        if rc == 0
            && let Some(len) = validated_bgra_len(out_w, out_h, bgra.len())
        {
            bgra.truncate(len);
            return Some(PreviewImage {
                width: out_w as u32,
                height: out_h as u32,
                bgra,
            });
        }
    }
    #[cfg(not(target_os = "haiku"))]
    {
        let _ = (token, max_w, max_h);
    }
    None
}

/// Reusable offscreen `BBitmap` + scratch buffer session for live background
/// window-preview refreshes (avoids per-frame `AS_CREATE_BITMAP` and 1 MiB
/// `Vec<u8>` heap churn on unchanged frames).
pub struct PreviewCaptureSession {
    #[cfg(target_os = "haiku")]
    raw: *mut std::ffi::c_void,
    #[cfg(target_os = "haiku")]
    scratch: Vec<u8>,
    max_w: u32,
    max_h: u32,
}

// SAFETY: `PreviewCaptureSession` owns its underlying `McPreviewSession`
// exclusively (`&mut self` required to capture) and is never shared across
// threads concurrently.
unsafe impl Send for PreviewCaptureSession {}

impl PreviewCaptureSession {
    #[must_use]
    pub fn new(max_w: u32, max_h: u32) -> Self {
        let mw = max_w.clamp(32, 1280);
        let mh = max_h.clamp(32, 960);
        #[cfg(target_os = "haiku")]
        let (raw, scratch) = {
            // SAFETY: validated dimensions; returns null on failure.
            let raw = unsafe { ffi::renku_mc_preview_session_create(mw as i32, mh as i32) };
            let cap = (mw as usize).saturating_mul(mh as usize).saturating_mul(4);
            (raw, vec![0u8; cap])
        };
        Self {
            #[cfg(target_os = "haiku")]
            raw,
            #[cfg(target_os = "haiku")]
            scratch,
            max_w: mw,
            max_h: mh,
        }
    }

    /// Captures `token` into the reusable internal scratch buffer and returns a
    /// borrowed BGRA slice so unchanged frames can be hashed with zero heap
    /// allocations.
    pub fn capture_borrowed(&mut self, token: i32) -> Option<(u32, u32, &[u8])> {
        #[cfg(target_os = "haiku")]
        {
            let cap_i32 = i32::try_from(self.scratch.len()).ok()?;
            let mut w: i32 = 0;
            let mut h: i32 = 0;
            let rc = if self.raw.is_null() {
                // SAFETY: `self.scratch` has exact capacity `cap_i32`.
                unsafe {
                    ffi::renku_mc_capture_window_preview(
                        token,
                        self.max_w as i32,
                        self.max_h as i32,
                        self.scratch.as_mut_ptr(),
                        cap_i32,
                        &mut w,
                        &mut h,
                    )
                }
            } else {
                // SAFETY: exclusive `&mut self` access to `self.raw` and exact `cap_i32`.
                unsafe {
                    ffi::renku_mc_preview_session_capture(
                        self.raw,
                        token,
                        self.scratch.as_mut_ptr(),
                        cap_i32,
                        &mut w,
                        &mut h,
                    )
                }
            };
            if rc == 0
                && let Some(len) = validated_bgra_len(w, h, self.scratch.len())
            {
                return Some((w as u32, h as u32, &self.scratch[..len]));
            }
            None
        }
        #[cfg(not(target_os = "haiku"))]
        {
            let _ = (token, self.max_w, self.max_h);
            None
        }
    }

    pub fn capture(&mut self, token: i32) -> Option<PreviewImage> {
        let (width, height, slice) = self.capture_borrowed(token)?;
        Some(PreviewImage {
            width,
            height,
            bgra: slice.to_vec(),
        })
    }
}

impl Drop for PreviewCaptureSession {
    fn drop(&mut self) {
        #[cfg(target_os = "haiku")]
        if !self.raw.is_null() {
            // SAFETY: destroys exclusively owned `McPreviewSession` once.
            unsafe {
                ffi::renku_mc_preview_session_destroy(self.raw);
            }
            self.raw = std::ptr::null_mut();
        }
    }
}

pub fn load_team_icon_bgra(team: i32, dim: u32) -> Option<Vec<u8>> {
    #[cfg(target_os = "haiku")]
    {
        let d = dim.clamp(12, 64);
        let cap = (d as usize) * (d as usize) * 4;
        let mut bgra = vec![0u8; cap];
        // SAFETY: `bgra` has exact capacity `cap`.
        let rc = unsafe {
            ffi::renku_mc_load_team_icon_bgra(team, d as i32, bgra.as_mut_ptr(), cap as i32)
        };
        if rc == 0 {
            return Some(bgra);
        }
    }
    #[cfg(not(target_os = "haiku"))]
    {
        let _ = (team, dim);
    }
    None
}

pub fn focus_window(token: i32, workspace: usize) -> bool {
    let Ok(ws) = i32::try_from(workspace) else {
        return false;
    };
    #[cfg(target_os = "haiku")]
    {
        // SAFETY: validated token and i32 workspace index.
        unsafe { ffi::renku_mc_focus_window(token, ws) == 0 }
    }
    #[cfg(not(target_os = "haiku"))]
    {
        let _ = (token, ws);
        false
    }
}

pub fn set_window_workspaces(token: i32, workspaces: u32) -> bool {
    if workspaces == 0 {
        return false;
    }
    #[cfg(target_os = "haiku")]
    {
        // SAFETY: validated token and non-zero u32 workspace bitmask.
        unsafe { ffi::renku_mc_set_window_workspaces(token, workspaces) == 0 }
    }
    #[cfg(not(target_os = "haiku"))]
    {
        let _ = (token, workspaces);
        false
    }
}

pub fn move_window_to_workspace(token: i32, workspace: usize) -> bool {
    let Ok(ws) = i32::try_from(workspace) else {
        return false;
    };
    #[cfg(target_os = "haiku")]
    {
        // SAFETY: validated token and i32 workspace index.
        unsafe { ffi::renku_mc_move_window_to_workspace(token, ws) == 0 }
    }
    #[cfg(not(target_os = "haiku"))]
    {
        let _ = (token, ws);
        false
    }
}

pub fn snap_active_window(outer: Rect) -> Result<(), i32> {
    if !outer.x.is_finite()
        || !outer.y.is_finite()
        || !outer.w.is_finite()
        || !outer.h.is_finite()
        || outer.w <= 0.0
        || outer.h <= 0.0
    {
        return Err(-1);
    }
    let left = outer.x.clamp(-32_768.0, 32_768.0);
    let top = outer.y.clamp(-32_768.0, 32_768.0);
    let right = (outer.x + outer.w - 1.0).clamp(left, 32_768.0);
    let bottom = (outer.y + outer.h - 1.0).clamp(top, 32_768.0);
    #[cfg(target_os = "haiku")]
    {
        // SAFETY: validated finite rectangle passed by value.
        let rc = unsafe { ffi::renku_mc_snap_active_window(left, top, right, bottom) };
        if rc == 0 { Ok(()) } else { Err(rc) }
    }
    #[cfg(not(target_os = "haiku"))]
    {
        let _ = (left, top, right, bottom);
        Err(-1)
    }
}

pub fn install_global_shortcut(
    settings_path: &str,
    command_display: &str,
    argv: &[&str],
    match_substr: &str,
    key_code: u32,
    required_mods: u32,
    forbidden_mods: u32,
) -> bool {
    let Ok(argc) = i32::try_from(argv.len()) else {
        return false;
    };
    if argc <= 0 {
        return false;
    }
    #[cfg(target_os = "haiku")]
    {
        use std::ffi::{CString, c_char};
        let Ok(c_path) = CString::new(settings_path) else {
            return false;
        };
        let Ok(c_disp) = CString::new(command_display) else {
            return false;
        };
        let Ok(c_match) = CString::new(match_substr) else {
            return false;
        };
        let mut c_args = Vec::with_capacity(argv.len());
        for &a in argv {
            let Ok(ca) = CString::new(a) else {
                return false;
            };
            c_args.push(ca);
        }
        let ptrs: Vec<*const c_char> = c_args.iter().map(|s| s.as_ptr()).collect();
        // SAFETY: all CStrings live until after the FFI call completes; `argc == ptrs.len()`.
        unsafe {
            ffi::renku_mc_install_global_shortcut(
                c_path.as_ptr(),
                c_disp.as_ptr(),
                ptrs.as_ptr(),
                argc,
                c_match.as_ptr(),
                key_code,
                required_mods,
                forbidden_mods,
            ) == 0
        }
    }
    #[cfg(not(target_os = "haiku"))]
    {
        let _ = (
            settings_path,
            command_display,
            argc,
            match_substr,
            key_code,
            required_mods,
            forbidden_mods,
        );
        false
    }
}

static IPC_WAKER: std::sync::Mutex<Option<std::task::Waker>> = std::sync::Mutex::new(None);
static IPC_PENDING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn notify_ipc_event_for_wakeup() {
    IPC_PENDING.store(true, std::sync::atomic::Ordering::Release);
    let waker = IPC_WAKER.lock().ok().and_then(|mut slot| slot.take());
    if let Some(w) = waker {
        w.wake();
    }
}

#[cfg(target_os = "haiku")]
extern "C" fn ipc_wakeup_trampoline(_user_data: *mut std::ffi::c_void) {
    notify_ipc_event_for_wakeup();
}

/// Suspends the caller asynchronously at 0 Hz (zero polling timers, zero OS
/// threads) until `MissionControlIpcFilter` receives `'MCtg'`, `'MCsw'`, or
/// `'MCqt'` (or `uninstall_ipc_filter()` wakes it for clean teardown).
pub async fn wait_for_ipc_event() {
    use std::future::Future;
    use std::pin::Pin;
    use std::sync::atomic::Ordering;
    use std::task::{Context, Poll};

    struct WaitIpcFuture;
    impl Future for WaitIpcFuture {
        type Output = ();
        fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
            if IPC_PENDING.swap(false, Ordering::AcqRel) {
                return Poll::Ready(());
            }
            if let Ok(mut slot) = IPC_WAKER.lock() {
                *slot = Some(cx.waker().clone());
            }
            if IPC_PENDING.swap(false, Ordering::AcqRel) {
                return Poll::Ready(());
            }
            Poll::Pending
        }
    }
    WaitIpcFuture.await
}

pub fn set_overlay_visible_ipc(visible: bool) {
    #[cfg(target_os = "haiku")]
    {
        // SAFETY: atomic store in C++ bridge.
        unsafe {
            ffi::renku_mc_set_overlay_visible(u8::from(visible));
        }
    }
    #[cfg(not(target_os = "haiku"))]
    {
        let _ = visible;
    }
}

pub fn install_ipc_filter() {
    #[cfg(target_os = "haiku")]
    {
        // SAFETY: installs once on live `be_app` and wires static trampoline.
        unsafe {
            ffi::renku_mc_set_ipc_wakeup(Some(ipc_wakeup_trampoline), std::ptr::null_mut());
            ffi::renku_mc_install_ipc_filter();
        }
    }
}

pub fn uninstall_ipc_filter() {
    #[cfg(target_os = "haiku")]
    {
        // SAFETY: clears wakeup callback and removes filter while `be_app` is alive.
        unsafe {
            ffi::renku_mc_set_ipc_wakeup(None, std::ptr::null_mut());
            ffi::renku_mc_uninstall_ipc_filter();
        }
    }
    notify_ipc_event_for_wakeup();
}

pub fn poll_workspace_switch_ipc() -> Option<(i32, i32)> {
    #[cfg(target_os = "haiku")]
    {
        let mut dx: i32 = 0;
        let mut dy: i32 = 0;
        // SAFETY: valid out pointers.
        if unsafe { ffi::renku_mc_poll_workspace_switch(&mut dx, &mut dy) } != 0 {
            return Some((dx, dy));
        }
    }
    None
}

pub fn poll_dismiss_ipc() -> bool {
    #[cfg(target_os = "haiku")]
    {
        // SAFETY: atomic flag exchange.
        unsafe { ffi::renku_mc_poll_dismiss() != 0 }
    }
    #[cfg(not(target_os = "haiku"))]
    {
        false
    }
}

pub fn poll_quit_ipc() -> bool {
    #[cfg(target_os = "haiku")]
    {
        // SAFETY: atomic flag exchange.
        unsafe { ffi::renku_mc_poll_quit() != 0 }
    }
    #[cfg(not(target_os = "haiku"))]
    {
        false
    }
}

pub fn poll_quick_zoom_ipc() -> bool {
    #[cfg(target_os = "haiku")]
    {
        // SAFETY: atomic flag exchange.
        unsafe { ffi::renku_mc_poll_quick_zoom() != 0 }
    }
    #[cfg(not(target_os = "haiku"))]
    {
        false
    }
}

pub fn send_dismiss_to_running(team_hint: Option<i32>) -> bool {
    #[cfg(target_os = "haiku")]
    {
        // SAFETY: sends BMessage('MCtg') via BMessenger to verified Exposé team.
        unsafe { ffi::renku_mc_send_dismiss_to_running(team_hint.unwrap_or(-1)) != 0 }
    }
    #[cfg(not(target_os = "haiku"))]
    {
        let _ = team_hint;
        false
    }
}

pub fn send_quit_to_running(team_hint: Option<i32>) -> bool {
    #[cfg(target_os = "haiku")]
    {
        // SAFETY: sends BMessage('MCqt') via BMessenger to verified Exposé team.
        unsafe { ffi::renku_mc_send_quit_to_running(team_hint.unwrap_or(-1)) != 0 }
    }
    #[cfg(not(target_os = "haiku"))]
    {
        let _ = team_hint;
        false
    }
}

pub fn send_quick_zoom_to_running(team_hint: Option<i32>) -> bool {
    #[cfg(target_os = "haiku")]
    {
        // SAFETY: sends BMessage('MCqz') via BMessenger to verified Exposé team.
        unsafe { ffi::renku_mc_send_quick_zoom_to_running(team_hint.unwrap_or(-1)) != 0 }
    }
    #[cfg(not(target_os = "haiku"))]
    {
        let _ = team_hint;
        false
    }
}

pub fn send_workspace_switch_to_running(dx: i32, dy: i32) -> bool {
    #[cfg(target_os = "haiku")]
    {
        // SAFETY: plain integer arguments.
        unsafe { ffi::renku_mc_send_workspace_switch_to_running(dx, dy) != 0 }
    }
    #[cfg(not(target_os = "haiku"))]
    {
        let _ = (dx, dy);
        false
    }
}

pub fn has_native_workspace_transition() -> bool {
    #[cfg(target_os = "haiku")]
    {
        // SAFETY: runtime dlsym probe only.
        unsafe { ffi::renku_mc_has_native_workspace_transition() != 0 }
    }
    #[cfg(not(target_os = "haiku"))]
    {
        false
    }
}

pub fn bounce_workspace_edge(dx: i32, dy: i32) -> bool {
    #[cfg(target_os = "haiku")]
    {
        // SAFETY: plain integer arguments.
        unsafe { ffi::renku_mc_bounce_workspace_edge(dx, dy) == 0 }
    }
    #[cfg(not(target_os = "haiku"))]
    {
        let _ = (dx, dy);
        false
    }
}

/// Target transform for a single live desktop window inside the `app_server`
/// Compositor (`AS_SET_WINDOW_TRANSFORMS`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WindowTransformSpec {
    pub token: i32,
    pub target: Rect,
    pub alpha: u8,
    pub z_order: i32,
}

/// Converts a `Rect` (origin + width/height) to Haiku inclusive `BRect` edges.
#[must_use]
pub fn rect_to_inclusive_edges(r: Rect) -> (f32, f32, f32, f32) {
    let left = r.x.round();
    let top = r.y.round();
    let right = (r.x + r.w.max(4.0) - 1.0).round();
    let bottom = (r.y + r.h.max(4.0) - 1.0).round();
    (left, top, right, bottom)
}

pub fn has_window_transforms() -> bool {
    #[cfg(target_os = "haiku")]
    {
        // SAFETY: runtime dlsym + no-op probe against app_server.
        unsafe { ffi::renku_mc_has_window_transforms() != 0 }
    }
    #[cfg(not(target_os = "haiku"))]
    {
        false
    }
}

pub fn set_window_transforms(specs: &[WindowTransformSpec], duration_ms: u32) -> bool {
    #[cfg(target_os = "haiku")]
    {
        let count = specs.len().min(64);
        let mut raw = Vec::with_capacity(count);
        for spec in specs.iter().take(count) {
            let (left, top, right, bottom) = rect_to_inclusive_edges(spec.target);
            raw.push(abi::RenkuMcWindowTransform {
                token: spec.token,
                left,
                top,
                right,
                bottom,
                alpha: spec.alpha,
                z_order: spec.z_order,
            });
        }
        let ptr = if raw.is_empty() {
            std::ptr::null()
        } else {
            raw.as_ptr()
        };
        // SAFETY: `raw` lives for the full FFI call and `count <= 64`.
        unsafe { ffi::renku_mc_set_window_transforms(ptr, count as i32, duration_ms) == 0 }
    }
    #[cfg(not(target_os = "haiku"))]
    {
        let _ = (specs, duration_ms);
        false
    }
}

pub fn clear_window_transforms(duration_ms: u32) -> bool {
    set_window_transforms(&[], duration_ms)
}

pub fn capture_screen_scaled(max_w: u32, max_h: u32) -> Option<PreviewImage> {
    #[cfg(target_os = "haiku")]
    {
        let mw = max_w.clamp(64, 1920);
        let mh = max_h.clamp(64, 1200);
        let cap = (mw as usize).checked_mul(mh as usize)?.checked_mul(4)?;
        let cap_i32 = i32::try_from(cap).ok()?;
        let mut bgra = vec![0u8; cap];
        let mut out_w: i32 = 0;
        let mut out_h: i32 = 0;
        // SAFETY: `bgra` has exact byte capacity `cap_i32`.
        let rc = unsafe {
            ffi::renku_mc_capture_screen_scaled(
                mw as i32,
                mh as i32,
                bgra.as_mut_ptr(),
                cap_i32,
                &mut out_w,
                &mut out_h,
            )
        };
        if rc == 0
            && let Some(len) = validated_bgra_len(out_w, out_h, bgra.len())
        {
            bgra.truncate(len);
            return Some(PreviewImage {
                width: out_w as u32,
                height: out_h as u32,
                bgra,
            });
        }
    }
    #[cfg(not(target_os = "haiku"))]
    {
        let _ = (max_w, max_h);
    }
    None
}

pub fn is_team_mission_control(team: i32) -> bool {
    #[cfg(target_os = "haiku")]
    {
        // SAFETY: pure read-only BRoster team signature check.
        unsafe { ffi::renku_mc_is_team_mission_control(team) != 0 }
    }
    #[cfg(all(not(target_os = "haiku"), target_os = "linux"))]
    {
        if team <= 10 {
            return false;
        }
        std::fs::read_to_string(format!("/proc/{team}/comm"))
            .map(|c| {
                let name = c.trim();
                name.eq_ignore_ascii_case("renku-mission-control")
                    || name.eq_ignore_ascii_case("MissionControl")
                    || name.eq_ignore_ascii_case("RenkuMissionControl")
            })
            .unwrap_or(false)
    }
    #[cfg(all(not(target_os = "haiku"), not(target_os = "linux")))]
    {
        let _ = team;
        false
    }
}

pub fn capture_special_window(
    is_deskbar: bool,
    max_w: u32,
    max_h: u32,
) -> Option<(PreviewImage, Rect)> {
    #[cfg(target_os = "haiku")]
    {
        let mw = max_w.clamp(32, 1280);
        let mh = max_h.clamp(32, 960);
        let cap = (mw as usize).checked_mul(mh as usize)?.checked_mul(4)?;
        let cap_i32 = i32::try_from(cap).ok()?;
        let mut bgra = vec![0u8; cap];
        let mut out_w: i32 = 0;
        let mut out_h: i32 = 0;
        let mut fx: f32 = 0.0;
        let mut fy: f32 = 0.0;
        let mut fw: f32 = 0.0;
        let mut fh: f32 = 0.0;
        // SAFETY: `bgra` has exact capacity `cap_i32` and out pointers are valid.
        let rc = unsafe {
            ffi::renku_mc_capture_special_window(
                i32::from(is_deskbar),
                mw as i32,
                mh as i32,
                bgra.as_mut_ptr(),
                cap_i32,
                &mut out_w,
                &mut out_h,
                &mut fx,
                &mut fy,
                &mut fw,
                &mut fh,
            )
        };
        if rc == 0
            && let Some(len) = validated_bgra_len(out_w, out_h, bgra.len())
        {
            bgra.truncate(len);
            return Some((
                PreviewImage {
                    width: out_w as u32,
                    height: out_h as u32,
                    bgra,
                },
                sanitize_rect(fx, fy, fw, fh),
            ));
        }
    }
    #[cfg(not(target_os = "haiku"))]
    {
        let _ = (is_deskbar, max_w, max_h);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validated_bgra_len_rejects_negative_zero_overflow_and_oversized_dims() {
        assert_eq!(validated_bgra_len(100, 50, 100 * 50 * 4), Some(20_000));
        assert_eq!(validated_bgra_len(100, 50, 19_999), None);
        assert_eq!(validated_bgra_len(0, 50, 100_000), None);
        assert_eq!(validated_bgra_len(-1, 50, 100_000), None);
        assert_eq!(validated_bgra_len(5000, 10, usize::MAX), None);
        assert_eq!(validated_bgra_len(i32::MAX, i32::MAX, usize::MAX), None);
    }

    #[test]
    fn rect_to_inclusive_edges_maps_width_height_to_haiku_brect() {
        assert_eq!(
            rect_to_inclusive_edges(Rect::new(10.0, 20.0, 400.0, 300.0)),
            (10.0, 20.0, 409.0, 319.0)
        );
        assert_eq!(
            rect_to_inclusive_edges(Rect::new(5.0, 6.0, 0.0, 1.0)),
            (5.0, 6.0, 8.0, 9.0)
        );
    }
}
