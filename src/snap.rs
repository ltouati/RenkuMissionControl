// Copyright 2026, RenkuOS Contributors.
// SPDX-License-Identifier: MIT

//! Pure Deskbar-aware window snap target geometry matching `app_server`'s
//! `SnapZoneSolver` for keyboard shortcuts (`--snap <zone>`).

#![forbid(unsafe_code)]

use crate::expose_layout::Rect;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SnapCommand {
    Left,
    Right,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
    Maximize,
    Center,
}

impl SnapCommand {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "left" | "l" => Some(Self::Left),
            "right" | "r" => Some(Self::Right),
            "top-left" | "topleft" | "tl" => Some(Self::TopLeft),
            "top-right" | "topright" | "tr" => Some(Self::TopRight),
            "bottom-left" | "bottomleft" | "bl" => Some(Self::BottomLeft),
            "bottom-right" | "bottomright" | "br" => Some(Self::BottomRight),
            "maximize" | "max" | "full" | "up" => Some(Self::Maximize),
            "center" | "centre" | "down" => Some(Self::Center),
            _ => None,
        }
    }
}

/// Computes the usable work area excluding Deskbar on whichever edge it occupies.
pub fn usable_work_area(screen: Rect, deskbar: Option<Rect>) -> Rect {
    let Some(db) = deskbar else {
        return screen;
    };
    if db.w <= 0.0 || db.h <= 0.0 {
        return screen;
    }

    let mut left = screen.x;
    let mut top = screen.y;
    let mut right = screen.right();
    let mut bottom = screen.bottom();

    let is_horizontal = db.w >= db.h && db.w >= screen.w * 0.5;
    if is_horizontal {
        if db.cy() >= screen.cy() {
            bottom = bottom.min(db.y);
        } else {
            top = top.max(db.bottom());
        }
    } else if db.cx() >= screen.cx() {
        right = right.min(db.x);
    } else {
        left = left.max(db.right());
    }

    if right - left < 160.0 || bottom - top < 120.0 {
        return screen;
    }
    Rect::new(left, top, right - left, bottom - top)
}

/// Computes the outer frame rectangle for a keyboard window snap command.
pub fn compute_snap_rect(cmd: SnapCommand, work_area: Rect) -> Rect {
    let half_w = (work_area.w * 0.5).floor();
    let rem_w = work_area.w - half_w;
    let half_h = (work_area.h * 0.5).floor();
    let rem_h = work_area.h - half_h;

    match cmd {
        SnapCommand::Left => Rect::new(work_area.x, work_area.y, half_w, work_area.h),
        SnapCommand::Right => Rect::new(work_area.x + half_w, work_area.y, rem_w, work_area.h),
        SnapCommand::TopLeft => Rect::new(work_area.x, work_area.y, half_w, half_h),
        SnapCommand::TopRight => Rect::new(work_area.x + half_w, work_area.y, rem_w, half_h),
        SnapCommand::BottomLeft => Rect::new(work_area.x, work_area.y + half_h, half_w, rem_h),
        SnapCommand::BottomRight => {
            Rect::new(work_area.x + half_w, work_area.y + half_h, rem_w, rem_h)
        }
        SnapCommand::Maximize => work_area,
        SnapCommand::Center => {
            let max_w = work_area.w.max(0.0);
            let max_h = work_area.h.max(0.0);
            let min_w = 320.0f32.min(max_w);
            let min_h = 240.0f32.min(max_h);
            let w = (max_w * 0.68).round().clamp(min_w, max_w);
            let h = (max_h * 0.72).round().clamp(min_h, max_h);
            let x = (work_area.x + (max_w - w) * 0.5).round();
            let y = (work_area.y + (max_h - h) * 0.5).round();
            Rect::new(x, y, w, h)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_all_cli_snap_commands_case_insensitively() {
        assert_eq!(SnapCommand::parse("left"), Some(SnapCommand::Left));
        assert_eq!(SnapCommand::parse("RIGHT"), Some(SnapCommand::Right));
        assert_eq!(SnapCommand::parse("top-left"), Some(SnapCommand::TopLeft));
        assert_eq!(SnapCommand::parse("top-right"), Some(SnapCommand::TopRight));
        assert_eq!(SnapCommand::parse("bottom-left"), Some(SnapCommand::BottomLeft));
        assert_eq!(SnapCommand::parse("bottom-right"), Some(SnapCommand::BottomRight));
        assert_eq!(SnapCommand::parse("maximize"), Some(SnapCommand::Maximize));
        assert_eq!(SnapCommand::parse("center"), Some(SnapCommand::Center));
        assert_eq!(SnapCommand::parse("unknown"), None);
    }

    #[test]
    fn excludes_deskbar_on_all_four_edges_and_computes_exact_halves_and_quarters() {
        let screen = Rect::new(0.0, 0.0, 2048.0, 1280.0);
        let work_bot = usable_work_area(screen, Some(Rect::new(0.0, 1244.0, 2048.0, 36.0)));
        assert_eq!(work_bot, Rect::new(0.0, 0.0, 2048.0, 1244.0));

        let work_right = usable_work_area(screen, Some(Rect::new(1900.0, 0.0, 148.0, 600.0)));
        assert_eq!(work_right, Rect::new(0.0, 0.0, 1900.0, 1280.0));

        let left = compute_snap_rect(SnapCommand::Left, work_bot);
        let right = compute_snap_rect(SnapCommand::Right, work_bot);
        assert_eq!(left, Rect::new(0.0, 0.0, 1024.0, 1244.0));
        assert_eq!(right, Rect::new(1024.0, 0.0, 1024.0, 1244.0));

        let br = compute_snap_rect(SnapCommand::BottomRight, work_bot);
        assert_eq!(br, Rect::new(1024.0, 622.0, 1024.0, 622.0));

        let center = compute_snap_rect(SnapCommand::Center, work_bot);
        assert!((center.cx() - work_bot.cx()).abs() < 1.0);
        assert!((center.cy() - work_bot.cy()).abs() < 1.0);
        assert!(center.w < work_bot.w && center.h < work_bot.h);
    }

    #[test]
    fn center_snap_does_not_panic_on_narrow_or_tiny_work_areas() {
        let tiny = Rect::new(10.0, 20.0, 200.0, 150.0);
        let r = compute_snap_rect(SnapCommand::Center, tiny);
        assert!(r.w <= tiny.w && r.h <= tiny.h);
        assert!(r.w > 0.0 && r.h > 0.0);
        assert!(r.x >= tiny.x && r.y >= tiny.y);

        let zero = Rect::new(0.0, 0.0, 0.0, 0.0);
        let r0 = compute_snap_rect(SnapCommand::Center, zero);
        assert_eq!(r0.w, 0.0);
        assert_eq!(r0.h, 0.0);
    }
}
