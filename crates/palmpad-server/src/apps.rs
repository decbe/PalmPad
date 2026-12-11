//! The PC-side registry of apps offered to phones.
//!
//! Discovery is expensive enough to do once at startup and again on demand;
//! the phone only ever receives the selected subset as `{id, name}` and can
//! only activate an id that is still selected. That check is the security
//! boundary: no path, command line or desktop file content crosses the wire.

use std::sync::Arc;

use palmpad_core::AppInfo;
use palmpad_input::{AppControl, AppEntry, AppError};

use crate::settings::APP_SHORTCUT_MAX;

pub struct AppRegistry {
    control: Arc<dyn AppControl>,
    selected: Vec<String>,
    discovered: Vec<AppEntry>,
}

impl AppRegistry {
    pub fn new(control: Arc<dyn AppControl>, selected: &[String]) -> Self {
        let discovered = control.discover();
        let mut registry = Self {
            control,
            selected: sanitize_selected(selected),
            discovered,
        };
        registry.retain_known();
        registry
    }

    /// Re-scan the platform and drop selections that no longer exist.
    pub fn reload(&mut self) {
        self.discovered = self.control.discover();
        self.retain_known();
    }

    pub fn set_selected(&mut self, ids: &[String]) {
        self.selected = sanitize_selected(ids);
        self.retain_known();
    }

    pub fn selected(&self) -> Vec<AppEntry> {
        self.selected
            .iter()
            .filter_map(|id| self.discovered.iter().find(|app| &app.id == id).cloned())
            .collect()
    }

    pub fn list(&self) -> Vec<AppInfo> {
        self.selected()
            .into_iter()
            .map(|app| AppInfo {
                id: app.id,
                name: app.name,
                icon: app.icon,
            })
            .collect()
    }

    /// Every discovered app, for the PC's picker.
    pub fn discovered(&self) -> Vec<AppEntry> {
        self.discovered.clone()
    }

    /// Activate one of the selected apps. An id the user did not select is
    /// treated as unknown, so a stale phone cannot launch anything else.
    pub fn activate(&self, id: &str) -> Result<(), AppError> {
        if !self.selected.iter().any(|selected| selected == id) {
            return Err(AppError::NotFound(id.to_owned()));
        }
        self.control.activate(id)
    }

    fn retain_known(&mut self) {
        self.selected
            .retain(|id| self.discovered.iter().any(|app| &app.id == id));
    }
}

/// Trim, drop empty/oversized ids, de-duplicate and cap the list. Path
/// separators are rejected because ids are opaque desktop-file names.
pub fn sanitize_selected(ids: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for id in ids {
        let id = id.trim();
        if id.is_empty() || id.chars().count() > 128 {
            continue;
        }
        if id.contains('/') || id.contains('\\') || id.contains("..") {
            continue;
        }
        if out.iter().any(|existing| existing == id) {
            continue;
        }
        out.push(id.to_owned());
        if out.len() >= APP_SHORTCUT_MAX {
            break;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    struct FakeApps {
        apps: Vec<AppEntry>,
        activated: Mutex<Vec<String>>,
    }

    impl AppControl for FakeApps {
        fn discover(&self) -> Vec<AppEntry> {
            self.apps.clone()
        }

        fn activate(&self, id: &str) -> Result<(), AppError> {
            if self.apps.iter().any(|app| app.id == id) {
                self.activated.lock().unwrap().push(id.to_owned());
                Ok(())
            } else {
                Err(AppError::NotFound(id.to_owned()))
            }
        }
    }

    fn fake() -> (Arc<FakeApps>, AppRegistry) {
        let control = Arc::new(FakeApps {
            apps: vec![
                AppEntry {
                    id: "editor".into(),
                    name: "Editor".into(),
                    icon: None,
                },
                AppEntry {
                    id: "browser".into(),
                    name: "Browser".into(),
                    icon: Some("data:image/png;base64,AAAA".into()),
                },
            ],
            activated: Mutex::new(Vec::new()),
        });
        let registry = AppRegistry::new(control.clone(), &["browser".into()]);
        (control, registry)
    }

    #[test]
    fn only_selected_apps_are_listed_and_activatable() {
        let (control, registry) = fake();
        assert_eq!(registry.list().len(), 1);
        assert_eq!(registry.list()[0].id, "browser");
        assert_eq!(
            registry.list()[0].icon.as_deref(),
            Some("data:image/png;base64,AAAA")
        );
        assert!(registry.activate("browser").is_ok());
        assert!(registry.activate("editor").is_err());
        assert_eq!(*control.activated.lock().unwrap(), vec!["browser"]);
    }

    #[test]
    fn selection_is_sanitized_and_limited() {
        let ids: Vec<String> = (0..20).map(|index| format!("app{index}")).collect();
        assert_eq!(sanitize_selected(&ids).len(), APP_SHORTCUT_MAX);
        assert!(sanitize_selected(&["".into(), "  ".into(), "../evil".into()]).is_empty());
        assert_eq!(
            sanitize_selected(&["a".into(), "a".into()]),
            vec!["a".to_owned()]
        );
    }

    #[test]
    fn a_reload_drops_selections_that_disappeared() {
        let control = Arc::new(FakeApps {
            apps: vec![AppEntry {
                id: "one".into(),
                name: "One".into(),
                icon: None,
            }],
            activated: Mutex::new(Vec::new()),
        });
        let mut registry = AppRegistry::new(control, &["one".into(), "gone".into()]);
        assert_eq!(registry.list().len(), 1);
        registry.reload();
        assert_eq!(registry.list()[0].id, "one");
    }
}
