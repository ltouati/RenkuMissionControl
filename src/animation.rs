// Copyright 2026, RenkuOS Contributors.
// SPDX-License-Identifier: MIT

//! Keyframe-powered enter/exit morph, top-strip slide, and staggered card reveal
//! timelines for Mission Control using the `keyframe` Rust animation library,
//! paired with GPUI's native `SpringAnimation` for interactive hover/focus motion.

#![forbid(unsafe_code)]

use crate::expose_layout::Rect;
use keyframe::functions::{EaseInOutCubic, EaseOutCubic, EaseOutQuart, EaseOutQuint, Hold, Linear};
use keyframe::{AnimationSequence, ease, keyframes};

pub const ENTER_DURATION_SECS: f32 = 0.24;
pub const EXIT_DURATION_SECS: f32 = 0.17;
pub const MAX_VIGNETTE_ALPHA: f32 = 0.42;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimelinePhase {
    Entering,
    Open,
    Exiting { focus_token: Option<i32> },
    Dismissed { focus_token: Option<i32> },
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TimelinePose {
    /// Progress of the window morph from desktop frame (`0.0`) to Exposé slot (`1.0`).
    pub morph_t: f32,
    /// Backdrop darkening vignette alpha (`0.0 ..= MAX_VIGNETTE_ALPHA`).
    pub vignette_alpha: f32,
    /// Top workspace strip Y translation (`-strip_height ..= 0.0`).
    pub strip_offset_y: f32,
    /// Title pill opacity (`0.0 ..= 1.0`), staggered cleanly after cards separate.
    pub pill_alpha: f32,
    /// Title pill subtle vertical rise offset (`8.0 ..= 0.0`).
    pub pill_offset_y: f32,
    pub phase: TimelinePhase,
}

#[derive(Debug, Clone)]
pub struct MissionTimeline {
    phase: TimelinePhase,
    elapsed_secs: f32,
    strip_height: f32,
    reduce_motion: bool,
    exit_start_progress: f32,
    last_morph_t: f32,
}

impl MissionTimeline {
    pub fn new(strip_height: f32, reduce_motion: bool) -> Self {
        Self {
            phase: TimelinePhase::Entering,
            elapsed_secs: 0.0,
            strip_height: strip_height.max(1.0),
            reduce_motion,
            exit_start_progress: 1.0,
            last_morph_t: 0.0,
        }
    }

    pub fn advance(&mut self, dt_secs: f32) -> TimelinePose {
        let dt = dt_secs.clamp(0.0, 0.5);

        if self.reduce_motion {
            return match self.phase {
                TimelinePhase::Entering | TimelinePhase::Open => {
                    self.phase = TimelinePhase::Open;
                    self.last_morph_t = 1.0;
                    self.pose_for_progress(1.0)
                }
                TimelinePhase::Exiting { focus_token }
                | TimelinePhase::Dismissed { focus_token } => {
                    self.phase = TimelinePhase::Dismissed { focus_token };
                    self.last_morph_t = 0.0;
                    self.pose_for_progress(0.0)
                }
            };
        }

        match self.phase {
            TimelinePhase::Entering => {
                self.elapsed_secs += dt;
                let u = (self.elapsed_secs / ENTER_DURATION_SECS).clamp(0.0, 1.0);
                if u >= 1.0 {
                    self.phase = TimelinePhase::Open;
                    self.last_morph_t = 1.0;
                    self.pose_for_progress(1.0)
                } else {
                    let morph_t = ease(EaseOutQuint, 0.0f32, 1.0f32, u);
                    let vignette_alpha = ease(EaseOutCubic, 0.0f32, MAX_VIGNETTE_ALPHA, u);
                    let strip_offset_y = ease(EaseOutQuart, -self.strip_height, 0.0f32, u);
                    let (pill_alpha, pill_offset_y) = sample_staggered_pill_sequence(u);
                    self.last_morph_t = morph_t;
                    TimelinePose {
                        morph_t,
                        vignette_alpha,
                        strip_offset_y,
                        pill_alpha,
                        pill_offset_y,
                        phase: TimelinePhase::Entering,
                    }
                }
            }
            TimelinePhase::Open => {
                self.last_morph_t = 1.0;
                self.pose_for_progress(1.0)
            }
            TimelinePhase::Exiting { focus_token } => {
                self.elapsed_secs += dt;
                let u = (self.elapsed_secs / EXIT_DURATION_SECS).clamp(0.0, 1.0);
                if u >= 1.0 {
                    self.phase = TimelinePhase::Dismissed { focus_token };
                    self.last_morph_t = 0.0;
                    self.pose_for_progress(0.0)
                } else {
                    let start = self.exit_start_progress;
                    let morph_t = ease(EaseInOutCubic, start, 0.0f32, u);
                    let vignette_alpha =
                        ease(EaseOutCubic, MAX_VIGNETTE_ALPHA * start, 0.0f32, u);
                    let strip_offset_y =
                        ease(EaseInOutCubic, -self.strip_height * (1.0 - start), -self.strip_height, u);
                    // Fade title pills out cleanly during the first 45% of exit
                    let pill_u = (u / 0.45).clamp(0.0, 1.0);
                    let pill_alpha = ease(EaseOutCubic, start, 0.0f32, pill_u);
                    let pill_offset_y = ease(EaseOutCubic, 0.0f32, 6.0f32, pill_u);
                    self.last_morph_t = morph_t;
                    TimelinePose {
                        morph_t,
                        vignette_alpha,
                        strip_offset_y,
                        pill_alpha,
                        pill_offset_y,
                        phase: TimelinePhase::Exiting { focus_token },
                    }
                }
            }
            TimelinePhase::Dismissed { .. } => {
                self.last_morph_t = 0.0;
                self.pose_for_progress(0.0)
            }
        }
    }

    pub fn start_exit(&mut self, focus_token: Option<i32>) {
        if matches!(
            self.phase,
            TimelinePhase::Exiting { .. } | TimelinePhase::Dismissed { .. }
        ) {
            return;
        }
        self.exit_start_progress = self.last_morph_t.clamp(0.05, 1.0);
        self.elapsed_secs = 0.0;
        self.phase = TimelinePhase::Exiting { focus_token };
    }

    pub fn is_animating(&self) -> bool {
        if self.reduce_motion {
            return false;
        }
        matches!(
            self.phase,
            TimelinePhase::Entering | TimelinePhase::Exiting { .. }
        )
    }

    pub fn phase(&self) -> TimelinePhase {
        self.phase
    }

    fn pose_for_progress(&self, p: f32) -> TimelinePose {
        TimelinePose {
            morph_t: p,
            vignette_alpha: MAX_VIGNETTE_ALPHA * p,
            strip_offset_y: -self.strip_height * (1.0 - p),
            pill_alpha: p,
            pill_offset_y: 8.0 * (1.0 - p),
            phase: self.phase,
        }
    }
}

/// Evaluates a 2-phase `keyframe::AnimationSequence` for staggered title pills:
/// held invisible while windows separate (`0.0..0.38`), then eased in smoothly
/// (`0.38..1.0`).
fn sample_staggered_pill_sequence(u: f32) -> (f32, f32) {
    let mut alpha_seq: AnimationSequence<f32> = keyframes![
        (0.0, 0.0, Hold),
        (0.0, 0.38, EaseOutCubic),
        (1.0, 1.0, Linear)
    ];
    alpha_seq.advance_to(u as f64);

    let mut rise_seq: AnimationSequence<f32> = keyframes![
        (8.0, 0.0, Hold),
        (8.0, 0.38, EaseOutCubic),
        (0.0, 1.0, Linear)
    ];
    rise_seq.advance_to(u as f64);

    (alpha_seq.now().clamp(0.0, 1.0), rise_seq.now())
}

/// Tweens between two `Rect` frames using `keyframe::ease(Linear, ...)` on top
/// of an already-eased morph factor `t`.
pub fn interpolate_rect(from: Rect, to: Rect, t: f32) -> Rect {
    ease(Linear, from, to, t.clamp(0.0, 1.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enter_timeline_animates_smoothly_from_zero_to_open() {
        let mut tl = MissionTimeline::new(112.0, false);
        assert!(tl.is_animating());

        let p0 = tl.advance(0.0);
        assert_eq!(p0.phase, TimelinePhase::Entering);
        assert!(p0.morph_t < 0.01);
        assert!(p0.strip_offset_y <= -110.0);
        assert!(p0.pill_alpha < 0.05);

        let p_mid = tl.advance(ENTER_DURATION_SECS * 0.5);
        assert_eq!(p_mid.phase, TimelinePhase::Entering);
        assert!(p_mid.morph_t > 0.70 && p_mid.morph_t < 0.995, "mid={}", p_mid.morph_t);
        assert!(p_mid.vignette_alpha > 0.20);

        let p_end = tl.advance(ENTER_DURATION_SECS * 0.6);
        assert_eq!(p_end.phase, TimelinePhase::Open);
        assert!((p_end.morph_t - 1.0).abs() < 1e-4);
        assert!((p_end.strip_offset_y - 0.0).abs() < 1e-4);
        assert!((p_end.pill_alpha - 1.0).abs() < 1e-4);
        assert!(!tl.is_animating());
    }

    #[test]
    fn exit_timeline_reverses_and_preserves_focus_token() {
        let mut tl = MissionTimeline::new(112.0, false);
        for _ in 0..4 {
            tl.advance(0.08);
        }
        assert_eq!(tl.phase(), TimelinePhase::Open);

        tl.start_exit(Some(42));
        assert_eq!(tl.phase(), TimelinePhase::Exiting { focus_token: Some(42) });
        assert!(tl.is_animating());

        let mid = tl.advance(EXIT_DURATION_SECS * 0.5);
        assert!(mid.morph_t > 0.05 && mid.morph_t < 0.95);
        assert!(mid.strip_offset_y < -5.0);

        let done = tl.advance(0.10);
        assert_eq!(done.phase, TimelinePhase::Dismissed { focus_token: Some(42) });
        assert!(done.morph_t <= 1e-4);
        assert!(!tl.is_animating());
    }

    #[test]
    fn reduce_motion_snaps_immediately_for_enter_and_exit() {
        let mut tl = MissionTimeline::new(112.0, true);
        let open = tl.advance(0.0);
        assert_eq!(open.phase, TimelinePhase::Open);
        assert!((open.morph_t - 1.0).abs() < 1e-4);
        assert!(!tl.is_animating());

        tl.start_exit(Some(7));
        let done = tl.advance(0.0);
        assert_eq!(done.phase, TimelinePhase::Dismissed { focus_token: Some(7) });
        assert!(!tl.is_animating());
    }

    #[test]
    fn interpolate_rect_tweens_all_four_edges() {
        let a = Rect::new(100.0, 200.0, 800.0, 600.0);
        let b = Rect::new(400.0, 100.0, 400.0, 300.0);
        let mid = interpolate_rect(a, b, 0.5);
        assert!((mid.x - 250.0).abs() < 0.01);
        assert!((mid.y - 150.0).abs() < 0.01);
        assert!((mid.w - 600.0).abs() < 0.01);
        assert!((mid.h - 450.0).abs() < 0.01);
    }
}
