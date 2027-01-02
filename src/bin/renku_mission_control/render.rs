// Copyright 2026, RenkuOS Contributors.
// SPDX-License-Identifier: MIT

//! GPUI rendering methods for `MissionControlView` (top workspace strip, grid
//! controls, live Exposé cards, sliding transitions, and drag ghost).

use crate::types::{
    DragState, HAIKU_GOLD_HEX, Palette, SPACE_BACKDROP_HEX, WorkspaceSlideState, rgb_alpha,
};
use crate::view::MissionControlView;
use gpui::prelude::FluentBuilder;
use gpui::{
    AnimationExt, AnyView, App, AppContext, Context, ImageSource, InteractiveElement, IntoElement,
    MouseButton, MouseDownEvent, ParentElement, Render, RenderImage, SharedString, SpringAnimation,
    SpringConfig, StatefulInteractiveElement, Styled, Window, div, img, px, rgb, rgba,
};
use renku_kit::animation::{
    AnimColor, AnimRect, Animated, Edge, Motion, RenkuAnimateExt, Transition, ms,
};
use renku_mission_control::animation::{
    TimelinePhase, drag_ghost_target_size, interpolate_rect, scaled_card_rect,
};
use renku_mission_control::expose_layout::{scaled_pill_metrics, sort_slots_for_paint};
use renku_mission_control::icons::{McIcon, mc_icon_image};
use renku_mission_control::workspaces::{
    StripDropTarget, scaled_grid_controls_metrics, scaled_strip_metrics,
};
use std::sync::Arc;
use std::time::Instant;

#[derive(Clone, Copy)]
struct TooltipStyle {
    bg_rgb: u32,
    border_rgb: u32,
    text_rgb: u32,
    font_px: f32,
    pad_x: f32,
    pad_y: f32,
}

impl TooltipStyle {
    fn from_palette(p: &Palette) -> Self {
        let scale = p.font_scale();
        Self {
            bg_rgb: p.pill_bg,
            border_rgb: p.pill_border,
            text_rgb: p.pill_text,
            font_px: p.scaled_font(11.5),
            pad_x: (8.0 * scale).round(),
            pad_y: (4.0 * scale).round(),
        }
    }
}

struct StripTooltipView {
    text: SharedString,
    style: TooltipStyle,
}

impl Render for StripTooltipView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .px(px(self.style.pad_x))
            .py(px(self.style.pad_y))
            .rounded(px(4.0))
            .bg(rgba(rgb_alpha(self.style.bg_rgb, 0.96)))
            .border_1()
            .border_color(rgb(self.style.border_rgb))
            .text_size(px(self.style.font_px))
            .text_color(rgb(self.style.text_rgb))
            .whitespace_nowrap()
            .child(self.text.clone())
    }
}

fn build_strip_tooltip(text: SharedString, style: TooltipStyle, cx: &mut App) -> AnyView {
    cx.new(|_| StripTooltipView { text, style }).into()
}

impl MissionControlView {
    fn render_workspace_strip(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = &self.palette;
        let strip_m = scaled_strip_metrics(p.font_scale());
        let tooltip_style = TooltipStyle::from_palette(p);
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
                        .text_size(px(self.palette.scaled_font(10.0)))
                        .text_color(rgb(if tile.is_active { 0x111111 } else { 0xFFFFFF }))
                        .child(SharedString::from(format!("{}", ws_idx + 1))),
                );
            }

            // Drop-target golden tint overlay during window drag (smoothly faded)
            if self.pose.phase == TimelinePhase::Open && self.slide.is_none() {
                let tint_motion = if self.reduce_motion {
                    Motion::instant()
                } else {
                    Motion::ease_out(ms(120))
                };
                thumb = thumb.child(
                    div()
                        .absolute()
                        .inset_0()
                        .bg(rgb(HAIKU_GOLD_HEX))
                        .animate_opacity(
                            ("mc-ws-drop-tint", ws_idx),
                            if is_drop { 0.24 } else { 0.0 },
                            tint_motion,
                        ),
                );
            } else if is_drop {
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
                let remove_tooltip =
                    SharedString::from(self.catalog.tr("Remove Workspace").to_string());
                let close_sz = strip_m.close_btn_size;
                let close_icon_sz = strip_m.close_icon_size;
                thumb = thumb.child(
                    div()
                        .id(("mc-ws-close", ws_idx))
                        .cursor_pointer()
                        .absolute()
                        .right(px(3.0))
                        .top(px(3.0))
                        .w(px(close_sz))
                        .h(px(close_sz))
                        .rounded(px(close_sz * 0.5))
                        .bg(rgba(0x181818D8))
                        .border_1()
                        .border_color(rgb(0x909090))
                        .flex()
                        .items_center()
                        .justify_center()
                        .tooltip(move |_window, cx| {
                            build_strip_tooltip(remove_tooltip.clone(), tooltip_style, cx)
                        })
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.remove_empty_workspace(close_ws, cx);
                            }),
                        )
                        .child(
                            img(mc_icon_image(McIcon::Close, close_icon_sz as u32, 0xFFFFFF))
                                .w(px(close_icon_sz))
                                .h(px(close_icon_sz)),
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

            let strip_interactive = self.pose.phase == TimelinePhase::Open
                && !self.timeline.is_animating()
                && self.slide.is_none();

            let mut slot_body = div()
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(strip_m.label_gap))
                .child(thumb);

            if !compact {
                let label = self.catalog.workspace_label(ws_idx + 1);
                slot_body = slot_body.child(
                    div()
                        .text_size(px(self.palette.scaled_font(11.5)))
                        .text_color(rgb(text_col))
                        .whitespace_nowrap()
                        .child(SharedString::from(label)),
                );
            }

            let body_node: gpui::AnyElement = if strip_interactive
                && !self.reduce_motion
                && let Some(appear_key) = self.added_ws.appear_id_for(ws_idx)
            {
                slot_body
                    .with_appear_transition(
                        ("mc-ws-new", appear_key),
                        Transition::move_edge(Edge::Trailing, 14.0)
                            .combined(Transition::opacity_from(0.45)),
                        Motion::snappy(),
                    )
                    .into_any_element()
            } else {
                slot_body.into_any_element()
            };

            let slot_inner = div()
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
                .child(body_node);

            let extra_h = self.strip_layout.label_h;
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
            let add_bg = if is_drop {
                rgb_alpha(HAIKU_GOLD_HEX, 0.95)
            } else {
                p.btn_bg_rgba
            };
            let add_border = if is_drop {
                rgb_alpha(HAIKU_GOLD_HEX, 1.0)
            } else {
                p.btn_border_rgba
            };
            let add_motion = if self.reduce_motion {
                Motion::instant()
            } else {
                Motion::ease_out(ms(120))
            };
            let add_tooltip = SharedString::from(self.catalog.tr("Add Workspace").to_string());
            let add_icon_sz = strip_m.add_icon_size;
            let add_btn = div()
                .id("mc-ws-add")
                .cursor_pointer()
                .absolute()
                .left(px(add_rect.x))
                .top(px(add_rect.y))
                .w(px(add_rect.w))
                .h(px(add_rect.h))
                .rounded(px(4.0))
                .bg(rgba(add_bg))
                .when(!is_drop, |d| d.hover(|s| s.bg(rgba(p.btn_hover_rgba))))
                .border_1()
                .border_color(rgba(add_border))
                .flex()
                .items_center()
                .justify_center()
                .tooltip(move |_window, cx| {
                    build_strip_tooltip(add_tooltip.clone(), tooltip_style, cx)
                })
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
                        add_icon_sz as u32,
                        if is_drop { 0x111111 } else { p.strip_text },
                    ))
                    .w(px(add_icon_sz))
                    .h(px(add_icon_sz)),
                );
            bar = bar.child(
                add_btn
                    .animated("mc-ws-add-anim", add_motion)
                    .bg(AnimColor::rgba(add_bg))
                    .border_color(AnimColor::rgba(add_border)),
            );
        }

        // Frosted right-aligned `Columns − N +` / `Rows − M +` grid stepper so
        // users can shape any RenkuOS workspace matrix (up to 32 workspaces).
        bar = bar.child(self.render_grid_controls(strip_h, cx));

        bar
    }

    fn render_grid_controls(&self, strip_h: f32, cx: &mut Context<Self>) -> impl IntoElement {
        let p = &self.palette;
        let gc = scaled_grid_controls_metrics(p.font_scale());
        let g = self.grid;
        let cols_minus_ok = g.can_remove_column();
        let cols_plus_ok = g.can_add_column();
        let rows_minus_ok = g.can_remove_row();
        let rows_plus_ok = g.can_add_row();

        let make_stepper_btn = |id: &'static str, icon: McIcon, enabled: bool| {
            let fg = if enabled { p.strip_text } else { 0x808A96 };
            div()
                .id(id)
                .w(px(gc.btn_size))
                .h(px(gc.btn_size))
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
                .child(
                    img(mc_icon_image(icon, gc.icon_size as u32, fg))
                        .w(px(gc.icon_size))
                        .h(px(gc.icon_size)),
                )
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
                .gap(px(gc.label_gap))
                .child(
                    div()
                        .text_size(px(p.scaled_font(11.5)))
                        .text_color(rgb(p.strip_subtext))
                        .whitespace_nowrap()
                        .child(SharedString::from(label)),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(gc.btn_gap))
                        .child(minus_btn)
                        .child(
                            div()
                                .w(px(gc.counter_w))
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(px(p.scaled_font(12.0)))
                                .text_color(rgb(p.strip_text))
                                .child(SharedString::from(format!("{value}"))),
                        )
                        .child(plus_btn),
                )
        };

        let box_h = gc.panel_h;
        let top_y = ((strip_h - box_h) * 0.5).max(8.0);
        div()
            .id("mc-grid-controls")
            .absolute()
            .right(px(16.0))
            .top(px(top_y))
            .w(px(gc.panel_w))
            .px(px(gc.pad_x))
            .py(px(gc.pad_y))
            .rounded(px(5.0))
            .bg(rgba(rgb_alpha(0xFFFFFF, if p.is_dark { 0.06 } else { 0.10 })))
            .border_1()
            .border_color(rgba(p.strip_border_rgba))
            .flex()
            .flex_col()
            .gap(px(gc.row_gap))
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
            TimelinePhase::Open => self.quick_zoom_token.or(dragging_token).or(self.hovered_token).or_else(|| {
                self.selected_idx
                    .and_then(|i| self.slots.get(i))
                    .map(|s| s.token)
            }),
        };
        let paint_order = sort_slots_for_paint(&self.slots, &front_to_back_tokens, top_token);
        let highlight_alpha = self.active_highlight_alpha();

        let mut elements = Vec::with_capacity(self.slots.len() + 1);
        for idx in paint_order {
            let slot = &self.slots[idx];
            let token = slot.token;
            let Some(vis) = self.visuals.get(&token) else {
                continue;
            };
            let is_zoomed = self.quick_zoom_token == Some(token);
            let is_selected = self.selected_idx == Some(idx);
            let is_hovered = self.hovered_token == Some(token);
            let is_highlighted = (is_zoomed || is_hovered || is_selected) && highlight_alpha > 0.02;
            let is_dragged_source = dragging_token == Some(token);

            if is_zoomed && !self.live_compositor_zoom && self.pose.phase == TimelinePhase::Open {
                elements.push(
                    div()
                        .id("mc-quick-zoom-scrim")
                        .absolute()
                        .left(px(0.0))
                        .top(px(self.strip_layout.strip_rect.h))
                        .w(px(self.metrics.screen.w))
                        .h(px((self.metrics.screen.h - self.strip_layout.strip_rect.h).max(1.0)))
                        .bg(rgba(0x0000_0078))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.clear_quick_zoom(cx);
                            }),
                        )
                        .into_any_element(),
                );
            }

            // Keyframe-eased rect morph between desktop frame and Exposé slot!
            let base_rect = interpolate_rect(slot.desktop_rect, slot.slot_rect, self.pose.morph_t);

            // Unified spring scale target for hover / keyboard-focus lift and
            // smooth AnimRect slot reflow while Mission Control is open!
            // In live compositor zoom mode, keep card frames 1:1 with the
            // compositor-scaled live windows so borders align pixel-exactly.
            let hover_target: f32 = if self.live_compositor_zoom {
                1.0
            } else if is_dragged_source {
                0.94
            } else if is_hovered {
                1.028
            } else if is_selected {
                1.016
            } else {
                1.0
            };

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
            let active_preview = if is_zoomed {
                self.quick_zoom_hires
                    .as_ref()
                    .filter(|(t, _)| *t == token)
                    .map(|(_, img)| img.clone())
                    .or_else(|| vis.preview.clone())
            } else {
                vis.preview.clone()
            };

            let card_body: gpui::AnyElement = if self.live_compositor_zoom && !vis.info.is_minimized
            {
                // Live compositor zoom mode: the real desktop window renders
                // directly beneath our transparent overlay at 60 FPS — draw
                // ONLY the crisp golden selection/hover/zoom highlight frame!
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
                    .into_any_element()
            } else if let Some(preview_img) = active_preview {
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
                            .text_size(px(p.scaled_font(11.0)))
                            .text_color(rgb(p.pill_text))
                            .child(SharedString::from(self.catalog.tr("Minimized").to_string())),
                    );
                }
                fallback.into_any_element()
            };

            // Centered beveled title pill floating cleanly below the exact w×h
            // window card so the window image is never vertically compressed at
            // morph_t == 0.0 (pixel-exact match with desktop frame!).
            let pill_m = scaled_pill_metrics(p.font_scale());
            let mut pill = div()
                .max_w(px(
                    (base_rect.w + pill_m.overhang_x * 2.0)
                        .clamp(pill_m.min_max_w, pill_m.max_max_w),
                ))
                .h(px(pill_m.pill_h))
                .px(px(pill_m.pad_x))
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
                .gap(px(pill_m.content_gap));

            if let Some(ic) = vis.icon.clone() {
                pill = pill.child(
                    img(ImageSource::Render(ic))
                        .w(px(pill_m.icon_size))
                        .h(px(pill_m.icon_size))
                        .flex_shrink_0(),
                );
            }
            pill = pill.child(
                div()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_size(px(p.scaled_font(12.0)))
                    .text_color(rgb(p.pill_text))
                    .child(SharedString::from(title)),
            );

            let show_pill = self.quick_zoom_token.is_none() || is_zoomed;
            let pill_holder = if show_pill {
                Some(
                    div()
                        .absolute()
                        .left(px(-pill_m.overhang_x))
                        .right(px(-pill_m.overhang_x))
                        .bottom(px(-pill_m.pill_bottom_offset - self.pose.pill_offset_y))
                        .h(px(pill_m.pill_h))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(pill),
                )
            } else {
                None
            };

            let token_id = u64::from(token as u32);
            let card_el = div()
                .id(("mc-win-card", token_id))
                .cursor_pointer()
                .absolute()
                .opacity(if is_dragged_source { 0.35 } else { 1.0 })
                .on_hover(cx.listener(move |this, hovering: &bool, _, cx| {
                    if this.quick_zoom_token.is_some() && this.quick_zoom_token != Some(token) {
                        return;
                    }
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
                        if this.quick_zoom_token.is_some()
                            && this.quick_zoom_token != Some(token)
                        {
                            this.clear_quick_zoom(cx);
                            return;
                        }
                        let sx: f32 = ev.position.x.into();
                        let sy: f32 = ev.position.y.into();
                        this.selected_idx = Some(idx);
                        let init_ghost = drag_ghost_target_size(pw_for_drag, ph_for_drag, false);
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
                            ghost_size: Animated::new(init_ghost),
                        });
                        cx.notify();
                    }),
                )
                .child(card_body)
                .children(pill_holder);

            let card = if self.timeline.is_animating()
                || is_sliding
                || self.pose.phase != TimelinePhase::Open
            {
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
                // Smooth spring reflow across Exposé slot changes, hover lift,
                // and Spacebar Quick-Zoom peek (~84% viewport enlargement).
                let target_r = if is_zoomed {
                    self.quick_zoom_rect(token)
                        .unwrap_or_else(|| scaled_card_rect(base_rect, hover_target))
                } else {
                    scaled_card_rect(base_rect, hover_target)
                };
                let target_anim = AnimRect::new(target_r.x, target_r.y, target_r.w, target_r.h);
                let card_motion = if self.reduce_motion {
                    Motion::instant()
                } else {
                    Motion::snappy()
                };
                card_el
                    .animate(
                        ("mc-card-rect", token_id),
                        target_anim,
                        card_motion,
                        |el, r| {
                            el.left(px(r.x))
                                .top(px(r.y))
                                .w(px(r.w.max(1.0)))
                                .h(px(r.h.max(1.0)))
                        },
                    )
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
                            .text_size(px(p.scaled_font(15.0)))
                            .text_color(rgb(p.pill_text))
                            .child(SharedString::from(
                                self.catalog.tr("No open windows").to_string(),
                            )),
                    )
                    .child(
                        div()
                            .text_size(px(p.scaled_font(12.0)))
                            .text_color(rgb(p.pill_subtext))
                            .child(SharedString::from(
                                self.catalog
                                    .tr("Open an application or switch workspaces above.")
                                    .to_string(),
                            )),
                    ),
            )
    }

    fn render_drag_ghost(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let drag = self.drag.as_mut().filter(|d| d.active)?;
        let (raw_w, raw_h) = drag.ghost_size.sample(window, cx);
        let ghost_w = raw_w.clamp(96.0, 260.0);
        let ghost_h = raw_h.clamp(60.0, 180.0);
        let cur_x = drag.cur_x;
        let cur_y = drag.cur_y;
        let preview = drag.preview.clone();
        let title = drag.title.clone();

        let inner: gpui::AnyElement = if let Some(preview_img) = preview {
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
                .text_size(px(self.palette.scaled_font(11.5)))
                .text_color(rgb(self.palette.pill_text))
                .child(SharedString::from(title))
                .into_any_element()
        };

        Some(
            div()
                .absolute()
                .left(px(cur_x - ghost_w * 0.5))
                .top(px(cur_y - ghost_h * 0.5))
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
        for img in std::mem::take(&mut self.stale_images) {
            let _ = window.drop_image(img);
        }
        // Keep layout synchronized immediately if ScreenChanged resized the
        // native window before our switch timer fired (prevents cropped frames).
        self.sync_viewport_size(window);

        // Advance keyframe enter/exit morph timeline on every animation frame.
        if !self.is_hidden && self.timeline.is_animating() {
            let now = Instant::now();
            let dt = now.duration_since(self.last_frame_at).as_secs_f32();
            self.last_frame_at = now;
            self.pose = self.timeline.advance(dt);
            self.step_pending_compositor_clear();
            if self.trace_enabled {
                self.trace_frame += 1;
                eprintln!(
                    "[mc-trace] f={} t={:.1}ms dt={:.1}ms morph={:.3} strip_y={:.1} phase={:?} hl={:.0}",
                    self.trace_frame,
                    now.duration_since(self.started_at).as_secs_f64() * 1000.0,
                    dt * 1000.0,
                    self.pose.morph_t,
                    self.pose.strip_offset_y,
                    self.pose.phase,
                    self.active_highlight_alpha(),
                );
            }
            if self.timeline.is_animating() {
                window.request_animation_frame();
            } else {
                self.finish_dismiss_if_ready(window, cx);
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
        } else if self.quick_zoom_token.is_some() {
            self.catalog.tr("Space or Esc to zoom out · Enter to switch")
        } else {
            self.catalog
                .tr("Click a window to switch · Space to zoom · Esc to close")
        };

        let sw = self.metrics.screen.w;
        let sh = self.metrics.screen.h;
        let active_bg_rgb = self
            .bg_rgb_by_ws
            .get(&self.active_workspace)
            .copied()
            .unwrap_or(self.metrics.desktop_bg_rgb);
        let active_wp = self.wallpapers_by_ws.get(&self.active_workspace).cloned();

        // Keep keyboard focus pinned to Mission Control while visible so
        // Space (Quick-Zoom), Escape, arrows, and Enter always respond.
        if !self.is_hidden && !self.focus_handle.is_focused(window) {
            window.focus(&self.focus_handle, cx);
        }

        let mut root = div()
            .id("mc-root")
            .track_focus(&self.focus_handle)
            .relative()
            .size_full()
            .overflow_hidden()
            // In live compositor zoom mode, app_server's Window::ShapeContains()
            // treats alpha == 0 pixels on B_TRANSPARENT_WINDOW as click-through.
            // A 2/255 (~0.8%) invisible veil ensures every click, hover, and drag
            // lands in Mission Control without darkening the live desktop.
            .bg(if self.live_compositor_zoom {
                rgba(0x0000_0002)
            } else {
                rgb(SPACE_BACKDROP_HEX)
            })
            .on_key_down(cx.listener(Self::on_key_down))
            .on_scroll(cx.listener(Self::on_scroll))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    // Clicking the empty desktop backdrop closes Quick-Zoom first,
                    // or smoothly dismisses Mission Control when in grid mode.
                    if this.quick_zoom_token.is_some() {
                        this.clear_quick_zoom(cx);
                    } else if this.drag.is_none() {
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

        if !self.live_compositor_zoom {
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
        }

        // Smoothly dissolve the real Deskbar out on open and back in on close
        // so Frame 0 and final close frame match the live desktop pixel-for-pixel.
        if !self.live_compositor_zoom
            && self.slide.is_none()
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

        // Subtle bottom navigation/drag hint pill (lifted above a bottom Deskbar
        // in live compositor zoom mode so it never overlaps Deskbar icons).
        let hint_bottom = if self.live_compositor_zoom
            && let Some(db) = self.metrics.deskbar
            && db.y + db.h >= self.metrics.screen.h - 8.0
            && db.h < 120.0
        {
            db.h + 8.0
        } else {
            10.0
        };
        root = root.child(
            div()
                .absolute()
                .left(px(0.0))
                .bottom(px(hint_bottom))
                .w(px(self.metrics.screen.w))
                .flex()
                .items_center()
                .justify_center()
                .opacity(self.pose.pill_alpha * 0.88)
                .child(
                    div()
                        .px(px((12.0 * p.font_scale()).round()))
                        .py(px((4.0 * p.font_scale()).round()))
                        .rounded(px(4.0))
                        .bg(rgba(rgb_alpha(p.hint_bg, 0.72)))
                        .text_size(px(p.scaled_font(11.5)))
                        .text_color(rgb(p.hint_text))
                        .child(SharedString::from(hint_text.to_string())),
                ),
        );

        // Floating dragged window preview ghost on top of everything
        if let Some(ghost) = self.render_drag_ghost(window, cx) {
            root = root.child(ghost);
        }

        root
    }
}

