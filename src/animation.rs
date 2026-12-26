// Copyright 2026, RenkuOS Contributors.
// SPDX-License-Identifier: MIT

//! Keyframe-powered enter/exit morph, top-strip slide, and staggered card reveal
//! timelines for Mission Control using the `keyframe` Rust animation library,
//! paired with GPUI's native `SpringAnimation` for interactive hover/focus motion.

#![forbid(unsafe_code)]

use crate::expose_layout::Rect;
use keyframe::functions::{EaseInOutCubic, EaseInOutQuad, EaseOutCubic, EaseOutQuint, Hold, Linear};
use keyframe::{AnimationSequence, ease, keyframes};

pub const ENTER_DURATION_SECS: f32 = 0.24;
pub const EXIT_DURATION_SECS: f32 = 0.17;
/// macOS-style fluid workspace slide duration (280 ms with EaseOutQuint deceleration).
pub const WORKSPACE_SLIDE_DURATION_SECS: f32 = 0.28;
/// Elastic rubber-band edge bounce duration when swiping past Space 1 or last Space.
pub const WORKSPACE_BOUNCE_DURATION_SECS: f32 = 0.20;
/// Dark macOS Space separator gutter between outgoing and incoming workspaces.
pub const SPACE_GUTTER_PX: f32 = 28.0;
/// Peak pixel displacement during elastic boundary rubber-band bounce.
pub const SPACE_BOUNCE_PEAK_PX: f32 = 54.0;
pub const MAX_VIGNETTE_ALPHA: f32 = 0.42;
/// Cap per-frame delta so a single GPU upload or compositor hiccup never
/// teleports the enter/exit morph across the screen in one jump, while keeping
/// enter duration snappy (~240–320 ms) across both 60 Hz local and 30 Hz remote.
pub const MAX_FRAME_DT_SECS: f32 = 0.032;
/// Hold the initial enter pose across GPUI's pre-draw layout render, Frame 1
/// (atlas upload + deferred atomic window show), and Frame 2 (3D underlay
/// promotion) so the enter glide begins smoothly at full zero-copy frame rate.
pub const INITIAL_WARMUP_FRAMES: u8 = 3;

/// Fraction of strip height used for the slide-in travel distance so every
/// strip control stays inside the viewport on Frame 1 (uploading all strip
/// icons/glyphs upfront with zero mid-animation stalls) while gliding in.
const STRIP_TRAVEL_RATIO: f32 = 0.20;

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
    /// Top workspace strip Y translation (`-strip_height * STRIP_TRAVEL_RATIO ..= 0.0`).
    pub strip_offset_y: f32,
    /// Top workspace strip opacity (`0.0 ..= 1.0`).
    pub strip_alpha: f32,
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
    warmup_frames: u8,
    exit_start_progress: f32,
    last_morph_t: f32,
}

impl MissionTimeline {
    /// Creates an enter timeline for initial Mission Control launch, holding
    /// at the desktop rest pose during initial GPU/underlay warmup frames so
    /// the enter morph never skips across a Frame-1 upload stall.
    pub fn new(strip_height: f32, reduce_motion: bool) -> Self {
        Self::with_warmup(
            strip_height,
            reduce_motion,
            if reduce_motion { 0 } else { INITIAL_WARMUP_FRAMES },
        )
    }

    /// Creates an enter timeline with zero warmup hold (used when switching
    /// workspaces while Mission Control and its 3D underlay are already live).
    pub fn new_immediate(strip_height: f32, reduce_motion: bool) -> Self {
        Self::with_warmup(strip_height, reduce_motion, 0)
    }

    fn with_warmup(strip_height: f32, reduce_motion: bool, warmup_frames: u8) -> Self {
        Self {
            phase: if reduce_motion {
                TimelinePhase::Open
            } else {
                TimelinePhase::Entering
            },
            elapsed_secs: 0.0,
            strip_height: strip_height.max(1.0),
            reduce_motion,
            warmup_frames,
            exit_start_progress: 1.0,
            last_morph_t: if reduce_motion { 1.0 } else { 0.0 },
        }
    }

    /// Returns the pose at the current progress without advancing the clock or
    /// consuming warmup frames.
    pub fn current_pose(&self) -> TimelinePose {
        self.pose_for_progress(self.last_morph_t)
    }

    pub fn advance(&mut self, dt_secs: f32) -> TimelinePose {
        let dt = dt_secs.clamp(0.0, MAX_FRAME_DT_SECS);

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
                if self.warmup_frames > 0 {
                    self.warmup_frames -= 1;
                    self.last_morph_t = 0.0;
                    return self.pose_for_progress(0.0);
                }
                self.elapsed_secs += dt;
                let u = (self.elapsed_secs / ENTER_DURATION_SECS).clamp(0.0, 1.0);
                if u >= 1.0 {
                    self.phase = TimelinePhase::Open;
                    self.last_morph_t = 1.0;
                    self.pose_for_progress(1.0)
                } else {
                    let morph_t = ease(EaseInOutQuad, 0.0f32, 1.0f32, u);
                    let vignette_alpha = ease(EaseInOutQuad, 0.0f32, MAX_VIGNETTE_ALPHA, u);
                    let strip_travel = self.strip_height * STRIP_TRAVEL_RATIO;
                    let strip_offset_y = ease(EaseInOutQuad, -strip_travel, 0.0f32, u);
                    let strip_alpha = ease(EaseOutCubic, 0.0f32, 1.0f32, u);
                    let (pill_alpha, pill_offset_y) = sample_staggered_pill_sequence(u);
                    self.last_morph_t = morph_t;
                    TimelinePose {
                        morph_t,
                        vignette_alpha,
                        strip_offset_y,
                        strip_alpha,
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
                    let morph_t = ease(EaseInOutQuad, start, 0.0f32, u);
                    let vignette_alpha =
                        ease(EaseOutCubic, MAX_VIGNETTE_ALPHA * start, 0.0f32, u);
                    let strip_travel = self.strip_height * STRIP_TRAVEL_RATIO;
                    let strip_offset_y =
                        ease(EaseInOutCubic, -strip_travel * (1.0 - start), -strip_travel, u);
                    let strip_alpha = ease(EaseOutCubic, start, 0.0f32, u);
                    // Fade title pills out cleanly during the first 45% of exit
                    let pill_u = (u / 0.45).clamp(0.0, 1.0);
                    let pill_alpha = ease(EaseOutCubic, start, 0.0f32, pill_u);
                    let pill_offset_y = ease(EaseOutCubic, 0.0f32, 6.0f32, pill_u);
                    self.last_morph_t = morph_t;
                    TimelinePose {
                        morph_t,
                        vignette_alpha,
                        strip_offset_y,
                        strip_alpha,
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
        self.warmup_frames = 0;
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
        let strip_travel = self.strip_height * STRIP_TRAVEL_RATIO;
        TimelinePose {
            morph_t: p,
            vignette_alpha: MAX_VIGNETTE_ALPHA * p,
            strip_offset_y: -strip_travel * (1.0 - p),
            strip_alpha: p,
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

/// Linearly blends two packed `0xRRGGBB` colors by `t` in `0.0..=1.0`.
/// Used to fold the animated vignette darkening directly into the opaque
/// fullscreen root backdrop, avoiding a second fullscreen alpha-blended quad.
pub fn lerp_rgb(from: u32, to: u32, t: f32) -> u32 {
    let f = t.clamp(0.0, 1.0);
    let mix_ch = |shift: u32| -> u32 {
        let a = ((from >> shift) & 0xFF) as f32;
        let b = ((to >> shift) & 0xFF) as f32;
        (a + (b - a) * f).round().clamp(0.0, 255.0) as u32
    };
    (mix_ch(16) << 16) | (mix_ch(8) << 8) | mix_ch(0)
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SlidePose {
    /// Normalized eased progress in `0.0..=1.0`.
    pub progress: f32,
    /// Outgoing workspace X/Y translation in logical pixels.
    pub outgoing_dx: f32,
    pub outgoing_dy: f32,
    /// Subtle Exposé parallax scale (`1.0 -> 0.94`) and opacity (`1.0 -> 0.25`) for outgoing cards.
    pub outgoing_scale: f32,
    pub outgoing_alpha: f32,
    /// Incoming workspace X/Y translation in logical pixels (`0.0` when settled).
    pub incoming_dx: f32,
    pub incoming_dy: f32,
    /// Subtle Exposé parallax scale (`0.94 -> 1.0`) and opacity (`0.25 -> 1.0`) for incoming cards.
    pub incoming_scale: f32,
    pub incoming_alpha: f32,
    /// Smooth interpolation factor for the `#FFCB00` active workspace ring (`0.0..=1.0`).
    pub ring_t: f32,
    pub is_bouncing: bool,
    pub finished: bool,
}

/// Keyframe-powered macOS-style horizontal/vertical workspace slide & elastic
/// boundary rubber-band bounce timeline.
#[derive(Debug, Clone)]
pub struct WorkspaceSlideTimeline {
    dir_x: f32,
    dir_y: f32,
    screen_w: f32,
    screen_h: f32,
    elapsed_secs: f32,
    reduce_motion: bool,
    warmup_frames: u8,
    bouncing: bool,
    finished: bool,
    last_pose: SlidePose,
}

impl WorkspaceSlideTimeline {
    pub fn new_slide(
        dir_x: f32,
        dir_y: f32,
        screen_w: f32,
        screen_h: f32,
        reduce_motion: bool,
        warmup_frames: u8,
    ) -> Self {
        let mut tl = Self {
            dir_x,
            dir_y,
            screen_w: screen_w.max(1.0),
            screen_h: screen_h.max(1.0),
            elapsed_secs: 0.0,
            reduce_motion,
            warmup_frames: if reduce_motion { 0 } else { warmup_frames },
            bouncing: false,
            finished: reduce_motion,
            last_pose: SlidePose {
                progress: 0.0,
                outgoing_dx: 0.0,
                outgoing_dy: 0.0,
                outgoing_scale: 1.0,
                outgoing_alpha: 1.0,
                incoming_dx: 0.0,
                incoming_dy: 0.0,
                incoming_scale: 1.0,
                incoming_alpha: 1.0,
                ring_t: 0.0,
                is_bouncing: false,
                finished: reduce_motion,
            },
        };
        tl.last_pose = tl.eval_slide(if reduce_motion { 1.0 } else { 0.0 });
        tl
    }

    pub fn new_bounce(dir_x: f32, dir_y: f32, reduce_motion: bool, warmup_frames: u8) -> Self {
        let mut tl = Self {
            dir_x,
            dir_y,
            screen_w: 1.0,
            screen_h: 1.0,
            elapsed_secs: 0.0,
            reduce_motion,
            warmup_frames: if reduce_motion { 0 } else { warmup_frames },
            bouncing: true,
            finished: reduce_motion,
            last_pose: SlidePose {
                progress: 0.0,
                outgoing_dx: 0.0,
                outgoing_dy: 0.0,
                outgoing_scale: 1.0,
                outgoing_alpha: 1.0,
                incoming_dx: 0.0,
                incoming_dy: 0.0,
                incoming_scale: 1.0,
                incoming_alpha: 1.0,
                ring_t: 1.0,
                is_bouncing: true,
                finished: reduce_motion,
            },
        };
        tl.last_pose = tl.eval_bounce(if reduce_motion { 1.0 } else { 0.0 });
        tl
    }

    pub fn current_pose(&self) -> SlidePose {
        self.last_pose
    }

    pub fn is_animating(&self) -> bool {
        !self.finished && !self.reduce_motion
    }

    pub fn is_bouncing(&self) -> bool {
        self.bouncing
    }

    /// Evaluates a deterministic normalized pose at `u` in `0.0..=1.0` (used by
    /// visual audit preview hooks).
    pub fn sample_at(&self, u: f32) -> SlidePose {
        let u_clamped = u.clamp(0.0, 1.0);
        if self.bouncing {
            self.eval_bounce(u_clamped)
        } else {
            self.eval_slide(u_clamped)
        }
    }

    pub fn advance(&mut self, dt_secs: f32) -> SlidePose {
        if self.finished || self.reduce_motion {
            self.finished = true;
            self.last_pose = if self.bouncing {
                self.eval_bounce(1.0)
            } else {
                self.eval_slide(1.0)
            };
            return self.last_pose;
        }
        if self.warmup_frames > 0 {
            self.warmup_frames -= 1;
            self.last_pose = if self.bouncing {
                self.eval_bounce(0.0)
            } else {
                self.eval_slide(0.0)
            };
            return self.last_pose;
        }
        let dt = dt_secs.clamp(0.0, MAX_FRAME_DT_SECS);
        self.elapsed_secs += dt;
        let duration = if self.bouncing {
            WORKSPACE_BOUNCE_DURATION_SECS
        } else {
            WORKSPACE_SLIDE_DURATION_SECS
        };
        let u = (self.elapsed_secs / duration).clamp(0.0, 1.0);
        if u >= 1.0 {
            self.finished = true;
        }
        self.last_pose = if self.bouncing {
            self.eval_bounce(u)
        } else {
            self.eval_slide(u)
        };
        self.last_pose
    }

    fn eval_slide(&self, u: f32) -> SlidePose {
        let finished = self.finished || u >= 1.0;
        let eased = if finished {
            1.0
        } else {
            ease(EaseOutQuint, 0.0f32, 1.0f32, u)
        };
        let span_x = self.screen_w + SPACE_GUTTER_PX;
        let span_y = self.screen_h + SPACE_GUTTER_PX;
        let outgoing_dx = -self.dir_x * span_x * eased;
        let outgoing_dy = -self.dir_y * span_y * eased;
        let incoming_dx = self.dir_x * span_x * (1.0 - eased);
        let incoming_dy = self.dir_y * span_y * (1.0 - eased);
        SlidePose {
            progress: eased,
            outgoing_dx,
            outgoing_dy,
            outgoing_scale: 1.0 - 0.06 * eased,
            outgoing_alpha: 1.0 - 0.75 * eased,
            incoming_dx,
            incoming_dy,
            incoming_scale: 0.94 + 0.06 * eased,
            incoming_alpha: 0.25 + 0.75 * eased,
            ring_t: eased,
            is_bouncing: false,
            finished,
        }
    }

    fn eval_bounce(&self, u: f32) -> SlidePose {
        let finished = self.finished || u >= 1.0;
        let wave = if finished || u <= 0.0 {
            0.0
        } else {
            (std::f32::consts::PI * u).sin() * (1.0 - 0.35 * u) * SPACE_BOUNCE_PEAK_PX
        };
        let dx = -self.dir_x * wave;
        let dy = -self.dir_y * wave;
        SlidePose {
            progress: u,
            outgoing_dx: dx,
            outgoing_dy: dy,
            outgoing_scale: 1.0,
            outgoing_alpha: 1.0,
            incoming_dx: dx,
            incoming_dy: dy,
            incoming_scale: 1.0,
            incoming_alpha: 1.0,
            ring_t: 1.0,
            is_bouncing: true,
            finished,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enter_timeline_animates_smoothly_from_zero_to_open() {
        let mut tl = MissionTimeline::new_immediate(112.0, false);
        assert!(tl.is_animating());

        let p0 = tl.advance(0.0);
        assert_eq!(p0.phase, TimelinePhase::Entering);
        assert!(p0.morph_t < 0.01);
        assert!(p0.strip_offset_y <= -20.0);
        assert!(p0.strip_alpha < 0.05);
        assert!(p0.pill_alpha < 0.05);

        // Advance halfway via realistic 16ms frames (EaseInOutQuad -> ~0.50 at 128ms/240ms)
        let mut p_mid = p0;
        for _ in 0..8 {
            p_mid = tl.advance(0.016);
        }
        assert_eq!(p_mid.phase, TimelinePhase::Entering);
        assert!(p_mid.morph_t > 0.35 && p_mid.morph_t < 0.75, "mid={}", p_mid.morph_t);
        assert!(p_mid.vignette_alpha > 0.15);

        let mut p_end = p_mid;
        for _ in 0..10 {
            p_end = tl.advance(0.016);
        }
        assert_eq!(p_end.phase, TimelinePhase::Open);
        assert!((p_end.morph_t - 1.0).abs() < 1e-4);
        assert!((p_end.strip_offset_y - 0.0).abs() < 1e-4);
        assert!((p_end.pill_alpha - 1.0).abs() < 1e-4);
        assert!(!tl.is_animating());
    }

    #[test]
    fn exit_timeline_reverses_and_preserves_focus_token() {
        let mut tl = MissionTimeline::new_immediate(112.0, false);
        for _ in 0..20 {
            tl.advance(0.016);
        }
        assert_eq!(tl.phase(), TimelinePhase::Open);

        tl.start_exit(Some(42));
        assert_eq!(tl.phase(), TimelinePhase::Exiting { focus_token: Some(42) });
        assert!(tl.is_animating());

        let mut mid = tl.current_pose();
        for _ in 0..6 {
            mid = tl.advance(0.016);
        }
        assert!(mid.morph_t > 0.05 && mid.morph_t < 0.95, "mid={}", mid.morph_t);
        assert!(mid.strip_offset_y < -5.0);

        let mut done = mid;
        for _ in 0..10 {
            done = tl.advance(0.016);
        }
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

    #[test]
    fn warmup_holds_at_zero_and_dt_clamp_prevents_stall_teleport() {
        let mut tl = MissionTimeline::new(112.0, false);
        // Frame 1 GPU upload stall (220ms) must NOT teleport enter animation!
        let f1 = tl.advance(0.22);
        assert_eq!(f1.phase, TimelinePhase::Entering);
        assert!(f1.morph_t <= 1e-4, "warmup f1 should hold at 0, got {}", f1.morph_t);
        let f2 = tl.advance(0.08);
        assert_eq!(f2.phase, TimelinePhase::Entering);
        assert!(f2.morph_t <= 1e-4, "warmup f2 should hold at 0, got {}", f2.morph_t);
        let f3_w = tl.advance(0.08);
        assert_eq!(f3_w.phase, TimelinePhase::Entering);
        assert!(f3_w.morph_t <= 1e-4, "warmup f3 should hold at 0, got {}", f3_w.morph_t);

        // Even a subsequent 200ms hiccup is clamped to MAX_FRAME_DT_SECS
        let f4 = tl.advance(0.20);
        assert_eq!(f4.phase, TimelinePhase::Entering);
        assert!(
            f4.morph_t > 0.005 && f4.morph_t < 0.15,
            "clamped single step with EaseInOutQuad should lift off smoothly, got {}",
            f4.morph_t
        );

        // Subsequent normal 16ms frames smoothly reach Open
        let mut frames = 0;
        while tl.is_animating() && frames < 40 {
            tl.advance(0.016);
            frames += 1;
        }
        assert_eq!(tl.phase(), TimelinePhase::Open);
        assert!((10..=24).contains(&frames), "expected smooth multi-frame glide, got {frames}");
    }

    #[test]
    fn immediate_timeline_begins_moving_on_first_frame() {
        let mut tl = MissionTimeline::new_immediate(112.0, false);
        let p = tl.advance(0.025);
        assert_eq!(p.phase, TimelinePhase::Entering);
        assert!(p.morph_t > 0.005 && p.morph_t < 0.15, "got {}", p.morph_t);
    }

    #[test]
    fn lerp_rgb_blends_channels_linearly_and_clamps() {
        assert_eq!(lerp_rgb(0x336698, 0x000000, 0.0), 0x336698);
        assert_eq!(lerp_rgb(0x336698, 0x000000, 1.0), 0x000000);
        assert_eq!(lerp_rgb(0x804020, 0x000000, 0.5), 0x402010);
        assert_eq!(lerp_rgb(0x336698, 0x000000, -0.5), 0x336698);
        assert_eq!(lerp_rgb(0x336698, 0x000000, 2.0), 0x000000);
    }

    #[test]
    fn workspace_slide_timeline_glides_smoothly_with_gutter_and_bounces_at_edges() {
        // Slide right (+1, 0) on 2048x1280 screen
        let mut slide = WorkspaceSlideTimeline::new_slide(1.0, 0.0, 2048.0, 1280.0, false, 0);
        let start = slide.current_pose();
        assert!(!start.finished);
        assert!((start.outgoing_dx - 0.0).abs() < 0.01);
        assert!(start.incoming_dx > 2048.0, "incoming starts off right edge + gutter");

        let mut mid = start;
        for _ in 0..6 {
            mid = slide.advance(0.016);
        }
        assert!(!mid.finished);
        assert!(mid.outgoing_dx < -400.0 && mid.outgoing_dx > -2048.0);
        assert!(mid.incoming_dx > 0.0 && mid.incoming_dx < 1800.0);
        // Constant gutter spacing between outgoing right edge and incoming left edge
        let gap = mid.incoming_dx - (mid.outgoing_dx + 2048.0);
        assert!((gap - SPACE_GUTTER_PX).abs() < 0.5, "gutter={gap}");

        let mut end = mid;
        for _ in 0..30 {
            end = slide.advance(0.016);
        }
        assert!(end.finished);
        assert!((end.incoming_dx - 0.0).abs() < 0.01);
        assert!((end.ring_t - 1.0).abs() < 0.01);

        // Elastic boundary rubber-band bounce at left edge (-1, 0)
        let mut bounce = WorkspaceSlideTimeline::new_bounce(-1.0, 0.0, false, 0);
        let b_mid = bounce.advance(0.08);
        assert!(b_mid.is_bouncing);
        assert!(b_mid.outgoing_dx > 10.0, "bouncing left edge shifts content right, got {}", b_mid.outgoing_dx);
        let mut b_end = b_mid;
        for _ in 0..20 {
            b_end = bounce.advance(0.016);
        }
        assert!(b_end.finished);
        assert!(b_end.outgoing_dx.abs() < 0.01);

        // Reduce motion snaps immediately
        let mut rm = WorkspaceSlideTimeline::new_slide(1.0, 0.0, 2048.0, 1280.0, true, 0);
        assert!(rm.advance(0.0).finished);
    }
}
