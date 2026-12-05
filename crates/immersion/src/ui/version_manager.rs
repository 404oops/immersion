//! Version graph pane (dotted grid, orthogonal links, ancestry highlight)
//! and the bottom details panel (blame, description, notes); both live in
//! the main view.

use gpui::{
    Context, ElementId, FontWeight, MouseButton, MouseDownEvent, ObjectFit, PathBuilder, Rgba,
    SharedString, Window, canvas, div, img, point, prelude::*, px, size,
};

use crate::app::RootView;
use crate::i18n::{tr, tr_args};
use crate::theme::{MONO_FONT, Theme};
use crate::ui::controls::{
    ButtonVariant, CONTROL_HEIGHT, ScrollAxis, caption, lerp_rgba, panel_button, scrollbar,
    text_area,
};
use crate::ui::graph_layout::{self, GraphNode, LABEL_FONT_PX, NODE_HALF_H, SUB_LABEL_FONT_PX};
use crate::ui::lighting;
use crate::ui::modals::delete_version_confirm;
use vampir::color::{WHITE, argb};

use std::sync::LazyLock;

static HOME_DIR: LazyLock<Option<String>> =
    LazyLock::new(|| std::env::var("HOME").ok().filter(|home| !home.is_empty()));

pub(crate) struct PaintNode {
    pub(crate) parent_index: Option<usize>,
    pub(crate) x: f32,
    pub(crate) y: f32,
    pub(crate) half_w: f32,
    pub(crate) col: usize,
}

/// Geometry shared by successive paints; rebuilt only when the graph is laid out.
/// Uses dense indices instead of duplicating ID strings across multiple maps.
#[derive(Default)]
pub(crate) struct GraphPaintData {
    pub(crate) nodes: Vec<PaintNode>,
    index_by_id: std::collections::HashMap<String, usize>,
}

impl GraphPaintData {
    pub(crate) fn ancestors_mask(&self, version_id: &str) -> Vec<bool> {
        let mut mask = vec![false; self.nodes.len()];
        let Some(mut current) = self.index_by_id.get(version_id).copied() else {
            return mask;
        };
        while current < mask.len() && !mask[current] {
            mask[current] = true;
            match self.nodes[current].parent_index {
                Some(parent) => current = parent,
                None => break,
            }
        }
        mask
    }

    pub(crate) fn new(graph: &[GraphNode]) -> Self {
        let mut index_by_id = std::collections::HashMap::with_capacity(graph.len());
        for (index, node) in graph.iter().enumerate() {
            index_by_id.insert(node.version.id.clone(), index);
        }
        let nodes = graph
            .iter()
            .map(|node| PaintNode {
                parent_index: if node.parent_id.is_empty() {
                    None
                } else {
                    index_by_id.get(&node.parent_id).copied()
                },
                x: node.x,
                y: node.y,
                half_w: node.half_w,
                col: node.col,
            })
            .collect();
        Self { nodes, index_by_id }
    }
}

impl RootView {
    pub(crate) fn render_graph_panel(
        &mut self,
        window: &Window,
        cx: &mut Context<RootView>,
    ) -> impl IntoElement {
        // The pane may have been resized since the last layout.
        self.sync_graph_columns();
        let theme = self.theme;
        let graph_empty = self.vm_graph.is_empty();
        let (extent_w, extent_h) = self.vm_graph_extent;
        let zoom = self.graph_zoom;
        let occluder = crate::ui::modals::settings_opaque_bounds(
            self.settings_open,
            self.settings_enter_at,
            self.settings_exit_at,
            window,
        );
        // The content is at least viewport-sized (min_w_full/min_h_full below)
        // so the dotted grid covers the whole pane even when the graph is
        // small — taffy resolves those against this frame's container, unlike
        // a max() against the previous frame's `graph_scroll.bounds()`.
        let content_w = extent_w * zoom;
        let content_h = extent_h * zoom;

        // Settings animation and slider drags repaint the background too.
        // Share immutable geometry and cached ancestry mask instead of cloning
        // every ID and rebuilding a map/set on every frame.
        let graph_paint = self.graph_paint.clone();
        let pan_active = self.graph_pan.as_ref().is_some_and(|pan| pan.moved);
        let gutters = self.vm_graph_placement.gutters.clone();
        let ancestors = self.selected_ancestors();
        // Viewport bounds in content coordinates for culling off-screen node
        // elements when the graph is large.
        let scroll_bounds = self.graph_scroll.bounds();
        let scroll_offset = self.graph_scroll.offset();
        let vp_w = f32::from(scroll_bounds.size.width);
        let vp_h = f32::from(scroll_bounds.size.height);
        let cull_rect = if vp_w > 1.0 && vp_h > 1.0 {
            let margin = 200.0;
            let left = -f32::from(scroll_offset.x) - margin;
            let top = -f32::from(scroll_offset.y) - margin;
            Some((
                left,
                top,
                left + vp_w + 2.0 * margin,
                top + vp_h + 2.0 * margin,
            ))
        } else {
            None
        };

        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .rounded(px(8.0))
            .bg(theme.vm_graph)
            .border_1()
            .border_color(theme.vm_border)
            .shadow(lighting::panel(theme.is_dark_mode))
            .overflow_hidden()
            .relative()
            .when(graph_empty, |el| {
                el.child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(15.0))
                        .text_color(theme.vm_text_meta)
                        .child(tr("versions.none")),
                )
            })
            .when(!graph_empty, |el| {
                // Scrollbars live inside the same 8px-inset frame as the
                // scroll container so their geometry matches the viewport.
                el.child(
                    // NB: absolute only — a trailing `.relative()` would clobber
                    // the position and collapse the scroll viewport's height.
                    div()
                        .absolute()
                        .inset(px(8.0))
                        .child(
                            div()
                                .id("vm-graph-scroll")
                                .size_full()
                                .overflow_scroll()
                                // Lock a trackpad gesture to the axis it started on;
                                // without it gpui picks the dominant axis per event and
                                // a near-vertical swipe flaps between the two.
                                .restrict_scroll_to_axis()
                                .track_scroll(&self.graph_scroll)
                                .child(
                                    div()
                                        .flex_none()
                                        .w(px(content_w))
                                        .h(px(content_h))
                                        .min_w_full()
                                        .min_h_full()
                                        .relative()
                                        // Cmd/Ctrl + wheel zooms around the cursor. This
                                        // lives on the child, not the scroll container:
                                        // gpui registers its built-in pan handler after
                                        // ours and bubble dispatch runs in reverse, so a
                                        // listener on the container itself would pan
                                        // before it could stop propagation.
                                        .on_scroll_wheel(cx.listener(
                                            |this, event: &gpui::ScrollWheelEvent, _window, cx| {
                                                if !(event.modifiers.platform
                                                    || event.modifiers.control)
                                                {
                                                    return;
                                                }
                                                let dy = match event.delta {
                                                    gpui::ScrollDelta::Pixels(delta) => {
                                                        f32::from(delta.y)
                                                    }
                                                    gpui::ScrollDelta::Lines(delta) => {
                                                        delta.y * 20.0
                                                    }
                                                };
                                                let factor = (1.0 + dy * 0.01).clamp(0.5, 2.0);
                                                this.set_graph_zoom(this.graph_zoom * factor, cx);
                                                cx.stop_propagation();
                                            },
                                        ))
                                        // Dragging anywhere on the canvas pans the view,
                                        // nodes included. A press on a node also marks it,
                                        // and the release selects it if the pointer never
                                        // travelled (see `global_mouse_up`).
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(|this, event: &MouseDownEvent, _w, cx| {
                                                this.graph_pan = Some(crate::app::GraphPan {
                                                    start_mouse: event.position,
                                                    start_offset: this.graph_scroll.offset(),
                                                    moved: false,
                                                });
                                                cx.notify();
                                            }),
                                        )
                                        .cursor(if pan_active {
                                            gpui::CursorStyle::ClosedHand
                                        } else {
                                            gpui::CursorStyle::OpenHand
                                        })
                                        // Canvas: dotted grid + links.
                                        .child(
                                            canvas(
                                                |_bounds, _window, _cx| {},
                                                move |bounds, _state, window, _cx| {
                                                    let origin = bounds.origin;

                                                    // Dotted grid from the very edge (index 0, so
                                                    // half a dot shows at the border and the
                                                    // lattice reads as endless), painted only for the
                                                    // visible clip — the full extent can be
                                                    // thousands of dots while the viewport
                                                    // shows ~700.
                                                    // One square cell in both directions, snapped
                                                    // to whole points so the dots cannot creep
                                                    // against the nodes between zoom levels.
                                                    let grid_step = (graph_layout::GRID * zoom)
                                                        .max(10.0)
                                                        .round();
                                                    // Dots are sized and placed in whole device
                                                    // pixels. Left on fractional ones they cover
                                                    // two pixels faintly on some cells and one
                                                    // brightly on others, which reads as the grid
                                                    // twinkling; the screen's scale factor is what
                                                    // makes that predictable.
                                                    let scale = window.scale_factor().max(0.1);
                                                    let to_device = |v: f32| (v * scale).round();
                                                    let dot_device =
                                                        to_device(2.0 * zoom.clamp(0.7, 1.6)).max(2.0);
                                                    let dot_size = dot_device / scale;
                                                    let dot_radius = dot_size / 2.0;
                                                    let grid_color = theme.vm_graph_grid;
                                                    let width = f32::from(bounds.size.width);
                                                    let height = f32::from(bounds.size.height);
                                                    let mask = window.content_mask().bounds;
                                                    let visible_left = (f32::from(mask.left())
                                                        - f32::from(origin.x))
                                                    .max(0.0);
                                                    let visible_top = (f32::from(mask.top())
                                                        - f32::from(origin.y))
                                                    .max(0.0);
                                                    let visible_right = (f32::from(mask.right())
                                                        - f32::from(origin.x))
                                                    .min(width);
                                                    let visible_bottom = (f32::from(mask.bottom())
                                                        - f32::from(origin.y))
                                                    .min(height);
                                                    // Opaque modal rectangle in canvas-local
                                                    // coordinates, so dots/links hidden behind
                                                    // the Settings panel are not painted.
                                                    let occ = occluder.map(|rect| {
                                                        (
                                                            f32::from(rect.left())
                                                                - f32::from(origin.x),
                                                            f32::from(rect.top())
                                                                - f32::from(origin.y),
                                                            f32::from(rect.right())
                                                                - f32::from(origin.x),
                                                            f32::from(rect.bottom())
                                                                - f32::from(origin.y),
                                                        )
                                                    });
                                                    // Only dots that fit whole: one clipped by the
                                                    // pane's edge would show as a half dot along
                                                    // the border.
                                                    let mut gx = ((visible_left + dot_radius)
                                                        / grid_step)
                                                        .ceil()
                                                        .max(0.0)
                                                        * grid_step;
                                                    while gx + dot_radius <= visible_right {
                                                        let mut gy = ((visible_top + dot_radius)
                                                            / grid_step)
                                                            .ceil()
                                                            .max(0.0)
                                                            * grid_step;
                                                        let x_in_occ = occ.is_some_and(
                                                            |(ol, _, or, _)| {
                                                                gx - dot_radius >= ol
                                                                    && gx + dot_radius <= or
                                                            },
                                                        );
                                                        while gy + dot_radius <= visible_bottom {
                                                            if x_in_occ
                                                                && occ.is_some_and(
                                                                    |(_, ot, _, ob)| {
                                                                        gy - dot_radius >= ot
                                                                            && gy + dot_radius <= ob
                                                                    },
                                                                )
                                                            {
                                                                gy += grid_step;
                                                                continue;
                                                            }
                                                            // Snapped in absolute window space, so
                                                            // the canvas's own fractional origin
                                                            // does not put every dot half a pixel
                                                            // off the physical grid.
                                                            let left = to_device(
                                                                f32::from(origin.x) + gx - dot_radius,
                                                            ) / scale;
                                                            let top = to_device(
                                                                f32::from(origin.y) + gy - dot_radius,
                                                            ) / scale;
                                                            window.paint_quad(
                                                                gpui::PaintQuad::new(
                                                                    gpui::Bounds::new(
                                                                        point(px(left), px(top)),
                                                                        size(
                                                                            px(dot_size),
                                                                            px(dot_size),
                                                                        ),
                                                                    ),
                                                                )
                                                                .background(grid_color)
                                                                .corner_radii(px(dot_radius)),
                                                            );
                                                            gy += grid_step;
                                                        }
                                                        gx += grid_step;
                                                    }

                                                    // Orthogonal parent->child links (viewport-culled).
                                                    for (index, node) in
                                                        graph_paint.nodes.iter().enumerate()
                                                    {
                                                        let Some(parent_index) = node.parent_index
                                                        else {
                                                            continue;
                                                        };
                                                        let parent =
                                                            &graph_paint.nodes[parent_index];
                                                        let x1 = (parent.x + parent.half_w) * zoom;
                                                        let y1 = parent.y * zoom;
                                                        let x2 = (node.x - node.half_w) * zoom;
                                                        let y2 = node.y * zoom;
                                                        // Descend through the column gutter, so a
                                                        // parent's trunk stays straight whatever
                                                        // widths its children have.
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
                                                            || occ.is_some_and(|(ol, ot, or, ob)| {
                                                                link_min_x >= ol
                                                                    && link_max_x <= or
                                                                    && link_min_y >= ot
                                                                    && link_max_y <= ob
                                                            })
                                                        {
                                                            continue;
                                                        }

                                                        let highlighted = ancestors
                                                            .get(parent_index)
                                                            .copied()
                                                            .unwrap_or(false)
                                                            && ancestors
                                                                .get(index)
                                                                .copied()
                                                                .unwrap_or(false);

                                                        let stroke_width =
                                                            (if highlighted { 2.0 } else { 1.5 })
                                                                * zoom.clamp(0.7, 1.5);
                                                        // Quiet by default: the wire sits back
                                                        // toward the grid, and only the selected
                                                        // version's ancestry comes forward.
                                                        let color = if highlighted {
                                                            theme.vm_graph_link_active
                                                        } else {
                                                            lerp_rgba(
                                                                theme.vm_graph,
                                                                theme.vm_graph_link,
                                                                0.55,
                                                            )
                                                        };
                                                        // Straight runs as axis-aligned quads
                                                        // (crisp, no jaggies) joined by rounded
                                                        // corners, so an elbow reads as a soft
                                                        // wire rather than a hard right angle.
                                                        let snap = |v: f32| (v * 2.0).round() / 2.0;
                                                        let half = stroke_width * 0.5;
                                                        let drop = (y2 - y1).abs();
                                                        let radius = (10.0 * zoom).min(drop / 2.0);
                                                        let mut bar = |x: f32,
                                                                       y: f32,
                                                                       w: f32,
                                                                       h: f32| {
                                                            if w <= 0.0 || h <= 0.0 {
                                                                return;
                                                            }
                                                            window.paint_quad(gpui::PaintQuad::new(
                                                                gpui::Bounds::new(
                                                                    point(
                                                                        origin.x + px(snap(x)),
                                                                        origin.y + px(snap(y)),
                                                                    ),
                                                                    size(px(snap(w)), px(snap(h))),
                                                                ),
                                                            ).background(color));
                                                        };
                                                        if radius <= 1.0 {
                                                            // Same row: a single straight run.
                                                            bar(
                                                                x1,
                                                                y1 - half,
                                                                x2 - x1,
                                                                stroke_width,
                                                            );
                                                        } else {
                                                            let down =
                                                                if y2 > y1 { 1.0 } else { -1.0 };
                                                            bar(
                                                                x1,
                                                                y1 - half,
                                                                mid_x - radius - x1,
                                                                stroke_width,
                                                            );
                                                            bar(
                                                                mid_x - half,
                                                                y1.min(y2) + radius,
                                                                stroke_width,
                                                                drop - 2.0 * radius,
                                                            );
                                                            bar(
                                                                mid_x + radius,
                                                                y2 - half,
                                                                x2 - mid_x - radius,
                                                                stroke_width,
                                                            );
                                                            // The two quarter-turns, as stroked
                                                            // quadratic arcs between those runs.
                                                            let mut turn = |from: (f32, f32),
                                                                            ctrl: (f32, f32),
                                                                            to: (f32, f32)| {
                                                                let mut builder = PathBuilder::stroke(
                                                                    px(stroke_width),
                                                                );
                                                                builder.move_to(point(
                                                                    origin.x + px(from.0),
                                                                    origin.y + px(from.1),
                                                                ));
                                                                builder.curve_to(
                                                                    point(
                                                                        origin.x + px(to.0),
                                                                        origin.y + px(to.1),
                                                                    ),
                                                                    point(
                                                                        origin.x + px(ctrl.0),
                                                                        origin.y + px(ctrl.1),
                                                                    ),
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
                                                },
                                            )
                                            .absolute()
                                            .size_full(),
                                        )
                                        // Nodes (viewport-culled when the pane bounds are known).
                                        .children(self.vm_graph.iter().enumerate().filter_map(
                                            |(index, node)| {
                                                if let Some((cl, ct, cr, cb)) = cull_rect {
                                                    let left = (node.x - node.half_w) * zoom;
                                                    let right = (node.x + node.half_w) * zoom;
                                                    let top = (node.y - NODE_HALF_H) * zoom;
                                                    let bottom = (node.y + NODE_HALF_H) * zoom;
                                                    if right < cl
                                                        || left > cr
                                                        || bottom < ct
                                                        || top > cb
                                                    {
                                                        return None;
                                                    }
                                                }
                                                Some(self.render_graph_node(index, node, zoom, cx))
                                            },
                                        )),
                                ),
                        )
                        .child(scrollbar(
                            "graph-v",
                            &self.graph_scroll.clone(),
                            ScrollAxis::Vertical,
                            self,
                            cx,
                        ))
                        .child(scrollbar(
                            "graph-h",
                            &self.graph_scroll.clone(),
                            ScrollAxis::Horizontal,
                            self,
                            cx,
                        ))
                        // Zoom controls (also: cmd/ctrl + wheel). The cluster
                        // occludes the graph, so presses in the gaps between
                        // its buttons do not reach the nodes either.
                        .child(
                            div()
                                .id("graph-zoom-controls")
                                .absolute()
                                .top(px(6.0))
                                .right(px(14.0))
                                .flex()
                                .items_center()
                                .gap(px(4.0))
                                .occlude()
                                .child(self.graph_zoom_button(
                                    "graph-zoom-out",
                                    "\u{2212}",
                                    cx,
                                    |this, cx| {
                                        this.set_graph_zoom(this.graph_zoom / 1.15, cx);
                                    },
                                ))
                                .child(
                                    div()
                                        .id("graph-zoom-reset")
                                        .h(px(22.0))
                                        .px(px(6.0))
                                        .rounded(px(4.0))
                                        .flex()
                                        .items_center()
                                        .cursor_pointer()
                                        .bg(lighting::lit(theme.button_soft_fill, 0.08))
                                        .border_1()
                                        .border_color(lighting::rim(
                                            theme.button_soft_fill,
                                            theme.is_dark_mode,
                                        ))
                                        .shadow(lighting::raised(theme.is_dark_mode))
                                        .text_size(px(10.0))
                                        .font_family(MONO_FONT)
                                        .text_color(theme.text_muted)
                                        .hover(move |style| style.bg(theme.button_soft_fill))
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(|this, _event, _window, cx| {
                                                cx.stop_propagation();
                                                this.set_graph_zoom(1.0, cx);
                                            }),
                                        )
                                        .child(SharedString::from(format!("{:.0}%", zoom * 100.0))),
                                )
                                .child(self.graph_zoom_button(
                                    "graph-zoom-in",
                                    "+",
                                    cx,
                                    |this, cx| {
                                        this.set_graph_zoom(this.graph_zoom * 1.15, cx);
                                    },
                                )),
                        ),
                )
            })
    }

    fn graph_zoom_button(
        &self,
        id: &'static str,
        glyph: &'static str,
        cx: &mut Context<RootView>,
        on_click: impl Fn(&mut RootView, &mut Context<RootView>) + 'static,
    ) -> impl IntoElement {
        let theme = self.theme;
        div()
            .id(id)
            .w(px(22.0))
            .h(px(22.0))
            .rounded(px(4.0))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .bg(lighting::lit(theme.button_soft_fill, 0.08))
            .border_1()
            .border_color(lighting::rim(theme.button_soft_fill, theme.is_dark_mode))
            .shadow(lighting::raised(theme.is_dark_mode))
            .text_size(px(12.0))
            .text_color(theme.text_muted)
            .hover(move |style| style.bg(theme.button_soft_fill))
            // The press stops here: the controls float over the graph, and
            // without this the node (or the background pan) beneath would
            // also take it.
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _event, _window, cx| {
                    cx.stop_propagation();
                    on_click(this, cx);
                }),
            )
            .child(glyph)
    }

    fn render_graph_node(
        &self,
        index: usize,
        node: &GraphNode,
        zoom: f32,
        cx: &mut Context<RootView>,
    ) -> impl IntoElement + use<> {
        let theme = self.theme;
        let selected = self.vm_selected_id == node.version.id;
        let current = node.version.is_current;
        let compressed = node.version.is_compressed;
        // 0 = plain node, 1 = fully selected; in between while the selection
        // cross-fades from one version to another.
        let weight = self
            .node_fade
            .as_ref()
            .map(|fade| fade.weight(&node.version.id, selected))
            .unwrap_or(if selected { 1.0 } else { 0.0 });
        // Text shrinks slower than geometry so labels stay legible when
        // zoomed out.
        let text_zoom = zoom.clamp(0.75, 1.6);

        let white: Rgba = WHITE;
        let light = argb(0xffee_f2ff);
        let fill_color = if current {
            theme.vm_node_current_fill
        } else {
            lerp_rgba(theme.vm_node_fill, theme.vm_node_selected_fill, weight)
        };
        let border_color = if current {
            theme.success_border
        } else {
            lerp_rgba(theme.node_border, theme.vm_node_selected_border, weight)
        };
        let label_color = if current {
            white
        } else {
            lerp_rgba(theme.vm_node_label, white, weight)
        };
        let sub_label_color = if current {
            light
        } else {
            lerp_rgba(theme.vm_text_meta, light, weight)
        };
        let border_width = if compressed { 1.5 } else { 1.0 } + weight;

        let mut node_shadows = lighting::raised(theme.is_dark_mode);
        if current {
            node_shadows.push(lighting::glow(theme.success_strong, 0.45, 8.0 * zoom));
        } else if weight > 0.0 {
            node_shadows.push(lighting::glow(theme.accent, 0.4 * weight, 8.0 * zoom));
        }
        let version_id = node.version.id.clone();
        let show_full =
            !node.version.full_label.is_empty() && node.version.full_label != node.version.label;

        div()
            .id(ElementId::NamedInteger("vm-node".into(), index as u64))
            .absolute()
            // Whole points: the dot grid is snapped the same way, so a node
            // sits on its dots at every zoom instead of drifting a fraction
            // of a pixel each step.
            .left(px(((node.x - node.half_w) * zoom).round()))
            .top(px(((node.y - NODE_HALF_H) * zoom).round()))
            .w(px((node.half_w * 2.0 * zoom).round()))
            .h(px((NODE_HALF_H * 2.0 * zoom).round()))
            .cursor_pointer()
            // Body: lit card; the current and selected versions also glow.
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded(px(9.0 * zoom))
                    .bg(lighting::lit(
                        fill_color,
                        if current { 0.1 } else { 0.05 + 0.05 * weight },
                    ))
                    .shadow(node_shadows)
                    .border(px(border_width))
                    // Dashes mark versions compaction has reduced to
                    // compressed objects; restoring one decompresses it.
                    .when(compressed, |el| el.border_dashed())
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
                    .when(show_full && zoom > 0.7, |el| {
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
            .on_mouse_down(MouseButton::Right, {
                let id = version_id.clone();
                cx.listener(move |this, event: &MouseDownEvent, _window, cx| {
                    this.version_context_menu(&id, event, cx);
                })
            })
            // A press arms a click; the release selects, unless the pointer
            // travelled, in which case the press was the start of a pan (the
            // handler for that sits on the canvas beneath). Double-click
            // restores, like "Open Version".
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _window, cx| {
                    if event.click_count >= 2 {
                        cx.stop_propagation();
                        this.pending_node_click = None;
                        this.graph_pan = None;
                        this.pending_select_latest = true;
                        this.backend.restore_version_by_id(&version_id);
                        this.pump(cx);
                    } else {
                        this.pending_node_click = Some(version_id.clone());
                    }
                    cx.notify();
                }),
            )
    }

    /// Bottom details panel: project info, project note, and the selected
    /// version's metadata, note and actions, as three columns split by
    /// hairlines.
    pub(crate) fn render_details_panel(
        &mut self,
        window: &mut Window,
        cx: &mut Context<RootView>,
    ) -> impl IntoElement {
        let theme = self.theme;
        let selected_index = self.backend.selected_project_index();
        let project_item = if selected_index >= 0 {
            self.backend
                .projects()
                .get(selected_index as usize)
                .cloned()
        } else {
            None
        };
        let files = self.backend.selected_project_files();
        let current_file = self.backend.selected_project_primary_file().to_string();
        let primary_index = files
            .iter()
            .position(|file| *file == current_file)
            .unwrap_or(0);
        let has_selection = !self.vm_selected_id.is_empty();
        let selected_node = self.node_by_id(&self.vm_selected_id).cloned();
        let current_node = self.current_version_node().cloned();

        let version_label = match &selected_node {
            Some(node) if !node.version.full_label.is_empty() => node.version.full_label.clone(),
            Some(node) => node.version.id.clone(),
            None if has_selection => self.vm_selected_id.clone(),
            None => "\u{2014}".to_string(),
        };
        let selected_is_current = selected_node
            .as_ref()
            .is_some_and(|node| node.version.is_current);
        let saved_at = selected_node
            .as_ref()
            .map(|node| node.version.timestamp.clone())
            .filter(|timestamp| !timestamp.is_empty());
        let current_note = match (&current_node, selected_is_current) {
            (_, true) => None,
            (Some(node), false) => Some(tr_args(
                "versions.current_label",
                &[("version", &node.version.full_label)],
            )),
            (None, false) => Some(tr("versions.no_current").to_string()),
        };

        let panel = div()
            .size_full()
            .rounded(px(8.0))
            .bg(lighting::lit(theme.vm_side_panel, 0.02))
            .border_1()
            .border_color(theme.vm_border)
            .shadow(lighting::panel(theme.is_dark_mode))
            .overflow_hidden()
            .relative();

        // Empty state: nothing selected yet.
        let Some(project_item) = project_item else {
            return panel.child(
                div()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(13.0))
                    .text_color(theme.vm_text_meta)
                    .child(tr("versions.select_project")),
            );
        };

        let (detail_key_w, version_col_min_w) = {
            let metrics = self.ensure_ui_metrics(window);
            // Cap the version column's min width to ~45% of the viewport so
            // columns 1 & 2 stay usable even on narrow windows; the button row
            // wraps gracefully if it ever runs out of horizontal room.
            let max_col_w = (f32::from(window.viewport_size().width) * 0.44).max(320.0);
            (
                metrics.detail_key_width,
                metrics.version_actions_min_width.min(max_col_w),
            )
        };
        let path_display = match HOME_DIR.as_deref() {
            Some(home) if project_item.path.starts_with(home) => {
                format!("~{}", &project_item.path[home.len()..])
            }
            _ => project_item.path.clone(),
        };
        let last_opened = if project_item.last_opened.is_empty() {
            tr("versions.never").to_string()
        } else {
            project_item.last_opened.clone()
        };
        let title_icon = self.file_icon(&project_item.file);

        let divider = || div().w(px(1.0)).h_full().flex_none().bg(theme.vm_border);

        // No inner scrolling: the note areas flex-fill whatever height the
        // divider gives the panel, so the action buttons stay visible and
        // the three columns keep a level top and bottom line.
        panel.child(
            div().size_full().p(px(14.0)).child(
                div()
                    .size_full()
                    .flex()
                    .gap(px(16.0))
                    // Column 1: project.
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .flex()
                            .flex_col()
                            .gap(px(8.0))
                            .on_mouse_down(MouseButton::Right, {
                                let target = crate::ui::context_menus::Target::Project { path: self.backend.project_root_path(selected_index).unwrap_or_default().to_string(), file: project_item.file.clone() };
                                cx.listener(move |this, event: &MouseDownEvent, _window, cx| {
                                    this.show_context_menu(target.clone(), event.position, cx);
                                    cx.stop_propagation();
                                })
                            })
                            // Fixed-height blocks: the column can run short of
                            // room, and a shrinking text block clips to nothing.
                            .child(caption(&theme, tr("versions.project")))
                            .child(
                                div()
                                    .flex_none()
                                    .flex()
                                    .items_center()
                                    .gap(px(7.0))
                                    .when_some(title_icon, |el, icon| {
                                        el.child(
                                            img(icon)
                                                .w(px(20.0))
                                                .h(px(20.0))
                                                .flex_none()
                                                .object_fit(ObjectFit::Contain),
                                        )
                                    })
                                    .child(
                                        div()
                                            .min_w_0()
                                            .text_size(px(13.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme.vm_text_primary)
                                            .truncate()
                                            .child(SharedString::from(project_item.name.clone())),
                                    ),
                            )
                            // Only what the list does not already show: the
                            // file (a picker when the project has several),
                            // where it lives, and when it was last opened.
                            .child(
                                div()
                                    .flex_none()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.0))
                                    .map(|el| {
                                        if files.len() > 1 {
                                            el.child(
                                                div()
                                                    .h(px(CONTROL_HEIGHT))
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(8.0))
                                                    .child(detail_key(&theme, tr("versions.file"), detail_key_w))
                                                    .child(div().flex_1().min_w_0().child(
                                                        self.render_combo(
                                                            "primary-file",
                                                            primary_index,
                                                            &files,
                                                            None,
                                                            cx,
                                                            move |this, index, _w, cx| {
                                                                let files = this
                                                                    .backend
                                                                    .selected_project_files();
                                                                if let Some(file) = files.get(index)
                                                                {
                                                                    let file = file.clone();
                                                                    this.backend
                                                                        .set_selected_project_primary_file(
                                                                            &file,
                                                                        );
                                                                    this.pump(cx);
                                                                }
                                                                cx.notify();
                                                            },
                                                        ),
                                                    )),
                                            )
                                        } else {
                                            el.child(detail_row(
                                                &theme,
                                                tr("versions.file"),
                                                project_item.file.clone(),
                                                detail_key_w,
                                            ))
                                        }
                                    })
                                    .child(detail_row(
                                        &theme,
                                        tr("versions.path"),
                                        path_display,
                                        detail_key_w,
                                    ))
                                    .child(detail_row(
                                        &theme,
                                        tr("versions.opened"),
                                        last_opened,
                                        detail_key_w,
                                    )),
                            ),
                    )
                    .child(divider())
                    // Column 2: project note.
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .flex()
                            .flex_col()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .h(px(15.0))
                                    .flex_none()
                                    .flex()
                                    .items_center()
                                    .child(caption(&theme, tr("versions.project_note"))),
                            )
                            .child(text_area(
                                &self.project_note_input,
                                None,
                                true,
                                &theme,
                                window,
                                cx,
                            ))
                            .child(div().flex_none().flex().justify_end().child(
                                div().flex_none().min_w(px(96.0)).child(panel_button(
                                    "save-project-note",
                                    tr("versions.save_note"),
                                    ButtonVariant::Soft,
                                    true,
                                    &theme,
                                    cx,
                                    |this, _w, cx| {
                                        let note = this.project_note_input.read(cx).text();
                                        this.backend.set_selected_project_note(&note);
                                        // Saved: the field matches storage again, so a later
                                        // refresh may replace it.
                                        this.project_note_loaded = note;
                                        cx.notify();
                                    },
                                )),
                            )),
                    )
                    .child(divider())
                    // Column 3: selected version.
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(version_col_min_w))
                            .h_full()
                            .flex()
                            .flex_col()
                            .gap(px(8.0))
                            .on_mouse_down(MouseButton::Right, cx.listener(|this, event: &MouseDownEvent, _window, cx| {
                                if !this.vm_selected_id.is_empty() {
                                    this.version_context_menu(&this.vm_selected_id.clone(), event, cx);
                                }
                            }))
                            .child(
                                div()
                                    .h(px(15.0))
                                    .flex_none()
                                    .flex()
                                    .items_center()
                                    .gap(px(7.0))
                                    .child(caption(&theme, tr("versions.version")))
                                    .child(
                                        div()
                                            .text_size(px(13.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme.vm_text_primary)
                                            .child(SharedString::from(version_label)),
                                    )
                                    // Right-aligned metas: save time, current state.
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .flex()
                                            .justify_end()
                                            .items_center()
                                            .gap(px(10.0))
                                            .when_some(saved_at, |el, saved_at| {
                                                el.child(
                                                    div()
                                                        .flex()
                                                        .items_center()
                                                        .gap(px(4.0))
                                                        .text_size(px(11.0))
                                                        .text_color(theme.vm_text_meta)
                                                        .child(tr("versions.saved"))
                                                        .child(SharedString::from(saved_at)),
                                                )
                                            })
                                            .when(selected_is_current, |el| {
                                                el.child(
                                                    div().flex().items_center().gap(px(5.0)).child(
                                                        div()
                                                            .text_size(px(11.0))
                                                            .font_weight(FontWeight::MEDIUM)
                                                            .text_color(theme.success_strong)
                                                            .child(tr("versions.current")),
                                                    ),
                                                )
                                            })
                                            .when_some(current_note, |el, note| {
                                                el.child(
                                                    div()
                                                        .text_size(px(11.0))
                                                        .text_color(theme.vm_text_meta)
                                                        .truncate()
                                                        .child(SharedString::from(note)),
                                                )
                                            }),
                                    ),
                            )
                            .child(text_area(
                                &self.version_note_input,
                                None,
                                has_selection,
                                &theme,
                                window,
                                cx,
                            ))
                            // Actions: destructive on the left, the call to
                            // action on the right.
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .items_center()
                                    .flex_none()
                                    .gap(px(8.0))
                                    .child(div().flex_none().min_w(px(72.0)).child(panel_button(
                                        "delete-version",
                                        tr("versions.delete"),
                                        ButtonVariant::Danger,
                                        has_selection,
                                        &theme,
                                        cx,
                                        |this, _w, cx| {
                                            this.open_confirm(delete_version_confirm(
                                                &this.vm_selected_id,
                                                this.show_dev_details(),
                                            ));
                                            cx.notify();
                                        },
                                    )))
                                    .child(div().flex_1().min_w(px(4.0)))
                                    .child(div().flex_none().min_w(px(96.0)).child(panel_button(
                                        "save-version-note",
                                        tr("versions.save_note"),
                                        ButtonVariant::Soft,
                                        has_selection,
                                        &theme,
                                        cx,
                                        |this, _w, cx| {
                                            let note = this.version_note_input.read(cx).text();
                                            let version_id = this.vm_selected_id.clone();
                                            // The backend event refreshes the graph.
                                            this.backend.save_version_note(&version_id, &note);
                                            this.version_note_loaded = note;
                                            this.pump(cx);
                                            cx.notify();
                                        },
                                    )))
                                    .child(div().flex_none().min_w(px(104.0)).child(panel_button(
                                        "open-version",
                                        tr("versions.open"),
                                        ButtonVariant::Primary,
                                        has_selection,
                                        &theme,
                                        cx,
                                        |this, _w, cx| {
                                            let version_id = this.vm_selected_id.clone();
                                            this.pending_select_latest = true;
                                            this.backend.restore_version_by_id(&version_id);
                                            this.pump(cx);
                                            cx.notify();
                                        },
                                    ))),
                            ),
                    ),
            ),
        )
    }
}

/// One line of the project inspector: a muted key in a measured column and
/// its value.
fn detail_row(theme: &Theme, key: &str, value: String, key_width: f32) -> impl IntoElement {
    div()
        // Same height as the file picker, so the rows share one rhythm.
        .h(px(CONTROL_HEIGHT))
        .flex()
        .items_center()
        .gap(px(8.0))
        .child(detail_key(theme, key, key_width))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(px(12.0))
                .text_color(theme.vm_text_primary)
                .truncate()
                .child(SharedString::from(value)),
        )
}

/// Key column of the inspector rows, sized to the active language's widest key.
fn detail_key(theme: &Theme, key: &str, width: f32) -> impl IntoElement {
    div()
        .w(px(width))
        .flex_none()
        .text_size(px(12.0))
        .text_color(theme.vm_text_meta)
        .whitespace_nowrap()
        .child(SharedString::from(key.to_string()))
}

#[cfg(test)]
mod paint_cache_tests {
    use super::*;
    use musit_core::backend::{VersionEntry, VersionGraphNode};

    #[test]
    fn ancestor_lookup_terminates_on_cycles_and_missing_parents() {
        let graph = GraphPaintData {
            nodes: vec![
                PaintNode {
                    parent_index: Some(1),
                    x: 0.0,
                    y: 0.0,
                    half_w: 0.0,
                    col: 0,
                },
                PaintNode {
                    parent_index: Some(0),
                    x: 0.0,
                    y: 0.0,
                    half_w: 0.0,
                    col: 0,
                },
            ],
            index_by_id: [("child".into(), 0), ("parent".into(), 1)].into(),
        };
        assert_eq!(graph.ancestors_mask("child"), vec![true, true]);
        assert_eq!(graph.ancestors_mask("missing"), vec![false, false]);
        assert_eq!(graph.ancestors_mask(""), vec![false, false]);
    }

    #[test]
    fn geometry_tracks_relayout_and_replacement() {
        let parent = GraphNode::from(VersionGraphNode {
            version: VersionEntry {
                id: "parent".into(),
                ..VersionEntry::default()
            },
            parent_id: String::new(),
            depth: 0,
        });
        let mut child = GraphNode::from(VersionGraphNode {
            version: VersionEntry {
                id: "child".into(),
                ..VersionEntry::default()
            },
            parent_id: "parent".into(),
            depth: 1,
        });
        child.x = 42.0;
        let old = GraphPaintData::new(&[parent.clone(), child.clone()]);
        child.x = 84.0;
        let updated = GraphPaintData::new(&[parent, child]);
        assert_eq!(old.nodes[1].parent_index, Some(0));
        assert_eq!(old.nodes[1].x, 42.0);
        assert_eq!(updated.nodes[1].x, 84.0);
        assert_eq!(updated.ancestors_mask("child"), vec![true, true]);
        let cleared = GraphPaintData::new(&[]);
        assert!(cleared.nodes.is_empty());
        assert!(cleared.ancestors_mask("child").is_empty());
    }
}
