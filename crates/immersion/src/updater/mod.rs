//! Signed, platform-owned updates. Never stop an active monitoring session.

use std::sync::{Mutex, OnceLock};

#[cfg(target_os = "macos")]
mod macos;
#[cfg(any(target_os = "windows", test))]
mod manifest;
#[cfg(target_os = "windows")]
pub mod windows;

/// User-visible updater state surfaced in Options.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum UpdateStatus {
    /// No update is known to be available.
    #[default]
    None,
    /// A newer version was found and is downloading in the background.
    Downloading { version: Option<String> },
    /// An update has been downloaded/prepared and will install on restart.
    ReadyToInstall { version: Option<String> },
}

fn status_slot() -> &'static Mutex<UpdateStatus> {
    static STATUS: OnceLock<Mutex<UpdateStatus>> = OnceLock::new();
    STATUS.get_or_init(|| Mutex::new(UpdateStatus::None))
}

pub fn status() -> UpdateStatus {
    status_slot()
        .lock()
        .map(|guard| guard.clone())
        .unwrap_or_default()
}

pub(crate) fn set_status(next: UpdateStatus) {
    if let Ok(mut guard) = status_slot().lock() {
        apply_status_transition(&mut guard, next);
    }
}

pub(crate) fn clear_downloading() {
    if let Ok(mut guard) = status_slot().lock()
        && matches!(*guard, UpdateStatus::Downloading { .. })
    {
        *guard = UpdateStatus::None;
    }
}

fn apply_status_transition(current: &mut UpdateStatus, next: UpdateStatus) {
    // Once an update is prepared for restart, never downgrade it back to
    // Downloading or None; only replace it with another ReadyToInstall.
    if matches!(current, UpdateStatus::ReadyToInstall { .. })
        && !matches!(next, UpdateStatus::ReadyToInstall { .. })
    {
        return;
    }
    *current = next;
}

/// Also honored by developer bundles, before loading any updater framework.
pub fn disabled() -> bool {
    externally_disabled()
        || !musit_core::project_registry::ProjectRegistry
            .load_app_settings()
            .auto_updates_enabled
        || dirs::config_dir().is_some_and(|dir| dir.join("Immersion/disable-updates").exists())
}

pub fn supported() -> bool {
    cfg!(any(target_os = "windows", target_os = "macos"))
}

pub fn externally_disabled() -> bool {
    std::env::var_os("IMMERSION_DISABLE_UPDATES").is_some()
}

/// Persist before changing runtime behavior; never overwrite a malformed config.
pub fn set_enabled(enabled: bool) -> std::io::Result<()> {
    if !musit_core::project_registry::ProjectRegistry.set_auto_updates_enabled(enabled) {
        return Err(std::io::Error::other("could not save update preference"));
    }
    // Older releases use this marker; clear it when explicitly enabling updates.
    if enabled && let Some(config_dir) = dirs::config_dir() {
        match std::fs::remove_file(config_dir.join("Immersion/disable-updates")) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
    }
    #[cfg(target_os = "macos")]
    macos::settings_changed();
    #[cfg(target_os = "windows")]
    windows::settings_changed();
    Ok(())
}

pub fn start() {
    #[cfg(target_os = "macos")]
    macos::start();
    #[cfg(target_os = "windows")]
    windows::start();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ready_status_is_not_downgraded_by_later_checks() {
        let mut state = UpdateStatus::None;
        apply_status_transition(
            &mut state,
            UpdateStatus::Downloading {
                version: Some("0.3.1".into()),
            },
        );
        assert_eq!(
            state,
            UpdateStatus::Downloading {
                version: Some("0.3.1".into())
            }
        );

        apply_status_transition(
            &mut state,
            UpdateStatus::ReadyToInstall {
                version: Some("0.3.1".into()),
            },
        );
        apply_status_transition(&mut state, UpdateStatus::None);
        apply_status_transition(
            &mut state,
            UpdateStatus::Downloading {
                version: Some("0.3.2".into()),
            },
        );
        assert_eq!(
            state,
            UpdateStatus::ReadyToInstall {
                version: Some("0.3.1".into())
            }
        );
    }
}
