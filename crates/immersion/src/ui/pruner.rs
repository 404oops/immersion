//! Version Pruner modal: two side-by-side dotted-grid version graph panes
//! showing Before (with pruned nodes highlighted) and After (the reparented
//! surviving graph), backup count footers under each pane, and a spinbox
//! counter letting the user choose how many backups to keep.

use std::collections::HashSet;
use std::rc::Rc;
use std::time::Instant;

use gpui::{
    AnyElement, Context, ElementId, FontWeight, PathBuilder, ScrollHandle, SharedString, Window,
    canvas, div, point, prelude::*, px, size,
};
use musit_core::backend::{
    ProjectStorageSnapshot, VersionGraphNode, format_bytes, preview_pruned_graph,
    select_versions_to_keep,
};
use vampir::color::{WHITE, argb};

use crate::app::RootView;
use crate::i18n::{tr, tr_args};
use crate::theme::{MONO_FONT, Theme};
use crate::ui::controls::{
    ButtonVariant, ScrollAxis, SpinboxSettings, caption, lerp_rgba, modal_opacity, panel_button,
    scrollbar, themed_spinbox,
};
use crate::ui::graph_layout::{self, GraphNode, LABEL_FONT_PX, NODE_HALF_H, SUB_LABEL_FONT_PX};
use crate::ui::lighting;
use crate::ui::modals::popup_size;
use crate::ui::version_manager::GraphPaintData;

const PREVIEW_ZOOM: f32 = 0.82;
const PREVIEW_PANE_WIDTH: f32 = 420.0;

pub(crate) struct PrunerState {
    pub project_name: String,
    pub source_nodes: Vec<VersionGraphNode>,
    pub storage: ProjectStorageSnapshot,
    pub keep_count: usize,
    pub keep_ids: HashSet<String>,
    pub after_bytes: u64,
    pub saved_bytes: u64,
    pub before_nodes: Vec<GraphNode>,
    pub before_extent: (f32, f32),
    pub before_gutters: Vec<f32>,
    pub before_paint: Rc<GraphPaintData>,
    pub after_nodes: Vec<GraphNode>,
    pub after_extent: (f32, f32),
    pub after_gutters: Vec<f32>,
    pub after_paint: Rc<GraphPaintData>,
    pub before_scroll: ScrollHandle,
    pub after_scroll: ScrollHandle,
    pub enter_at: Option<Instant>,
    pub exit_at: Option<Instant>,
}

impl PrunerState {
    pub fn new(
        project_name: String,
        source_nodes: Vec<VersionGraphNode>,
        storage: ProjectStorageSnapshot,
    ) -> Self {
        let total = source_nodes.len();
        let initial_keep = if total > 1 { (total / 2).max(1) } else { total };
        let mut before_nodes: Vec<GraphNode> =
            source_nodes.iter().cloned().map(GraphNode::from).collect();
        let before_fitted =
            graph_layout::layout_for_pane(&mut before_nodes, PREVIEW_PANE_WIDTH / PREVIEW_ZOOM);
        let before_extent = graph_layout::extent(&before_nodes);
        let before_paint = Rc::new(GraphPaintData::new(&before_nodes));

        let mut state = Self {
            project_name,
            source_nodes,
            storage,
            keep_count: initial_keep,
            keep_ids: HashSet::new(),
            after_bytes: 0,
            saved_bytes: 0,
            before_nodes,
            before_extent,
            before_gutters: before_fitted.placement.gutters,
            before_paint,
            after_nodes: Vec::new(),
            after_extent: (0.0, 0.0),
            after_gutters: Vec::new(),
            after_paint: Rc::default(),
            before_scroll: ScrollHandle::new(),
            after_scroll: ScrollHandle::new(),
            enter_at: Some(Instant::now()),
            exit_at: None,
        };
        state.recompute_after();
        state
    }

    pub fn set_keep_count(&mut self, keep_count: usize) {
        let max = self.source_nodes.len().max(1);
        let clamped = if self.source_nodes.is_empty() {
            0
        } else {
            keep_count.clamp(1, max)
        };
        if clamped == self.keep_count {
            return;
        }
        self.keep_count = clamped;
        self.recompute_after();
    }

    fn recompute_after(&mut self) {
        self.keep_ids = select_versions_to_keep(&self.source_nodes, self.keep_count);
        let (after_bytes, saved_bytes) = self.storage.preview_after(&self.keep_ids);
        self.after_bytes = after_bytes;
        self.saved_bytes = saved_bytes;
        let pruned_graph = preview_pruned_graph(&self.source_nodes, &self.keep_ids);
        let mut after_nodes: Vec<GraphNode> =
            pruned_graph.into_iter().map(GraphNode::from).collect();
        let after_fitted =
            graph_layout::layout_for_pane(&mut after_nodes, PREVIEW_PANE_WIDTH / PREVIEW_ZOOM);
        self.after_extent = graph_layout::extent(&after_nodes);
        self.after_gutters = after_fitted.placement.gutters;
        self.after_paint = Rc::new(GraphPaintData::new(&after_nodes));
        self.after_nodes = after_nodes;
    }

    pub fn delete_ids(&self) -> HashSet<String> {
        self.source_nodes
            .iter()
            .filter(|n| !self.keep_ids.contains(&n.version.id))
            .map(|n| n.version.id.clone())
            .collect()
    }
}

impl RootView {
    pub fn open_pruner(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.controls.focus_root(window, cx);
        let project_name = self
            .backend
            .projects()
            .get(self.backend.selected_project_index() as usize)
            .map(|p| p.name.clone())
            .unwrap_or_default();
        let source_nodes = self.backend.selected_project_version_graph();
        let storage = self.backend.selected_project_storage_snapshot();
        let state = PrunerState::new(project_name, source_nodes, storage);
        let keep_text = state.keep_count.to_string();
        self.pruner_keep_input
            .update(cx, |input, cx| input.set_text(&keep_text, cx));
        self.pruner = Some(state);
        cx.notify();
    }

    pub fn request_close_pruner(&mut self, cx: &mut Context<Self>) {
        let Some(pruner) = self.pruner.as_mut() else {
            return;
        };
        if pruner.exit_at.is_some() {
            return;
        }
        pruner.exit_at = Some(Instant::now());
        cx.notify();
        Self::schedule_modal_exit(cx, |root| {
            if root.pruner.as_ref().is_some_and(|p| p.exit_at.is_some()) {
                root.pruner = None;
            }
        });
    }

    pub(crate) fn render_pruner_layer(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let Some(pruner) = self.pruner.as_ref() else {
            return Vec::new();
        };
        let theme = self.theme;
        let (scrim_opacity, _) = modal_opacity(pruner.enter_at, pruner.exit_at);
        let modal_size = popup_size(window, (760.0, 480.0), (1060.0, 680.0), (940.0, 560.0));

        let total = pruner.source_nodes.len();
        let kept_count = pruner.keep_ids.len();
        let remove_count = total.saturating_sub(kept_count);
        let keep_count_i32 = pruner.keep_count as i32;
        let max_keep_i32 = total.max(1) as i32;
        let project_name = pruner.project_name.clone();
        let enter_at = pruner.enter_at;
        let exit_at = pruner.exit_at;

        let before_size = format_bytes(pruner.storage.total_bytes);
        let after_size = format_bytes(pruner.after_bytes);
        let saved_size = format_bytes(pruner.saved_bytes);

        let before_pane = self.render_pruner_grid_pane(
            "pruner-before",
            tr("pruner.before"),
            tr_args(
                "pruner.before_count",
                &[("count", &total.to_string()), ("size", &before_size)],
            ),
            &pruner.before_nodes,
            pruner.before_extent,
            &pruner.before_gutters,
            &pruner.before_paint,
            Some(&pruner.keep_ids),
            &pruner.before_scroll.clone(),
            cx,
        );
        let after_footer = if remove_count > 0 {
            tr_args(
                "pruner.after_count",
                &[
                    ("keep", &kept_count.to_string()),
                    ("remove", &remove_count.to_string()),
                    ("size", &after_size),
                    ("saved", &saved_size),
                ],
            )
        } else {
            tr_args(
                "pruner.after_count_none",
                &[("keep", &kept_count.to_string()), ("size", &after_size)],
            )
        };
        let after_pane = self.render_pruner_grid_pane(
            "pruner-after",
            tr("pruner.after"),
            after_footer,
            &pruner.after_nodes,
            pruner.after_extent,
            &pruner.after_gutters,
            &pruner.after_paint,
            None,
            &pruner.after_scroll.clone(),
            cx,
        );

        let keep_input = self.pruner_keep_input.clone();
        let apply_label = if remove_count > 0 {
            tr_args("pruner.apply", &[("count", &remove_count.to_string())])
        } else {
            tr("pruner.nothing_to_prune").to_string()
        };

        let content = div()
            .size_full()
            .flex()
            .flex_col()
            .p(px(14.0))
            .gap(px(12.0))
            // Header.
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .child(
                        div()
                            .text_size(px(18.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(theme.vm_text_primary)
                            .child(SharedString::new_static(tr("pruner.title"))),
                    )
                    .when(!project_name.is_empty(), |el| {
                        el.child(
                            div()
                                .text_size(px(13.0))
                                .text_color(theme.vm_text_meta)
                                .truncate()
                                .child(SharedString::from(project_name)),
                        )
                    }),
            )
            // Side-by-side Before / After grid panes.
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .gap(px(12.0))
                    .child(before_pane)
                    .child(after_pane),
            )
            // Footer: counter + Cancel / Prune actions.
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(12.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.0))
                            .child(
                                div()
                                    .text_size(px(12.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.vm_text_primary)
                                    .whitespace_nowrap()
                                    .child(SharedString::new_static(tr("pruner.keep_label"))),
                            )
                            .child(themed_spinbox(
                                "pruner-keep",
                                SpinboxSettings {
                                    value: keep_count_i32,
                                    min: 1,
                                    max: max_keep_i32,
                                    enabled: total > 1,
                                },
                                &keep_input,
                                &theme,
                                cx,
                                |this, value, _w, cx| {
                                    if let Some(pruner) = this.pruner.as_mut() {
                                        pruner.set_keep_count(value.max(1) as usize);
                                        let text = pruner.keep_count.to_string();
                                        this.pruner_keep_input
                                            .update(cx, |input, cx| input.set_text(&text, cx));
                                    }
                                    cx.notify();
                                },
                            )),
                    )
                    .child(div().flex_1())
                    .child(div().flex_none().min_w(px(90.0)).child(panel_button(
                        "pruner-cancel",
                        tr("common.cancel"),
                        ButtonVariant::Soft,
                        true,
                        &theme,
                        cx,
                        |this, _w, cx| {
                            this.request_close_pruner(cx);
                        },
                    )))
                    .child(div().flex_none().min_w(px(120.0)).child(panel_button(
                        "pruner-apply",
                        &apply_label,
                        ButtonVariant::Danger,
                        remove_count > 0,
                        &theme,
                        cx,
                        |this, _w, cx| {
                            if let Some(pruner) = this.pruner.as_ref() {
                                let delete_ids = pruner.delete_ids();
                                if !delete_ids.is_empty() {
                                    this.backend.prune_selected_project_versions(&delete_ids);
                                }
                            }
                            this.request_close_pruner(cx);
                        },
                    ))),
            );

        vec![
            div()
                .id("pruner-scrim")
                .absolute()
                .inset_0()
                .bg(theme.modal_scrim)
                .opacity(scrim_opacity)
                .occlude()
                .on_mouse_down(
                    gpui::MouseButton::Left,
                    cx.listener(|this, _event, _window, cx| {
                        if this.controls.dragging_anything() {
                            return;
                        }
                        this.request_close_pruner(cx);
                    }),
                )
                .on_mouse_move(
                    cx.listener(|this, event: &gpui::MouseMoveEvent, _window, cx| {
                        this.global_mouse_move(event, cx);
                    }),
                )
                .on_mouse_up(
                    gpui::MouseButton::Left,
                    cx.listener(|this, _event, _window, cx| {
                        this.global_mouse_up(cx);
                    }),
                )
                .into_any_element(),
            self.popup_frame(
                "pruner-popup",
                modal_size,
                content.into_any_element(),
                enter_at,
                exit_at,
                cx,
            )
            .into_any_element(),
        ]
    }

    #[allow(clippy::too_many_arguments)]
    fn render_pruner_grid_pane(
        &self,
        id: &'static str,
        heading: &'static str,
        footer: String,
        nodes: &[GraphNode],
        extent: (f32, f32),
        gutters: &[f32],
        paint_data: &Rc<GraphPaintData>,
        keep_ids_for_dimming: Option<&HashSet<String>>,
        scroll_handle: &ScrollHandle,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let theme = self.theme;
        let zoom = PREVIEW_ZOOM;
        let content_w = extent.0 * zoom;
        let content_h = extent.1 * zoom;
        let paint_data = paint_data.clone();
        let gutters = gutters.to_vec();
        let kept_flags: Rc<Vec<bool>> = Rc::new(match keep_ids_for_dimming {
            Some(keep) => nodes
                .iter()
                .map(|node| keep.contains(&node.version.id))
                .collect(),
            None => vec![true; nodes.len()],
        });
        let kept_for_canvas = kept_flags.clone();

        let rendered_nodes: Vec<_> = nodes
            .iter()
            .enumerate()
            .map(|(index, node)| {
                let will_keep = kept_flags[index];
                render_preview_node(id, index, node, zoom, will_keep, &theme)
            })
            .collect();

        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(caption(&theme, heading))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .rounded(px(8.0))
                    .bg(theme.vm_graph)
                    .border_1()
                    .border_color(theme.vm_border)
                    .shadow(lighting::panel(theme.is_dark_mode))
                    .overflow_hidden()
                    .relative()
                    .when(nodes.is_empty(), |el| {
                        el.child(
                            div()
                                .absolute()
                                .inset_0()
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(px(13.0))
                                .text_color(theme.vm_text_meta)
                                .child(SharedString::new_static(tr("versions.none"))),
                        )
                    })
                    .when(!nodes.is_empty(), |el| {
                        el.child(
                            div()
                                .absolute()
                                .inset(px(6.0))
                                .child(
                                    div()
                                        .id(ElementId::Name(format!("{id}-scroll").into()))
                                        .size_full()
                                        .overflow_scroll()
                                        .restrict_scroll_to_axis()
                                        .track_scroll(scroll_handle)
                                        .child(
                                            div()
                                                .flex_none()
                                                .w(px(content_w))
                                                .h(px(content_h))
                                                .min_w_full()
                                                .min_h_full()
                                                .relative()
                                                .child(
                                                    canvas(
                                                        |_bounds, _window, _cx| {},
                                                        move |bounds, _state, window, _cx| {
                                                            paint_preview_canvas(
                                                                bounds,
                                                                zoom,
                                                                &theme,
                                                                &paint_data,
                                                                &gutters,
                                                                &kept_for_canvas,
                                                                window,
                                                            );
                                                        },
                                                    )
                                                    .absolute()
                                                    .size_full(),
                                                )
                                                .children(rendered_nodes),
                                        ),
                                )
                                .child(scrollbar(
                                    if id == "pruner-before" {
                                        "pruner-before-v"
                                    } else {
                                        "pruner-after-v"
                                    },
                                    scroll_handle,
                                    ScrollAxis::Vertical,
                                    self,
                                    cx,
                                ))
                                .child(scrollbar(
                                    if id == "pruner-before" {
                                        "pruner-before-h"
                                    } else {
                                        "pruner-after-h"
                                    },
                                    scroll_handle,
                                    ScrollAxis::Horizontal,
                                    self,
                                    cx,
                                )),
                        )
                    }),
            )
            // Bottom backup count label under the pane.
            .child(
                div()
                    .flex_none()
                    .text_size(px(12.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.vm_text_meta)
                    .child(SharedString::from(footer)),
            )
    }
}

fn render_preview_node(
    pane_id: &'static str,
    index: usize,
    node: &GraphNode,
    zoom: f32,
    will_keep: bool,
    theme: &Theme,
) -> impl IntoElement + use<> {
    let current = node.version.is_current;
    let compressed = node.version.is_compressed;
    let text_zoom = zoom.clamp(0.75, 1.4);
    let fill_color = if !will_keep {
        theme.button_danger_fill
    } else if current {
        theme.vm_node_current_fill
    } else {
        theme.vm_node_fill
    };
    let border_color = if !will_keep {
        theme.button_danger_label
    } else if current {
        theme.success_border
    } else {
        theme.node_border
    };
    let label_color = if !will_keep {
        theme.button_danger_label
    } else if current {
        WHITE
    } else {
        theme.vm_node_label
    };
    let sub_label_color = if current && will_keep {
        argb(0xffee_f2ff)
    } else {
        theme.vm_text_meta
    };
    let show_full =
        !node.version.full_label.is_empty() && node.version.full_label != node.version.label;

    div()
        .id(ElementId::NamedInteger(pane_id.into(), index as u64))
        .absolute()
        .left(px(((node.x - node.half_w) * zoom).round()))
        .top(px(((node.y - NODE_HALF_H) * zoom).round()))
        .w(px((node.half_w * 2.0 * zoom).round()))
        .h(px((NODE_HALF_H * 2.0 * zoom).round()))
        .when(!will_keep, |el| el.opacity(0.48))
        .child(
            div()
                .absolute()
                .inset_0()
                .rounded(px(9.0 * zoom))
                .bg(lighting::lit(
                    fill_color,
                    if current && will_keep { 0.1 } else { 0.05 },
                ))
                .border(px(if compressed || !will_keep { 1.5 } else { 1.0 }))
                .when(compressed || !will_keep, |el| el.border_dashed())
                .border_color(border_color)
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(1.0))
                .overflow_hidden()
                .child(
                    div()
                        .text_size(px(LABEL_FONT_PX * text_zoom))
                        .font_family(MONO_FONT)
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(label_color)
                        .child(SharedString::from(if node.version.label.is_empty() {
                            "?".to_string()
                        } else {
                            node.version.label.clone()
                        })),
                )
                .when(show_full, |el| {
                    el.child(
                        div()
                            .text_size(px(SUB_LABEL_FONT_PX * text_zoom))
                            .font_family(MONO_FONT)
                            .text_color(sub_label_color)
                            .opacity(0.9)
                            .child(SharedString::from(node.version.full_label.clone())),
                    )
                }),
        )
}

fn paint_preview_canvas(
    bounds: gpui::Bounds<gpui::Pixels>,
    zoom: f32,
    theme: &Theme,
    paint_data: &GraphPaintData,
    gutters: &[f32],
    kept_flags: &[bool],
    window: &mut Window,
) {
    let origin = bounds.origin;
    let grid_step = (graph_layout::GRID * zoom).max(10.0).round();
    let scale = window.scale_factor().max(0.1);
    let to_device = |v: f32| (v * scale).round();
    let dot_device = to_device(2.0 * zoom.clamp(0.7, 1.6)).max(2.0);
    let dot_size = dot_device / scale;
    let dot_radius = dot_size / 2.0;
    let grid_color = theme.vm_graph_grid;
    let width = f32::from(bounds.size.width);
    let height = f32::from(bounds.size.height);
    let mask = window.content_mask().bounds;
    let visible_left = (f32::from(mask.left()) - f32::from(origin.x)).max(0.0);
    let visible_top = (f32::from(mask.top()) - f32::from(origin.y)).max(0.0);
    let visible_right = (f32::from(mask.right()) - f32::from(origin.x)).min(width);
    let visible_bottom = (f32::from(mask.bottom()) - f32::from(origin.y)).min(height);

    let mut gx = ((visible_left + dot_radius) / grid_step).ceil().max(0.0) * grid_step;
    while gx + dot_radius <= visible_right {
        let mut gy = ((visible_top + dot_radius) / grid_step).ceil().max(0.0) * grid_step;
        while gy + dot_radius <= visible_bottom {
            let left = to_device(f32::from(origin.x) + gx - dot_radius) / scale;
            let top = to_device(f32::from(origin.y) + gy - dot_radius) / scale;
            window.paint_quad(
                gpui::PaintQuad::new(gpui::Bounds::new(
                    point(px(left), px(top)),
                    size(px(dot_size), px(dot_size)),
                ))
                .background(grid_color)
                .corner_radii(px(dot_radius)),
            );
            gy += grid_step;
        }
        gx += grid_step;
    }

    let base_link = lerp_rgba(theme.vm_graph, theme.vm_graph_link, 0.65);
    let pruned_link = lerp_rgba(theme.vm_graph, theme.button_danger_label, 0.35);
    let stroke_width = 1.5 * zoom.clamp(0.7, 1.5);
    let half = stroke_width * 0.5;
    let snap = |v: f32| (v * 2.0).round() / 2.0;

    for (index, node) in paint_data.nodes.iter().enumerate() {
        let Some(parent_index) = node.parent_index else {
            continue;
        };
        let parent = &paint_data.nodes[parent_index];
        let x1 = (parent.x + parent.half_w) * zoom;
        let y1 = parent.y * zoom;
        let x2 = (node.x - node.half_w) * zoom;
        let y2 = node.y * zoom;
        let mid_x = gutters
            .get(parent.col)
            .copied()
            .unwrap_or((parent.x + node.x) * 0.5)
            * zoom;

        let link_min_x = x1.min(x2).min(mid_x) - 12.0;
        let link_max_x = x1.max(x2).max(mid_x) + 12.0;
        let link_min_y = y1.min(y2) - 12.0;
        let link_max_y = y1.max(y2) + 12.0;
        if link_max_x < visible_left
            || link_min_x > visible_right
            || link_max_y < visible_top
            || link_min_y > visible_bottom
        {
            continue;
        }

        let kept = kept_flags.get(index).copied().unwrap_or(true)
            && kept_flags.get(parent_index).copied().unwrap_or(true);
        let color = if kept { base_link } else { pruned_link };
        let drop = (y2 - y1).abs();
        let radius = (10.0 * zoom).min(drop / 2.0);
        let mut bar = |x: f32, y: f32, w: f32, h: f32| {
            if w <= 0.0 || h <= 0.0 {
                return;
            }
            window.paint_quad(
                gpui::PaintQuad::new(gpui::Bounds::new(
                    point(origin.x + px(snap(x)), origin.y + px(snap(y))),
                    size(px(snap(w)), px(snap(h))),
                ))
                .background(color),
            );
        };
        if radius <= 1.0 {
            bar(x1, y1 - half, x2 - x1, stroke_width);
        } else {
            let down = if y2 > y1 { 1.0 } else { -1.0 };
            bar(x1, y1 - half, mid_x - radius - x1, stroke_width);
            bar(
                mid_x - half,
                y1.min(y2) + radius,
                stroke_width,
                drop - 2.0 * radius,
            );
            bar(mid_x + radius, y2 - half, x2 - mid_x - radius, stroke_width);
            let mut turn = |from: (f32, f32), ctrl: (f32, f32), to: (f32, f32)| {
                let mut builder = PathBuilder::stroke(px(stroke_width));
                builder.move_to(point(origin.x + px(from.0), origin.y + px(from.1)));
                builder.curve_to(
                    point(origin.x + px(to.0), origin.y + px(to.1)),
                    point(origin.x + px(ctrl.0), origin.y + px(ctrl.1)),
                );
                if let Ok(path) = builder.build() {
                    window.paint_path(path, color);
                }
            };
            turn(
                (mid_x - radius, y1),
                (mid_x, y1),
                (mid_x, y1 + radius * down),
            );
            turn(
                (mid_x, y2 - radius * down),
                (mid_x, y2),
                (mid_x + radius, y2),
            );
        }
    }
}
