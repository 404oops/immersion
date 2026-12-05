//! Modal layer: the settings panel with its scrim, and the two vampir
//! dialogs — the projects-folder layout question and the confirm.

use gpui::{
    AnyElement, Context, ElementId, FontWeight, PathPromptOptions, SharedString, Window, div,
    prelude::*, px,
};

use crate::app::{ConfirmAction, ConfirmState, RootView};
use crate::i18n::{tr, tr_args};
use crate::theme::MODAL_EDGE_PADDING;
use crate::theme::MODAL_PANEL_RADIUS;
use crate::ui::controls::{
    ButtonVariant, CONFIRM_DIALOG, LAYOUT_DIALOG, ScrollAxis, SpinboxSettings, modal_opacity,
    panel_button, scrollbar, themed_spinbox, themed_switch,
};
use crate::ui::onboarding::{LAYOUTS, layout_choices};
use vampir::{DialogButton, dialog, radio_group};

/// Modal panel width/height rule.
pub(crate) fn popup_size(
    window: &Window,
    min: (f32, f32),
    max: (f32, f32),
    pref: (f32, f32),
) -> (f32, f32) {
    let viewport = window.viewport_size();
    let available_w = (f32::from(viewport.width) - MODAL_EDGE_PADDING).max(0.0);
    let available_h = (f32::from(viewport.height) - MODAL_EDGE_PADDING).max(0.0);
    (
        available_w.min(min.0.max(max.0.min(pref.0))),
        available_h.min(min.1.max(max.1.min(pref.1))),
    )
}

/// Window-space rectangle of the Settings panel when it is open and fully
/// opaque, so background canvases can skip painting completely hidden regions.
pub(crate) fn settings_opaque_bounds(
    settings_open: bool,
    enter_at: Option<std::time::Instant>,
    exit_at: Option<std::time::Instant>,
    window: &Window,
) -> Option<gpui::Bounds<gpui::Pixels>> {
    if !settings_open {
        return None;
    }
    let (opacity, _) = modal_opacity(enter_at, exit_at);
    if opacity < 0.999 {
        return None;
    }
    let viewport = window.viewport_size();
    let (w, h) = popup_size(window, (560.0, 480.0), (760.0, 720.0), (680.0, 640.0));
    let left = ((f32::from(viewport.width) - w) * 0.5).max(0.0);
    let top = ((f32::from(viewport.height) - h) * 0.5).max(0.0);
    Some(gpui::Bounds::new(
        gpui::point(px(left), px(top)),
        gpui::size(px(w), px(h)),
    ))
}

impl RootView {
    pub fn render_modal_layer(
        &mut self,
        window: &mut Window,
        cx: &mut Context<RootView>,
    ) -> Vec<AnyElement> {
        let theme = self.theme;
        let mut layers: Vec<AnyElement> = Vec::new();

        // The confirm dialog's question outlives the dialog by its fade, so
        // it has something to show on the way out; once the dialog has gone,
        // so has the question.
        if self.confirm.is_some() && self.controls.dialog_fade(CONFIRM_DIALOG).is_none() {
            self.confirm = None;
        }

        if self.settings_open {
            let (scrim_opacity, _) = modal_opacity(self.settings_enter_at, self.settings_exit_at);
            // Full-window scrim behind the panel. It occludes the root, so it
            // must forward the shared drag tracking (hue slider, scrollbars).
            layers.push(
                div()
                    .id("modal-scrim")
                    .absolute()
                    .inset_0()
                    .bg(theme.modal_scrim)
                    .opacity(scrim_opacity)
                    .occlude()
                    .on_mouse_down(
                        gpui::MouseButton::Left,
                        cx.listener(|this, _event, _window, cx| {
                            if this.controls.dragging_anything() || this.dialog_showing() {
                                return;
                            }
                            const SETTINGS_COMBOS: [&str; 4] = [
                                "language-settings",
                                "sort-settings",
                                "log-level",
                                "color-scheme",
                            ];
                            if SETTINGS_COMBOS
                                .iter()
                                .any(|&id| this.controls.is_combo_open(id))
                                || this.controls.take_combo_dismissal().is_some()
                            {
                                this.close_combo();
                            } else {
                                this.request_close_settings(cx);
                            }
                        }),
                    )
                    .on_mouse_move(cx.listener(
                        |this, event: &gpui::MouseMoveEvent, _window, cx| {
                            this.global_mouse_move(event, cx);
                        },
                    ))
                    .on_mouse_up(
                        gpui::MouseButton::Left,
                        cx.listener(|this, _event, _window, cx| {
                            this.global_mouse_up(cx);
                        }),
                    )
                    .into_any_element(),
            );
            layers.push(self.render_settings_modal(window, cx).into_any_element());
        }

        if self.pruner.is_some() {
            layers.extend(self.render_pruner_layer(window, cx));
        }

        // The dialogs bring their own scrim and fade, and are deferred, so
        // one opened from the settings panel paints over it.
        layers.extend(self.render_layout_dialog(cx));
        layers.extend(self.render_confirm_dialog(cx));

        layers
    }

    /// Centers a modal panel; opacity fade on enter/exit applied once to
    /// the whole panel (chrome + content).
    pub(crate) fn popup_frame(
        &self,
        id: &'static str,
        size: (f32, f32),
        content: AnyElement,
        enter_at: Option<std::time::Instant>,
        exit_at: Option<std::time::Instant>,
        cx: &mut Context<RootView>,
    ) -> impl IntoElement {
        let theme = self.theme;
        let (opacity, _) = modal_opacity(enter_at, exit_at);
        div()
            .id(ElementId::Name(format!("{id}-host").into()))
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .id(ElementId::Name(id.to_string().into()))
                    .w(px(size.0))
                    .h(px(size.1))
                    .rounded(px(MODAL_PANEL_RADIUS))
                    .bg(theme.vm_panel)
                    .border_1()
                    .border_color(theme.modal_border)
                    .occlude()
                    // The occluding panel swallows the root's mouse stream;
                    // forward the shared drag tracking (hue slider drags
                    // happen INSIDE this panel).
                    .on_mouse_move(cx.listener(
                        |this, event: &gpui::MouseMoveEvent, _window, cx| {
                            this.global_mouse_move(event, cx);
                        },
                    ))
                    .on_mouse_up(
                        gpui::MouseButton::Left,
                        cx.listener(|this, _event, _window, cx| {
                            this.global_mouse_up(cx);
                        }),
                    )
                    .overflow_hidden()
                    .opacity(opacity)
                    .child(content),
            )
    }

    // ---- Settings window ---------------------------------------------------

    fn render_settings_modal(
        &mut self,
        window: &mut Window,
        cx: &mut Context<RootView>,
    ) -> impl IntoElement {
        let theme = self.theme;
        let size = popup_size(window, (560.0, 480.0), (760.0, 720.0), (680.0, 640.0));

        let divider =
            |theme: &crate::theme::Theme| div().h(px(1.0)).w_full().flex_none().bg(theme.vm_border);

        let has_folder = self.backend.has_projects_folder();
        let folder_path = self.backend.projects_folder_path().to_string();
        let layout_name = match self.backend.projects_folder_layout() {
            "Bundles" => tr("layout.bundles.title"),
            "Files" => tr("layout.files.title"),
            other => other,
        }
        .to_string();
        let launch_supported = self.backend.launch_at_startup_supported();
        let launch_at_startup = self.backend.launch_at_startup();
        let (sort_options, log_options, scheme_options, language_options) = {
            let metrics = self.ensure_ui_metrics(window);
            (
                metrics.sort_options.clone(),
                metrics.log_options.clone(),
                metrics.scheme_options.clone(),
                metrics.language_options.clone(),
            )
        };
        let sort_index = if self.backend.sort_mode() == "Last Opened" {
            1
        } else {
            0
        };
        let log_index = if self.backend.log_level() == "Debug" {
            1
        } else {
            0
        };
        let scheme_index = match self.backend.color_scheme_mode_string() {
            "Light" => 1,
            "Dark" => 2,
            _ => 0,
        };
        let language_index = crate::i18n::language_index(self.backend.language());
        let dev_details = self.show_dev_details();
        let retention = self.backend.snapshot_retention();
        let retention_edit = self.retention_input.clone();
        let storage_saver_enabled = self.backend.storage_saver_enabled();
        let storage_saved_bytes = self.backend.storage_saved_bytes();
        let global_keep = self.backend.storage_saver_keep().clamp(1, 500);
        let global_keep_edit = self.global_pruner_keep_input.clone();
        let global_preview = self.global_prune_snapshot.preview(global_keep as usize);
        let estimated_freed_text =
            musit_core::backend::format_bytes(global_preview.estimated_freed_bytes);
        let storage_used_text =
            musit_core::backend::format_bytes(global_preview.total_storage_bytes);
        let storage_info = if storage_saved_bytes > 0 {
            let saved_text = musit_core::backend::format_bytes(storage_saved_bytes);
            tr_args(
                "settings.storage_info_with_saved",
                &[("used", &storage_used_text), ("saved", &saved_text)],
            )
        } else {
            tr_args(
                "settings.storage_info_used",
                &[("used", &storage_used_text)],
            )
        };
        let global_summary = if global_preview.total_projects == 0 {
            tr("settings.global_pruner_empty").to_string()
        } else if global_preview.remove_versions > 0 {
            tr_args(
                "settings.global_pruner_summary",
                &[
                    ("remove", &global_preview.remove_versions.to_string()),
                    ("projects", &global_preview.affected_projects.to_string()),
                    ("keep", &global_preview.keep_versions.to_string()),
                    ("total", &global_preview.total_versions.to_string()),
                    ("size", &estimated_freed_text),
                ],
            )
        } else {
            tr_args(
                "settings.global_pruner_none",
                &[
                    ("total", &global_preview.total_versions.to_string()),
                    ("projects", &global_preview.total_projects.to_string()),
                ],
            )
        };
        let global_prune_label = if global_preview.remove_versions > 0 {
            tr_args(
                "pruner.apply",
                &[("count", &global_preview.remove_versions.to_string())],
            )
        } else {
            tr("pruner.nothing_to_prune").to_string()
        };
        let notifications = self.backend.notifications_enabled();
        let hue_value = self.backend.theme_hue();
        let saturation_percent = (self.backend.theme_saturation() * 100.0).round() as i64;

        let section_label = move |text: &'static str| {
            div()
                .text_size(px(13.0))
                .font_weight(FontWeight::BOLD)
                .text_color(theme.vm_text_primary)
                .child(SharedString::new_static(text))
        };
        let meta_label = move |text: &'static str| {
            div()
                .text_size(px(12.0))
                .line_height(px(16.0))
                .text_color(theme.vm_text_meta)
                .child(SharedString::new_static(text))
        };
        let meta_text = move |text: String| {
            div()
                .text_size(px(12.0))
                .line_height(px(16.0))
                .text_color(theme.vm_text_meta)
                .child(SharedString::from(text))
        };

        let content = div()
            .size_full()
            .flex()
            .flex_col()
            .p(px(12.0))
            .gap(px(10.0))
            // Header.
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.0))
                    .child(
                        div()
                            .text_size(px(19.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(theme.vm_text_primary)
                            .child(tr("settings.title")),
                    )
                    .child(div().flex_1())
                    .child(div().flex_none().min_w(px(88.0)).child(panel_button(
                        "settings-close",
                        tr("common.close"),
                        ButtonVariant::Soft,
                        true,
                        &theme,
                        cx,
                        |this, _w, cx| {
                            this.request_close_settings(cx);
                        },
                    ))),
            )
            // Scrollable body.
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .rounded(px(8.0))
                    .bg(theme.vm_side_panel)
                    .border_1()
                    .border_color(theme.vm_border)
                    .overflow_hidden()
                    .relative()
                    .child(
                        div()
                            .id("settings-scroll")
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(&self.settings_scroll)
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(14.0))
                                    .px(px(14.0))
                                    .py(px(12.0))
                                    .child(
                                        div().flex().flex_col().gap(px(8.0))
                                            .child(section_label(tr("language.label")))
                                            .child(self.render_combo(
                                                "language-settings",
                                                language_index,
                                                &language_options,
                                                None,
                                                cx,
                                                |this, index, _window, cx| this.set_language(crate::i18n::LANGUAGES[index], cx),
                                            )),
                                    )
                                    .child(divider(&theme))
                                    // Projects folder.
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap(px(8.0))
                                            .child(section_label(tr("settings.projects_folder")))
                                            .child(if folder_path.is_empty() {
                                                meta_label(tr("settings.no_folder"))
                                            } else {
                                                meta_text(folder_path.clone())
                                            })
                                            .child(panel_button(
                                                "choose-folder",
                                                if has_folder {
                                                    tr("settings.add_folder")
                                                } else {
                                                    tr("settings.choose_folder")
                                                },
                                                ButtonVariant::Primary,
                                                true,
                                                &theme,
                                                cx,
                                                |this, _window, cx| {
                                                    this.prompt_for_projects_folder(cx);
                                                },
                                            )),
                                    )
                                    // Folder layout.
                                    .when(has_folder, |el| {
                                        el.child(
                                            div()
                                                .flex()
                                                .flex_col()
                                                .gap(px(8.0))
                                                .child(section_label(tr("settings.folder_layout")))
                                                .when(dev_details, |el| {
                                                    el.child(meta_label(tr("settings.stored_layout")))
                                                })
                                                .child(
                                                    div()
                                                        .text_size(px(12.0))
                                                        .text_color(theme.vm_text_primary)
                                                        .child(SharedString::from(crate::i18n::tr_args("settings.current_layout", &[("layout", &layout_name)]))),
                                                )
                                                .child(panel_button(
                                                    "change-layout",
                                                    tr("settings.change_layout"),
                                                    ButtonVariant::Soft,
                                                    !folder_path.is_empty(),
                                                    &theme,
                                                    cx,
                                                    |this, _window, cx| {
                                                        this.open_layout_dialog_for_current_folder();
                                                        cx.notify();
                                                    },
                                                )),
                                        )
                                        .child(divider(&theme))
                                    })
                                    // Launch at login.
                                    .when(launch_supported, |el| {
                                        el.child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(12.0))
                                                .child(
                                                    div()
                                                        .flex_1()
                                                        .flex()
                                                        .flex_col()
                                                        .gap(px(4.0))
                                                        .child(section_label(tr("settings.launch")))
                                                        .child(meta_label(
                                                            tr("settings.launch_detail"),
                                                        ))
                                                        .when(
                                                            launch_at_startup
                                                                && self.settings_launch_needs_approval,
                                                            |el| {
                                                                el.child(meta_label(
                                                                    tr("settings.launch_approval"),
                                                                ))
                                                            },
                                                        ),
                                                )
                                                .child(themed_switch(
                                                    "launch-switch",
                                                    launch_at_startup,
                                                    true,
                                                    &theme,
                                                    self,
                                                    cx,
                                                    |this, checked, _w, cx| {
                                                        this.backend.set_launch_at_startup(checked);
                                                        this.refresh_settings_preferences();
                                                        cx.notify();
                                                    },
                                                )),
                                        )
                                        .child(divider(&theme))
                                    })
                                    .when(crate::updater::supported(), |el| {
                                        el.child(
                                            div()
                                                .w_full()
                                                .min_w_0()
                                                .flex()
                                                .flex_col()
                                                .gap(px(4.0))
                                                .child(
                                                    div()
                                                        .w_full()
                                                        .flex()
                                                        .items_center()
                                                        .gap(px(12.0))
                                                        .child(
                                                            div()
                                                                .flex_1()
                                                                .min_w_0()
                                                                .child(section_label(tr("settings.auto_updates")).whitespace_normal()),
                                                        )
                                                        .child(themed_switch(
                                                            "auto-updates-switch",
                                                            self.settings_updates_enabled,
                                                            !self.settings_updates_externally_disabled,
                                                            &theme,
                                                            self,
                                                            cx,
                                                            |this, checked, _w, cx| {
                                                                this.update_settings_error =
                                                                    crate::updater::set_enabled(checked).is_err();
                                                                this.refresh_settings_preferences();
                                                                cx.notify();
                                                            },
                                                        )),
                                                )
                                                .child(meta_label(tr("settings.auto_updates_detail")).w_full().whitespace_normal())
                                                .when_some(
                                                    match crate::updater::status() {
                                                        crate::updater::UpdateStatus::None => None,
                                                        crate::updater::UpdateStatus::Downloading { version } => Some(
                                                            match version.as_deref() {
                                                                Some(version) => tr_args(
                                                                    "settings.auto_updates_downloading_version",
                                                                    &[("version", version)],
                                                                ),
                                                                None => tr("settings.auto_updates_downloading").to_string(),
                                                            },
                                                        ),
                                                        crate::updater::UpdateStatus::ReadyToInstall { version } => Some(
                                                            match version.as_deref() {
                                                                Some(version) => tr_args(
                                                                    "settings.auto_updates_ready_version",
                                                                    &[("version", version)],
                                                                ),
                                                                None => tr("settings.auto_updates_ready").to_string(),
                                                            },
                                                        ),
                                                    },
                                                    |el, notice| {
                                                        let mut banner_bg = theme.accent;
                                                        banner_bg.alpha = if theme.is_dark_mode { 0.16 } else { 0.12 };
                                                        let mut banner_border = theme.accent;
                                                        banner_border.alpha = if theme.is_dark_mode { 0.42 } else { 0.35 };
                                                        el.child(
                                                            div()
                                                                .mt(px(4.0))
                                                                .w_full()
                                                                .px(px(10.0))
                                                                .py(px(8.0))
                                                                .rounded(px(6.0))
                                                                .bg(banner_bg)
                                                                .border_1()
                                                                .border_color(banner_border)
                                                                .flex()
                                                                .items_center()
                                                                .gap(px(8.0))
                                                                .child(
                                                                    div()
                                                                        .w(px(7.0))
                                                                        .h(px(7.0))
                                                                        .rounded_full()
                                                                        .flex_none()
                                                                        .bg(theme.accent),
                                                                )
                                                                .child(
                                                                    div()
                                                                        .flex_1()
                                                                        .min_w_0()
                                                                        .text_size(px(12.0))
                                                                        .text_color(theme.text_primary)
                                                                        .whitespace_normal()
                                                                        .child(notice),
                                                                ),
                                                        )
                                                    },
                                                )
                                                .when(self.settings_updates_externally_disabled, |el| {
                                                    el.child(meta_label(tr("settings.auto_updates_disabled")).w_full().whitespace_normal())
                                                })
                                                .when(self.update_settings_error, |el| {
                                                    el.child(meta_label(tr("settings.auto_updates_error")).w_full().whitespace_normal())
                                                }),
                                        )
                                        .child(divider(&theme))
                                    })
                                    // Default sort mode.
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap(px(8.0))
                                            .child(section_label(tr("settings.sort")))
                                            .child(self.render_combo(
                                                "sort-settings",
                                                sort_index,
                                                &sort_options,
                                                None,
                                                cx,
                                                |this, index, _w, _cx| {
                                                    let mode = if index == 1 {
                                                        "Last Opened"
                                                    } else {
                                                        "Name"
                                                    };
                                                    this.backend.set_sort_mode(mode);
                                                },
                                            )),
                                    )
                                    .child(divider(&theme))
                                    // Activity log level.
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap(px(8.0))
                                            .child(section_label(tr("settings.log_level")))
                                            .child(meta_label(
                                                tr("settings.log_detail"),
                                            ))
                                            .child(self.render_combo(
                                                "log-level",
                                                log_index,
                                                &log_options,
                                                None,
                                                cx,
                                                |this, index, _w, _cx| {
                                                    let level =
                                                        if index == 1 { "Debug" } else { "Info" };
                                                    this.backend.set_log_level(level);
                                                },
                                            ))
                                            // The activity log itself lives here now
                                            // (the main view's bottom panel shows
                                            // project details instead).
                                            .child(
                                                div()
                                                    .h(px(180.0))
                                                    .w_full()
                                                    .rounded(px(6.0))
                                                    .bg(theme.vm_input_surface)
                                                    .border_1()
                                                    .border_color(theme.vm_border)
                                                    .p(px(8.0))
                                                    .child(self.render_activity_log(cx)),
                                            ),
                                    )
                                    .child(divider(&theme))
                                    // Snapshot retention.
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap(px(8.0))
                                            .child(section_label(tr("settings.retention")))
                                            .child(meta_label(
                                                tr("settings.retention_detail"),
                                            ))
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(12.0))
                                                    .child(themed_spinbox(
                                                        "retention",
                                                        SpinboxSettings {
                                                            value: retention,
                                                            min: 1,
                                                            max: 50,
                                                            enabled: true,
                                                        },
                                                        &retention_edit,
                                                        &theme,
                                                        cx,
                                                        |this, value, _w, cx| {
                                                            this.backend
                                                                .set_snapshot_retention(value);
                                                            cx.notify();
                                                        },
                                                    ))
                                                    .child(meta_label(tr("settings.recent_versions"))),
                                            ),
                                    )
                                    .child(divider(&theme))
                                    // Save notifications.
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(12.0))
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .flex()
                                                    .flex_col()
                                                    .gap(px(4.0))
                                                    .child(section_label(tr("settings.notifications")))
                                                    .child(meta_label(
                                                        tr("settings.notifications_detail"),
                                                    )),
                                            )
                                            .child(themed_switch(
                                                "notifications-switch",
                                                notifications,
                                                true,
                                                &theme,
                                                self,
                                                cx,
                                                |this, checked, _w, cx| {
                                                    this.backend
                                                        .set_notifications_enabled(checked);
                                                    cx.notify();
                                                },
                                            )),
                                    )
                                    .child(divider(&theme))
                                    .child(div().flex().items_center().gap(px(12.0))
                                        .child(div().flex_1().child(section_label(tr("settings.tab_close_buttons"))))
                                        .child(themed_switch("tab-close-buttons", self.backend.show_tab_close_buttons(), true, &theme, self, cx,
                                            |this, checked, _window, cx| {
                                                this.backend.set_show_tab_close_buttons(checked);
                                                cx.notify();
                                            })))
                                    .child(divider(&theme))
                                    // Appearance.
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap(px(8.0))
                                            .child(section_label(tr("settings.appearance")))
                                            .child(self.render_combo(
                                                "color-scheme",
                                                scheme_index,
                                                &scheme_options,
                                                None,
                                                cx,
                                                |this, index, _w, cx| {
                                                    let mode = match index {
                                                        1 => "Light",
                                                        2 => "Dark",
                                                        _ => "System",
                                                    };
                                                    this.backend.set_color_scheme_mode(mode);
                                                    this.color_scheme =
                                                        this.backend.color_scheme_mode();
                                                    this.recompute_theme(cx);
                                                },
                                            )),
                                    )
                                    .child(divider(&theme))
                                    // Theme hue.
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap(px(8.0))
                                            .child(section_label(tr("settings.hue")))
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(12.0))
                                                    .child(self.render_hue_slider(cx))
                                                    .child(
                                                        div()
                                                            .w(px(42.0))
                                                            .flex_none()
                                                            .text_size(px(12.0))
                                                            .text_color(theme.vm_text_meta)
                                                            .text_right()
                                                            .child(SharedString::from(format!(
                                                                "{}",
                                                                hue_value.round() as i64
                                                            ))),
                                                    ),
                                            )
                                            .child(section_label(tr("settings.saturation")))
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(12.0))
                                                    .child(self.render_saturation_slider(cx))
                                                    .child(
                                                        div()
                                                            .w(px(42.0))
                                                            .flex_none()
                                                            .text_size(px(12.0))
                                                            .text_color(theme.vm_text_meta)
                                                            .text_right()
                                                            .child(SharedString::from(format!(
                                                                "{saturation_percent}%"
                                                            ))),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .h(px(22.0))
                                                    .w_full()
                                                    .rounded(px(6.0))
                                                    .bg(theme.accent)
                                                    .opacity(if theme.is_dark_mode {
                                                        0.72
                                                    } else {
                                                        0.82
                                                    })
                                                    .border_1()
                                                    .border_color(theme.vm_border),
                                            ),
                                    )
                                    .child(divider(&theme))
                                    // Storage saver & global version pruner.
                                    .child(
                                        div()
                                            .rounded(px(10.0))
                                            .bg(theme.vm_panel)
                                            .border_1()
                                            .border_color(theme.vm_border)
                                            .p(px(10.0))
                                            .flex()
                                            .flex_col()
                                            .gap(px(8.0))
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(12.0))
                                                    .child(
                                                        div()
                                                            .flex_1()
                                                            .flex()
                                                            .flex_col()
                                                            .gap(px(4.0))
                                                            .child(section_label(tr(
                                                                "settings.storage_saver",
                                                            )))
                                                            .child(meta_label(tr(
                                                                "settings.storage_saver_detail",
                                                            ))),
                                                    )
                                                    .child(themed_switch(
                                                        "storage-saver-switch",
                                                        storage_saver_enabled,
                                                        true,
                                                        &theme,
                                                        self,
                                                        cx,
                                                        |this, checked, _w, cx| {
                                                            this.backend
                                                                .set_storage_saver_enabled(checked);
                                                            cx.notify();
                                                        },
                                                    )),
                                            )
                                            .child(divider(&theme))
                                            .child(section_label(tr("settings.global_pruner")))
                                            .child(meta_label(tr("settings.global_pruner_detail")))
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .flex_wrap()
                                                    .gap(px(10.0))
                                                    .child(themed_spinbox(
                                                        "global-pruner-keep",
                                                        SpinboxSettings {
                                                            value: global_keep,
                                                            min: 1,
                                                            max: 500,
                                                            enabled: true,
                                                        },
                                                        &global_keep_edit,
                                                        &theme,
                                                        cx,
                                                        |this, value, _w, cx| {
                                                            this.backend
                                                                .set_storage_saver_keep(value);
                                                            cx.notify();
                                                        },
                                                    ))
                                                    .child(meta_label(tr(
                                                        "settings.global_pruner_keep",
                                                    )))
                                                    .child(div().flex_1())
                                                    .child(panel_button(
                                                        "global-prune-apply",
                                                        &global_prune_label,
                                                        ButtonVariant::Danger,
                                                        global_preview.remove_versions > 0,
                                                        &theme,
                                                        cx,
                                                        |this, _w, cx| {
                                                            let keep_count = this
                                                                .backend
                                                                .storage_saver_keep()
                                                                .clamp(1, 500)
                                                                as usize;
                                                            let preview = this
                                                                .global_prune_snapshot
                                                                .preview(keep_count);
                                                            if preview.remove_versions == 0 {
                                                                return;
                                                            }
                                                            let count_s =
                                                                preview.remove_versions.to_string();
                                                            let projects_s = preview
                                                                .affected_projects
                                                                .to_string();
                                                            let keep_s = keep_count.to_string();
                                                            this.open_confirm(ConfirmState {
                                                                title: tr(
                                                                    "dialog.global_prune_title",
                                                                )
                                                                .to_string(),
                                                                message: tr_args(
                                                                    "dialog.global_prune_message",
                                                                    &[
                                                                        ("count", &count_s),
                                                                        ("projects", &projects_s),
                                                                        ("keep", &keep_s),
                                                                    ],
                                                                ),
                                                                confirm_text: tr_args(
                                                                    "pruner.apply",
                                                                    &[("count", &count_s)],
                                                                ),
                                                                danger: true,
                                                                action: ConfirmAction::GlobalPrune(
                                                                    keep_count,
                                                                ),
                                                            });
                                                            cx.notify();
                                                        },
                                                    )),
                                            )
                                            .child(meta_text(global_summary))
                                            .child(meta_text(storage_info)),
                                    )
                                    .child(divider(&theme))
                                    // Support zone.
                                    .child(
                                        div()
                                            .rounded(px(10.0))
                                            .bg(theme.vm_panel)
                                            .border_1()
                                            .border_color(theme.vm_border)
                                            .p(px(10.0))
                                            .flex()
                                            .flex_col()
                                            .gap(px(8.0))
                                            .child(section_label(tr("settings.support")))
                                            .child(meta_label(
                                                tr("settings.support_detail"),
                                            ))
                                            .child(
                                                div()
                                                    .flex()
                                                    .gap(px(10.0))
                                                    .child(div().flex_1().child(panel_button(
                                                        "export-log",
                                                        tr("settings.export_log"),
                                                        ButtonVariant::Soft,
                                                        true,
                                                        &theme,
                                                        cx,
                                                        |this, _w, cx| {
                                                            this.prompt_export_activity_log(cx);
                                                        },
                                                    )))
                                                    .child(div().flex_1().child(panel_button(
                                                        "reset-config",
                                                        tr("settings.reset"),
                                                        ButtonVariant::Danger,
                                                        true,
                                                        &theme,
                                                        cx,
                                                        |this, _w, cx| {
                                                            let message = if this.show_dev_details() {
                                                                tr("settings.reset_dev_message")
                                                            } else {
                                                                tr("settings.reset_message")
                                                            };
                                                            this.open_confirm(ConfirmState {
                                                                title: tr("settings.reset").to_string(),
                                                                message: message.to_string(),
                                                                confirm_text: tr("common.reset").to_string(),
                                                                danger: true,
                                                                action: ConfirmAction::ResetConfig,
                                                            });
                                                            cx.notify();
                                                        },
                                                    ))),
                                            ),
                                    ),
                            ),
                    )
                    .child(scrollbar(
                        "settings",
                        &self.settings_scroll.clone(),
                        ScrollAxis::Vertical,
                        self,
                        cx,
                    )),
            );

        self.popup_frame(
            "settings-popup",
            size,
            content.into_any_element(),
            self.settings_enter_at,
            self.settings_exit_at,
            cx,
        )
    }

    // ---- Projects-folder layout dialog --------------------------------------

    /// The layout question as a vampir dialog, while it is open or fading
    /// out; `None` otherwise. Picking an option only changes the selection;
    /// OK is what saves it and scans.
    fn render_layout_dialog(&self, cx: &mut Context<RootView>) -> Option<AnyElement> {
        let palette = self.theme.palette();
        let folder_path = self.layout_dialog.folder_path.clone();
        let selected = LAYOUTS
            .iter()
            .position(|layout| *layout == self.layout_dialog.selected_layout)
            .unwrap_or(0);
        let choices = layout_choices();

        // Nothing happens until OK, so the footer just says what OK will do.
        let footer_text: SharedString = if self.show_dev_details() {
            tr("layout_dialog.saved_detail").into()
        } else if self.layout_dialog.is_new_folder {
            tr("layout_dialog.new_detail").into()
        } else {
            tr("layout_dialog.change_detail").into()
        };

        let body = div()
            .flex()
            .flex_col()
            .gap(px(14.0))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(
                        div()
                            .text_size(px(12.0))
                            .line_height(px(16.0))
                            .text_color(palette.text_secondary)
                            .child(tr("layout_dialog.description")),
                    )
                    .when(!folder_path.is_empty(), |el| {
                        el.child(
                            div()
                                .w_full()
                                .text_size(px(11.0))
                                .text_color(palette.text_secondary)
                                .opacity(0.7)
                                .truncate()
                                .child(SharedString::from(folder_path)),
                        )
                    }),
            )
            .child(radio_group(
                "layout-choice",
                &choices,
                selected,
                true,
                self.widget_context(cx),
                |this, index, _window, cx| {
                    this.layout_dialog_select(LAYOUTS[index]);
                    cx.notify();
                },
            ))
            .child(
                div()
                    .text_size(px(11.5))
                    .line_height(px(15.0))
                    .text_color(palette.text_secondary)
                    .opacity(0.7)
                    .child(footer_text),
            );

        dialog(
            LAYOUT_DIALOG,
            tr("layout_dialog.title"),
            520.0,
            self.widget_context(cx),
            body,
            vec![
                DialogButton::new(
                    "layout-dialog-cancel",
                    tr("common.cancel"),
                    ButtonVariant::Soft,
                    |_this, _window, _cx| {},
                ),
                DialogButton::new(
                    "layout-dialog-ok",
                    tr("common.ok"),
                    ButtonVariant::Primary,
                    |this: &mut RootView, _window, cx| {
                        this.layout_dialog_confirm();
                        cx.notify();
                    },
                ),
            ],
            |_this, _window, _cx| {},
        )
        .map(IntoElement::into_any_element)
    }

    // ---- Confirm dialog -----------------------------------------------------

    /// The confirm as a vampir dialog, while it is open or fading out.
    fn render_confirm_dialog(&self, cx: &mut Context<RootView>) -> Option<AnyElement> {
        let confirm = self.confirm.as_ref()?;
        let title = confirm.title.clone();
        let message = confirm.message.clone();
        let confirm_text = confirm.confirm_text.clone();
        let variant = if confirm.danger {
            ButtonVariant::Danger
        } else {
            ButtonVariant::Primary
        };
        let palette = self.theme.palette();

        let body = div()
            .text_size(px(13.0))
            .line_height(px(17.5))
            .text_color(palette.text_secondary)
            .child(SharedString::from(message));

        dialog(
            CONFIRM_DIALOG,
            &title,
            460.0,
            self.widget_context(cx),
            body,
            vec![
                DialogButton::new(
                    "confirm-cancel",
                    tr("common.cancel"),
                    ButtonVariant::Soft,
                    |_this, _window, _cx| {},
                ),
                DialogButton::new(
                    "confirm-accept",
                    confirm_text,
                    variant,
                    |this: &mut RootView, _window, cx| {
                        this.run_confirm_action(cx);
                    },
                ),
            ],
            |_this, _window, _cx| {},
        )
        .map(IntoElement::into_any_element)
    }

    // ---- File dialogs --------------------------------------------------------

    pub fn prompt_for_projects_folder(&mut self, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(tr("onboarding.folder_prompt").into()),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = receiver.await
                && let Some(path) = paths.first()
            {
                let folder = path.to_string_lossy().to_string();
                this.update(cx, |root: &mut RootView, cx| {
                    // A folder set up before keeps its type in its own
                    // settings.json — add it straight away instead of
                    // asking again.
                    if musit_core::folder_settings::has_layout_setting(&folder) {
                        root.pending_select_latest = true;
                        root.backend.add_projects_folder(&folder, "");
                    } else {
                        root.open_layout_dialog_for_folder(&folder);
                    }
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }

    pub fn prompt_export_activity_log(&mut self, cx: &mut Context<Self>) {
        let folder = self.backend.default_activity_log_export_folder();
        // The backend returns a full path; the prompt wants dir + file name.
        let default_file = self.backend.default_activity_log_export_file();
        let file_name = std::path::Path::new(&default_file)
            .file_name()
            .map(|name| name.to_string_lossy().to_string())
            .unwrap_or_else(|| "Immersion Logs.log".to_string());
        let receiver = cx.prompt_for_new_path(std::path::Path::new(&folder), Some(&file_name));
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(path))) = receiver.await {
                let path_string = path.to_string_lossy().to_string();
                this.update(cx, |root: &mut RootView, cx| {
                    root.backend.export_activity_log(&path_string);
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }
}

/// Delete-version confirm content (VersionManagerWindow deleteConfirmDialog).
pub fn delete_version_confirm(version_id: &str, dev_details: bool) -> ConfirmState {
    ConfirmState {
        title: tr("dialog.delete_title").to_string(),
        message: if dev_details {
            crate::i18n::tr_args("dialog.delete_dev_message", &[("version", version_id)])
        } else {
            crate::i18n::tr_args("dialog.delete_message", &[("version", version_id)])
        },
        confirm_text: tr("common.delete").to_string(),
        danger: true,
        action: ConfirmAction::DeleteVersion(version_id.to_string()),
    }
}
