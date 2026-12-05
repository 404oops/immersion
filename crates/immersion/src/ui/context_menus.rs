use crate::app::{ConfirmAction, ConfirmState, RootView};
use crate::i18n::{tr, tr_args};
use gpui::{AnyElement, Context, MouseDownEvent, Pixels, Point, Window, prelude::*};
use vampir::{MenuItem, context_menu};

#[derive(Clone, Debug)]
pub(crate) enum Target {
    Folder(String),
    Project {
        path: String,
        file: String,
    },
    Version {
        path: String,
        file: String,
        id: String,
    },
}

#[derive(Clone, Copy)]
enum Action {
    Open,
    Reveal,
    ManageVersions,
    Delete,
    Rename,
}

impl RootView {
    pub(crate) fn show_context_menu(
        &mut self,
        target: Target,
        at: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        self.context_target = Some(target);
        self.controls.open_menu("item-actions", at, "");
        cx.notify();
    }

    pub(crate) fn version_context_menu(
        &mut self,
        id: &str,
        event: &MouseDownEvent,
        cx: &mut Context<Self>,
    ) {
        let Some(project) = self
            .backend
            .projects()
            .get(self.backend.selected_project_index() as usize)
        else {
            return;
        };
        let target = Target::Version {
            path: self
                .backend
                .project_root_path(self.backend.selected_project_index())
                .unwrap_or_default()
                .to_string(),
            file: project.file.clone(),
            id: id.into(),
        };
        self.show_context_menu(target, event.position, cx);
        cx.stop_propagation();
    }

    pub(crate) fn render_context_menu(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let target = self.context_target.clone()?;
        let items = match &target {
            Target::Folder(_) => vec![
                MenuItem::action(Action::Rename, tr("context.change_name")),
                MenuItem::action(Action::Reveal, tr("context.open_folder")),
                MenuItem::separator(),
                MenuItem::action(Action::Delete, tr("common.delete")).danger(),
            ],
            Target::Project { .. } => vec![
                MenuItem::action(Action::Open, tr("context.open_project")),
                MenuItem::action(Action::Reveal, tr("context.open_folder")),
                MenuItem::action(Action::ManageVersions, tr("context.manage_versions")),
                MenuItem::separator(),
                MenuItem::action(Action::Delete, tr("context.delete_project")).danger(),
            ],
            Target::Version { .. } => vec![
                MenuItem::action(Action::Open, tr("versions.open")),
                MenuItem::action(Action::Reveal, tr("context.open_folder")),
                MenuItem::action(Action::ManageVersions, tr("context.manage_versions")),
                MenuItem::separator(),
                MenuItem::action(Action::Delete, tr("context.delete_version")).danger(),
            ],
        };
        context_menu(
            "item-actions",
            &items,
            self.theme.palette(),
            self,
            cx,
            move |this, action, window, cx| this.run_context_action(&target, action, window, cx),
        )
        .map(IntoElement::into_any_element)
    }

    fn run_context_action(
        &mut self,
        target: &Target,
        action: Action,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match target {
            Target::Folder(path) => {
                let folders = self.backend.folder_tabs();
                let Some(index) = folders.iter().position(|f| &f.path == path) else {
                    return;
                };
                let folder = &folders[index];
                match action {
                    Action::Rename => {
                        self.renaming_tab = Some(index as i32);
                        self.tab_name_input
                            .update(cx, |input, cx| input.set_text(&folder.name, cx));
                        window.focus(&self.tab_name_input.read(cx).focus_handle.clone(), cx);
                    }
                    Action::Reveal => cx.open_with_system(std::path::Path::new(path)),
                    Action::Delete => self.open_confirm(ConfirmState {
                        title: tr("main.remove_title").into(),
                        message: tr_args("main.remove_message", &[("folder", &folder.name)]),
                        confirm_text: tr("common.remove").into(),
                        danger: true,
                        action: ConfirmAction::RemoveFolder(index as i32),
                    }),
                    Action::Open | Action::ManageVersions => {}
                }
            }
            Target::Project { path, file } | Target::Version { path, file, .. } => {
                let Some(index) =
                    self.backend
                        .projects()
                        .iter()
                        .enumerate()
                        .find_map(|(index, p)| {
                            (self.backend.project_root_path(index as i32) == Some(path.as_str())
                                && &p.file == file)
                                .then_some(index)
                        })
                else {
                    return;
                };
                self.select_project(index as i32, cx);
                match (action, target) {
                    (Action::Reveal, _) => cx.open_with_system(std::path::Path::new(path)),
                    (Action::ManageVersions, _) => self.open_pruner(window, cx),
                    (Action::Open, Target::Project { .. }) => {
                        self.backend.open_project(index as i32)
                    }
                    (Action::Open, Target::Version { id, .. }) => {
                        self.pending_select_latest = true;
                        self.backend.restore_version_by_id(id);
                        self.pump(cx);
                    }
                    (Action::Delete, Target::Version { id, .. }) => self.open_confirm(
                        crate::ui::modals::delete_version_confirm(id, self.show_dev_details()),
                    ),
                    (Action::Delete, Target::Project { .. }) => {
                        let root = self.backend.projects_folder_path();
                        let paths = match project_trash_paths(
                            path,
                            file,
                            root,
                            self.backend.projects_folder_layout(),
                        ) {
                            Ok(paths) => paths,
                            Err(error) => {
                                self.open_confirm(ConfirmState {
                                    title: tr("context.trash_failed").into(),
                                    message: error.to_string(),
                                    confirm_text: tr("common.close").into(),
                                    danger: false,
                                    action: ConfirmAction::Noop,
                                });
                                cx.notify();
                                return;
                            }
                        };
                        self.open_confirm(ConfirmState {
                            title: tr("context.delete_project").into(),
                            message: tr_args(
                                "context.trash_message",
                                &[("path", &paths[0].display().to_string())],
                            ),
                            confirm_text: tr("context.move_to_trash").into(),
                            danger: true,
                            action: ConfirmAction::TrashProject {
                                paths,
                                root: root.to_string(),
                                layout: self.backend.projects_folder_layout().to_string(),
                            },
                        });
                    }
                    _ => {}
                }
            }
        }
        cx.notify();
    }
}

pub(crate) fn trash_project_paths(paths: &[std::path::PathBuf]) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        use trash::macos::{DeleteMethod, TrashContextExtMacos};
        let mut context = trash::TrashContext::default();
        // Finder automation requires a separate permission and can wait for it indefinitely.
        context.set_delete_method(DeleteMethod::NsFileManager);
        context.delete_all(paths).map_err(|error| error.to_string())
    }
    #[cfg(not(target_os = "macos"))]
    trash::delete_all(paths).map_err(|error| error.to_string())
}

/// Files layout shares a directory with other projects; never trash that directory.
fn project_trash_paths(
    path: &str,
    file: &str,
    root: &str,
    layout: &str,
) -> std::io::Result<Vec<std::path::PathBuf>> {
    use std::path::{Component, Path};
    let invalid = || {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            tr("context.trash_outside_folder"),
        )
    };
    let directory = Path::new(path);
    let canonical_root = Path::new(root).canonicalize()?;
    let canonical_directory = directory.canonicalize()?;
    if !canonical_directory.starts_with(&canonical_root)
        || file.is_empty()
        || Path::new(file)
            .components()
            .any(|part| !matches!(part, Component::Normal(_)))
    {
        return Err(invalid());
    }
    let project_file = directory.join(file);
    if !project_file
        .canonicalize()?
        .starts_with(&canonical_directory)
    {
        return Err(invalid());
    }
    if layout == "Bundles" && canonical_directory != canonical_root {
        Ok(vec![directory.to_path_buf()])
    } else {
        Ok(vec![project_file])
    }
}

#[cfg(test)]
mod tests {
    use super::project_trash_paths;
    use std::fs;

    #[test]
    fn trash_plan_preserves_shared_directories_and_rejects_escaped_paths() {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path();
        fs::write(root.join("song.als"), b"song").unwrap();
        fs::write(root.join("other.als"), b"other").unwrap();
        let root_str = root.to_str().unwrap();
        for layout in ["Files", "Bundles"] {
            assert_eq!(
                project_trash_paths(root_str, "song.als", root_str, layout).unwrap(),
                vec![root.join("song.als")]
            );
        }
        let bundle = root.join("bundle");
        fs::create_dir(&bundle).unwrap();
        fs::write(bundle.join("song.als"), b"song").unwrap();
        assert_eq!(
            project_trash_paths(bundle.to_str().unwrap(), "song.als", root_str, "Bundles").unwrap(),
            vec![bundle]
        );
        assert!(project_trash_paths(root_str, "../song.als", root_str, "Files").is_err());
        assert!(project_trash_paths(root_str, "missing.als", root_str, "Files").is_err());
        assert!(project_trash_paths(root_str, root_str, root_str, "Files").is_err());
        assert!(root.join("other.als").exists());
    }

    #[cfg(unix)]
    #[test]
    fn trash_plan_rejects_symlinks_leading_outside_the_workspace() {
        let root = tempfile::tempdir().unwrap();
        let external = tempfile::tempdir().unwrap();
        fs::write(external.path().join("song.als"), b"song").unwrap();
        std::os::unix::fs::symlink(
            external.path().join("song.als"),
            root.path().join("song.als"),
        )
        .unwrap();
        assert!(
            project_trash_paths(
                root.path().to_str().unwrap(),
                "song.als",
                root.path().to_str().unwrap(),
                "Files"
            )
            .is_err()
        );
    }
}
