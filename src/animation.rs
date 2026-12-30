// Copyright 2026, RenkuOS Contributors.
// SPDX-License-Identifier: MIT

//! Keyframe-powered enter/exit morph, top-strip slide, and staggered card reveal
//! timelines for Mission Control using the `keyframe` Rust animation library,
//! paired with GPUI's native `SpringAnimation` for interactive hover/focus motion.

#![forbid(unsafe_code)]

use crate::expose_layout::Rect;
use keyframe::ease;
use keyframe::functions::{EaseInOutCubic, EaseInOutQuad, EaseOutCubic, EaseOutQuint, Linear};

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
/// enter/exit responsive (~240–450 ms) across 60 Hz, 30 Hz, and HiDPI Venus.
pub const MAX_FRAME_DT_SECS: f32 = 0.075;
/// Hold the initial enter pose only across GPUI's non-presented pre-draw layout
/// pass so the very first presented frame immediately starts gliding into Exposé
/// instead of freezing a static desktop screenshot before moving.
pub const INITIAL_WARMUP_FRAMES: u8 = 1;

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
        let dt = if dt_secs.is_finite() {
            dt_secs.clamp(0.0, MAX_FRAME_DT_SECS)
        } else {
            0.0
        };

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
                // EaseOutCubic(0.98) == 0.999992 (sub-pixel identical to 1.0), so
                // snap to Open instead of burning an extra duplicate GPU frame.
                if u >= 0.98 {
                    self.phase = TimelinePhase::Open;
                    self.last_morph_t = 1.0;
                    self.pose_for_progress(1.0)
                } else {
                    let morph_t = ease(EaseOutCubic, 0.0f32, 1.0f32, u);
                    let vignette_alpha = ease(EaseOutCubic, 0.0f32, MAX_VIGNETTE_ALPHA, u);
                    let strip_travel = self.strip_height * STRIP_TRAVEL_RATIO;
                    let strip_offset_y = ease(EaseOutCubic, -strip_travel, 0.0f32, u);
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

/// Opacity for the golden selection rectangle around the active window.
/// Hidden throughout Enter, Exit, Dismissed, and workspace slide transitions
/// so the rectangle only appears once Exposé settles (`Open`) and vanishes
/// immediately before Exposé-out begins.
pub fn selection_highlight_alpha(phase: TimelinePhase, is_sliding: bool) -> f32 {
    if phase == TimelinePhase::Open && !is_sliding {
        1.0
    } else {
        0.0
    }
}

/// Evaluates the staggered title pill curve with zero heap allocations:
/// held invisible while windows separate (`0.0..=0.38`), then eased in smoothly
/// (`0.38..=1.0`).
fn sample_staggered_pill_sequence(u: f32) -> (f32, f32) {
    const HOLD_END: f32 = 0.38;
    if !u.is_finite() || u <= HOLD_END {
        return (0.0, 8.0);
    }
    let t = ((u - HOLD_END) / (1.0 - HOLD_END)).clamp(0.0, 1.0);
    let alpha = ease(EaseOutCubic, 0.0f32, 1.0f32, t).clamp(0.0, 1.0);
    let rise = ease(EaseOutCubic, 8.0f32, 0.0f32, t);
    (alpha, rise)
}

/// Tweens between two `Rect` frames using `keyframe::ease(Linear, ...)` on top
/// of an already-eased morph factor `t`.
pub fn interpolate_rect(from: Rect, to: Rect, t: f32) -> Rect {
    let clamped = if t.is_finite() { t.clamp(0.0, 1.0) } else { 1.0 };
    ease(Linear, from, to, clamped)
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
        let u_clamped = if u.is_finite() { u.clamp(0.0, 1.0) } else { 1.0 };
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
        let dt = if dt_secs.is_finite() {
            dt_secs.clamp(0.0, MAX_FRAME_DT_SECS)
        } else {
            0.0
        };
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

/// Clipped destination rectangles covering 100% of the viewport for a single
/// workspace slide frame (outgoing slice, dark separator gutter, incoming slice).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SlideCompositeRects {
    pub outgoing_dst: Option<Rect>,
    pub gutter: Option<Rect>,
    pub incoming_dst: Option<Rect>,
}

fn clip_rect_to_screen(r: Rect, sw: f32, sh: f32) -> Option<Rect> {
    let x0 = r.x.max(0.0).min(sw);
    let y0 = r.y.max(0.0).min(sh);
    let x1 = r.right().max(0.0).min(sw);
    let y1 = r.bottom().max(0.0).min(sh);
    if x1 - x0 >= 0.5 && y1 - y0 >= 0.5 {
        Some(Rect::new(x0, y0, x1 - x0, y1 - y0))
    } else {
        None
    }
}

/// Computes non-overlapping, viewport-clipped destination rectangles for the
/// outgoing space, 28px separator gutter, and incoming space.
pub fn compute_slide_composite_rects(sw: f32, sh: f32, pose: SlidePose) -> SlideCompositeRects {
    let out_raw = Rect::new(pose.outgoing_dx, pose.outgoing_dy, sw, sh);
    let outgoing_dst = clip_rect_to_screen(out_raw, sw, sh);
    if pose.is_bouncing {
        let gutter = if pose.outgoing_dx > 0.5 {
            clip_rect_to_screen(Rect::new(0.0, 0.0, pose.outgoing_dx, sh), sw, sh)
        } else if pose.outgoing_dx < -0.5 {
            clip_rect_to_screen(
                Rect::new(sw + pose.outgoing_dx, 0.0, -pose.outgoing_dx, sh),
                sw,
                sh,
            )
        } else if pose.outgoing_dy > 0.5 {
            clip_rect_to_screen(Rect::new(0.0, 0.0, sw, pose.outgoing_dy), sw, sh)
        } else if pose.outgoing_dy < -0.5 {
            clip_rect_to_screen(
                Rect::new(0.0, sh + pose.outgoing_dy, sw, -pose.outgoing_dy),
                sw,
                sh,
            )
        } else {
            None
        };
        return SlideCompositeRects {
            outgoing_dst,
            gutter,
            incoming_dst: None,
        };
    }

    let in_raw = Rect::new(pose.incoming_dx, pose.incoming_dy, sw, sh);
    let incoming_dst = clip_rect_to_screen(in_raw, sw, sh);
    let gutter = if (pose.incoming_dx - pose.outgoing_dx).abs() >= 1.0 {
        let (gx, gw) = if pose.incoming_dx >= pose.outgoing_dx {
            let x0 = out_raw.right();
            (x0, (in_raw.x - x0).max(0.0))
        } else {
            let x0 = in_raw.right();
            (x0, (out_raw.x - x0).max(0.0))
        };
        clip_rect_to_screen(Rect::new(gx, 0.0, gw, sh), sw, sh)
    } else if (pose.incoming_dy - pose.outgoing_dy).abs() >= 1.0 {
        let (gy, gh) = if pose.incoming_dy >= pose.outgoing_dy {
            let y0 = out_raw.bottom();
            (y0, (in_raw.y - y0).max(0.0))
        } else {
            let y0 = in_raw.bottom();
            (y0, (out_raw.y - y0).max(0.0))
        };
        clip_rect_to_screen(Rect::new(0.0, gy, sw, gh), sw, sh)
    } else {
        None
    };

    SlideCompositeRects {
        outgoing_dst,
        gutter,
        incoming_dst,
    }
}

/// Returns `true` when the target workspace's saved display mode differs from
/// the active workspace and must be synced before activation to prevent a
/// hardware display modeset flash.
pub fn needs_workspace_mode_sync(
    from_w: u16,
    from_h: u16,
    from_space: u32,
    to_w: u16,
    to_h: u16,
    to_space: u32,
) -> bool {
    if from_w == 0 || from_h == 0 {
        return false;
    }
    from_w != to_w || from_h != to_h || from_space != to_space
}

/// Computes the target `(width, height)` for the dragged window preview ghost,
/// shrinking smoothly from `210 px` to `136 px` when hovering the workspace strip.
pub fn drag_ghost_target_size(preview_w: f32, preview_h: f32, over_strip: bool) -> (f32, f32) {
    let safe_w = if preview_w.is_finite() {
        preview_w.max(1.0)
    } else {
        210.0
    };
    let safe_h = if preview_h.is_finite() {
        preview_h.max(1.0)
    } else {
        130.0
    };
    let aspect = (safe_w / safe_h).clamp(0.5, 2.5);
    let ghost_w = if over_strip { 136.0 } else { 210.0 };
    let ghost_h = (ghost_w / aspect).clamp(76.0, 150.0);
    (ghost_w, ghost_h)
}

/// Computes a card's centered scaled bounding rectangle for unified spring
/// reflow + hover/focus lift when Mission Control is in `TimelinePhase::Open`.
pub fn scaled_card_rect(base: Rect, scale: f32) -> Rect {
    let bx = if base.x.is_finite() { base.x } else { 0.0 };
    let by = if base.y.is_finite() { base.y } else { 0.0 };
    let bw = if base.w.is_finite() { base.w.max(1.0) } else { 1.0 };
    let bh = if base.h.is_finite() { base.h.max(1.0) } else { 1.0 };
    let s = if scale.is_finite() {
        scale.clamp(0.5, 1.5)
    } else {
        1.0
    };
    let w = (bw * s).max(1.0);
    let h = (bh * s).max(1.0);
    let x = bx - (w - bw) * 0.5;
    let y = by - (h - bh) * 0.5;
    Rect::new(x, y, w, h)
}

/// Tracks newly added workspace indices so only freshly created tiles play an
/// appear glide while grid shrinks, workspace removals, slides, and exits
/// cleanly clear the range and never replay stale transitions.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct AddedWorkspaceTracker {
    range: Option<(usize, usize, u64)>,
    generation: u64,
}

impl AddedWorkspaceTracker {
    pub const fn new() -> Self {
        Self {
            range: None,
            generation: 0,
        }
    }

    pub fn record_resize(&mut self, old_total: usize, new_total: usize) {
        if new_total > old_total {
            let next = self.generation.wrapping_add(1);
            self.generation = if next == 0 { 1 } else { next };
            self.range = Some((old_total, new_total, self.generation));
        } else {
            self.range = None;
        }
    }

    pub fn clear(&mut self) {
        self.range = None;
    }

    pub fn appear_id_for(&self, ws_idx: usize) -> Option<u64> {
        let (from, to, add_gen) = self.range?;
        if ws_idx >= from && ws_idx < to {
            Some((add_gen << 8) | (ws_idx as u64 & 0xFF))
        } else {
            None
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

        // Advance partway via realistic 16ms frames (EaseOutCubic -> crisp immediate glide)
        let mut p_mid = p0;
        for _ in 0..4 {
            p_mid = tl.advance(0.016);
        }
        assert_eq!(p_mid.phase, TimelinePhase::Entering);
        assert!(p_mid.morph_t > 0.35 && p_mid.morph_t < 0.85, "mid={}", p_mid.morph_t);
        assert!(p_mid.vignette_alpha > 0.15);

        let mut p_end = p_mid;
        for _ in 0..14 {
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
    fn warmup_holds_predraw_at_zero_and_dt_clamp_prevents_stall_teleport() {
        let mut tl = MissionTimeline::new(112.0, false);
        // Pre-draw layout pass (even if preceded by a stall) holds at 0.0
        let f1 = tl.advance(0.22);
        assert_eq!(f1.phase, TimelinePhase::Entering);
        assert!(f1.morph_t <= 1e-4, "warmup f1 should hold at 0, got {}", f1.morph_t);

        // Even a huge 200ms hiccup on the next frame is clamped to MAX_FRAME_DT_SECS
        // so it never teleports straight to Open in a single frame.
        let f2 = tl.advance(0.20);
        assert_eq!(f2.phase, TimelinePhase::Entering);
        assert!(
            f2.morph_t > 0.30 && f2.morph_t < 0.85,
            "clamped single step with EaseOutCubic should depart crisply without teleporting, got {}",
            f2.morph_t
        );

        // Subsequent normal 16ms frames smoothly reach Open
        let mut frames = 0;
        while tl.is_animating() && frames < 40 {
            tl.advance(0.016);
            frames += 1;
        }
        assert_eq!(tl.phase(), TimelinePhase::Open);
        assert!((8..=20).contains(&frames), "expected smooth multi-frame glide, got {frames}");
    }

    #[test]
    fn immediate_timeline_begins_moving_on_first_frame() {
        let mut tl = MissionTimeline::new_immediate(112.0, false);
        let p = tl.advance(0.025);
        assert_eq!(p.phase, TimelinePhase::Entering);
        assert!(p.morph_t > 0.15 && p.morph_t < 0.45, "got {}", p.morph_t);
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

    #[test]
    fn nan_and_infinite_dt_never_poison_mission_or_slide_timelines() {
        let mut tl = MissionTimeline::new_immediate(112.0, false);
        let p_nan = tl.advance(f32::NAN);
        assert!(p_nan.morph_t.is_finite());
        let p_inf = tl.advance(f32::INFINITY);
        assert!(p_inf.morph_t.is_finite());
        for _ in 0..30 {
            tl.advance(0.016);
        }
        assert_eq!(tl.phase(), TimelinePhase::Open);

        let mut slide = WorkspaceSlideTimeline::new_slide(1.0, 0.0, 1920.0, 1080.0, false, 0);
        let s_nan = slide.advance(f32::NAN);
        assert!(s_nan.outgoing_dx.is_finite() && s_nan.incoming_dx.is_finite());
        let s_sample = slide.sample_at(f32::NAN);
        assert!(s_sample.outgoing_dx.is_finite() && s_sample.incoming_dx.is_finite());
        for _ in 0..30 {
            slide.advance(0.016);
        }
        assert!(slide.current_pose().finished);
    }

    #[test]
    fn slide_pane_slices_tile_full_screen_without_gaps_or_overlap() {
        let slide = WorkspaceSlideTimeline::new_slide(1.0, 0.0, 2048.0, 1280.0, false, 0);
        for step in 0..=10 {
            let u = step as f32 / 10.0;
            let pose = slide.sample_at(u);
            let layout = compute_slide_composite_rects(2048.0, 1280.0, pose);
            let mut covered_w = 0.0f32;
            if let Some(out) = layout.outgoing_dst {
                assert!(out.x >= 0.0 && out.right() <= 2048.5);
                covered_w += out.w;
            }
            if let Some(g) = layout.gutter {
                assert!(g.x >= 0.0 && g.right() <= 2048.5);
                covered_w += g.w;
            }
            if let Some(inc) = layout.incoming_dst {
                assert!(inc.x >= 0.0 && inc.right() <= 2048.5);
                covered_w += inc.w;
            }
            assert!(
                (covered_w - 2048.0).abs() <= 1.5,
                "u={u}: covered_w={covered_w} layout={layout:?}"
            );
        }
    }

    #[test]
    fn workspace_mode_sync_detects_mismatched_resolution_or_colorspace() {
        assert!(needs_workspace_mode_sync(2048, 1280, 0x0008, 2880, 1800, 0x0008));
        assert!(needs_workspace_mode_sync(2048, 1280, 0x0008, 2048, 1280, 0x0005));
        assert!(!needs_workspace_mode_sync(2048, 1280, 0x0008, 2048, 1280, 0x0008));
        assert!(!needs_workspace_mode_sync(0, 0, 0, 2880, 1800, 0x0008));
    }

    #[test]
    fn drag_ghost_target_size_shrinks_over_strip_and_guards_non_finite() {
        let (w_out, h_out) = drag_ghost_target_size(640.0, 400.0, false);
        let (w_in, h_in) = drag_ghost_target_size(640.0, 400.0, true);
        assert_eq!(w_out, 210.0);
        assert_eq!(w_in, 136.0);
        assert!(h_in < h_out);
        assert!((76.0..=150.0).contains(&h_out));
        assert!((76.0..=150.0).contains(&h_in));

        let (wn, hn) = drag_ghost_target_size(f32::NAN, f32::INFINITY, true);
        assert!(wn.is_finite() && hn.is_finite() && wn > 0.0 && hn > 0.0);
    }

    #[test]
    fn scaled_card_rect_expands_symmetrically_around_center() {
        let base = Rect::new(100.0, 200.0, 400.0, 300.0);
        let lifted = scaled_card_rect(base, 1.05);
        assert!((lifted.w - 420.0).abs() < 0.01);
        assert!((lifted.h - 315.0).abs() < 0.01);
        assert!((lifted.x - 90.0).abs() < 0.01);
        assert!((lifted.y - 192.5).abs() < 0.01);

        let nan_safe = scaled_card_rect(base, f32::NAN);
        assert_eq!(nan_safe, base);

        let bad_base = scaled_card_rect(Rect::new(f32::NAN, f32::INFINITY, f32::NAN, -5.0), 1.2);
        assert!(bad_base.x.is_finite() && bad_base.y.is_finite());
        assert!(bad_base.w >= 1.0 && bad_base.h >= 1.0);
    }

    #[test]
    fn enter_timeline_starts_moving_without_frozen_screenshot_hold_and_completes_promptly_on_slow_frames() {
        let mut tl = MissionTimeline::new(112.0, false);

        // f1: pre-draw layout pass consumes the single warmup hold cleanly
        let f1 = tl.advance(0.001);
        assert_eq!(f1.phase, TimelinePhase::Entering);
        assert!(f1.morph_t <= 1e-4, "pre-draw f1 should stay at 0, got {}", f1.morph_t);

        // f2: first presented frame must already begin gliding (no frozen screenshot hold!)
        let f2 = tl.advance(0.012);
        assert_eq!(f2.phase, TimelinePhase::Entering);
        assert!(
            f2.morph_t > 0.05 && f2.morph_t < 0.45,
            "first presented frame must visibly begin moving, got {}",
            f2.morph_t
        );
        assert!(f2.strip_alpha > 0.05, "strip must start fading in on f2, got {}", f2.strip_alpha);

        // Slow 2880x1800 Retina Venus frames (115 ms each) must NOT crawl in 3.6x slow-motion
        let f3 = tl.advance(0.115);
        assert!(
            f3.morph_t > 0.45,
            "second presented frame at 115ms must make strong visible progress, got {}",
            f3.morph_t
        );

        let mut slow_frames = 2usize; // f2, f3
        while tl.is_animating() && slow_frames < 20 {
            tl.advance(0.115);
            slow_frames += 1;
        }
        assert_eq!(tl.phase(), TimelinePhase::Open);
        assert!(
            slow_frames <= 5,
            "slow 115ms frames must finish enter within <= 5 presented frames, took {slow_frames}"
        );

        // At 60 Hz (16 ms/frame), enter animation still glides smoothly across ~15 frames (~240ms)
        let mut tl60 = MissionTimeline::new(112.0, false);
        tl60.advance(0.001); // pre-draw
        let mut frames60 = 0usize;
        while tl60.is_animating() && frames60 < 40 {
            tl60.advance(0.016);
            frames60 += 1;
        }
        assert_eq!(tl60.phase(), TimelinePhase::Open);
        assert!(
            (13..=17).contains(&frames60),
            "60Hz enter should take ~15 frames (240ms), got {frames60}"
        );
    }

    #[test]
    fn added_workspace_tracker_clears_on_shrink_and_explicit_clear() {
        let mut tracker = AddedWorkspaceTracker::new();
        assert_eq!(tracker.appear_id_for(0), None);

        tracker.record_resize(2, 3);
        assert_eq!(tracker.appear_id_for(1), None);
        let id1 = tracker.appear_id_for(2).expect("newly added ws 2");
        assert_eq!(tracker.appear_id_for(3), None);

        // Shrinking the grid clears stale added-workspace state immediately.
        tracker.record_resize(3, 2);
        assert_eq!(tracker.appear_id_for(2), None);

        // Re-growing yields a fresh distinct generation ID.
        tracker.record_resize(2, 4);
        let id2 = tracker.appear_id_for(2).expect("ws 2 fresh gen");
        let id3 = tracker.appear_id_for(3).expect("ws 3 fresh gen");
        assert_ne!(id1, id2);
        assert_ne!(id2, id3);

        // Explicit clear (slide / remove / exit) suppresses all appear IDs.
        tracker.clear();
        assert_eq!(tracker.appear_id_for(2), None);
        assert_eq!(tracker.appear_id_for(3), None);
    }

    #[test]
    fn selection_highlight_only_appears_when_open_and_disappears_on_exit() {
        assert_eq!(selection_highlight_alpha(TimelinePhase::Entering, false), 0.0);
        assert_eq!(selection_highlight_alpha(TimelinePhase::Open, false), 1.0);
        assert_eq!(selection_highlight_alpha(TimelinePhase::Open, true), 0.0);
        assert_eq!(
            selection_highlight_alpha(TimelinePhase::Exiting { focus_token: None }, false),
            0.0
        );
        assert_eq!(
            selection_highlight_alpha(TimelinePhase::Exiting { focus_token: Some(7) }, false),
            0.0
        );
        assert_eq!(
            selection_highlight_alpha(TimelinePhase::Dismissed { focus_token: None }, false),
            0.0
        );
    }
}
