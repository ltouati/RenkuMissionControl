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

#[cfg(target_os = "haiku")]
mod ffi {
    use std::ffi::c_char;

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

    unsafe extern "C" {
        pub fn renku_mc_query_desktop_metrics(out: *mut McDesktopMetrics) -> i32;
        pub fn renku_mc_workspace_layout(
            out_cols: *mut i32,
            out_rows: *mut i32,
            out_current: *mut i32,
        ) -> i32;
        pub fn renku_mc_activate_workspace(index: i32) -> i32;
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
        pub fn renku_mc_load_team_icon_bgra(
            team: i32,
            dim: i32,
            out_bgra: *mut u8,
            out_cap: i32,
        ) -> i32;
        pub fn renku_mc_focus_window(token: i32, workspace: i32) -> i32;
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

pub fn query_desktop_metrics() -> DesktopMetrics {
    #[cfg(target_os = "haiku")]
    {
        let mut raw = ffi::McDesktopMetrics::default();
        // SAFETY: `raw` is a valid aligned `McDesktopMetrics` buffer.
        if unsafe { ffi::renku_mc_query_desktop_metrics(&mut raw) } == 0
            && raw.screen_w > 64.0
            && raw.screen_h > 64.0
        {
            let deskbar = if raw.has_deskbar != 0 && raw.deskbar_w > 0.0 && raw.deskbar_h > 0.0 {
                Some(Rect::new(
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
                screen: Rect::new(0.0, 0.0, raw.screen_w, raw.screen_h),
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
    #[cfg(target_os = "haiku")]
    {
        // SAFETY: bounds checked in C++.
        return unsafe { ffi::renku_mc_activate_workspace(index as i32) } == 0;
    }
    #[cfg(not(target_os = "haiku"))]
    {
        let _ = index;
        false
    }
}

pub fn set_workspace_layout(grid: WorkspaceGrid) -> bool {
    #[cfg(target_os = "haiku")]
    {
        // SAFETY: bounds checked in C++.
        return unsafe {
            ffi::renku_mc_set_workspace_layout(grid.columns as i32, grid.rows as i32)
        } == 0;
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
        return unsafe { ffi::renku_mc_keep_previews(u8::from(keep)) } == 0;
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
        return buf
            .into_iter()
            .take(n as usize)
            .map(|w| NativeWindowInfo {
                token: w.token,
                team: w.team,
                workspaces: w.workspaces,
                frame: Rect::new(w.frame_x, w.frame_y, w.frame_w, w.frame_h),
                is_minimized: w.is_minimized != 0,
                is_active: w.is_active != 0,
                title: ffi::cstr_buf_to_string(&w.title),
                app_name: ffi::cstr_buf_to_string(&w.app_name),
            })
            .collect();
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
        let cap = (mw as usize) * (mh as usize) * 4;
        let mut bgra = vec![0u8; cap];
        let mut out_w: i32 = 0;
        let mut out_h: i32 = 0;
        // SAFETY: `bgra` has exact byte capacity `cap`.
        let rc = unsafe {
            ffi::renku_mc_capture_window_preview(
                token,
                mw as i32,
                mh as i32,
                bgra.as_mut_ptr(),
                cap as i32,
                &mut out_w,
                &mut out_h,
            )
        };
        if rc == 0 && out_w > 0 && out_h > 0 {
            let len = (out_w as usize) * (out_h as usize) * 4;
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
    #[cfg(target_os = "haiku")]
    {
        // SAFETY: validated token and workspace index.
        return unsafe { ffi::renku_mc_focus_window(token, workspace as i32) } == 0;
    }
    #[cfg(not(target_os = "haiku"))]
    {
        let _ = (token, workspace);
        false
    }
}

pub fn move_window_to_workspace(token: i32, workspace: usize) -> bool {
    #[cfg(target_os = "haiku")]
    {
        // SAFETY: validated token and workspace index.
        return unsafe { ffi::renku_mc_move_window_to_workspace(token, workspace as i32) } == 0;
    }
    #[cfg(not(target_os = "haiku"))]
    {
        let _ = (token, workspace);
        false
    }
}

pub fn snap_active_window(outer: Rect) -> Result<(), i32> {
    #[cfg(target_os = "haiku")]
    {
        // SAFETY: finite rectangle passed by value.
        let rc = unsafe {
            ffi::renku_mc_snap_active_window(
                outer.x,
                outer.y,
                outer.right() - 1.0,
                outer.bottom() - 1.0,
            )
        };
        return if rc == 0 { Ok(()) } else { Err(rc) };
    }
    #[cfg(not(target_os = "haiku"))]
    {
        let _ = outer;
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
        // SAFETY: all CStrings live until after the FFI call completes.
        return unsafe {
            ffi::renku_mc_install_global_shortcut(
                c_path.as_ptr(),
                c_disp.as_ptr(),
                ptrs.as_ptr(),
                ptrs.len() as i32,
                c_match.as_ptr(),
                key_code,
                required_mods,
                forbidden_mods,
            )
        } == 0;
    }
    #[cfg(not(target_os = "haiku"))]
    {
        let _ = (
            settings_path,
            command_display,
            argv,
            match_substr,
            key_code,
            required_mods,
            forbidden_mods,
        );
        false
    }
}
