//! The interface's state for plugins, kept by the host (ADR 0045): it
//! applies each change an interface makes, saves the result beside the
//! repository list, and gives it to the interface as it attaches.

use heiko_ui_plugin::{UiEvent, UiState};

use super::*;

impl Host {
    /// Where the UI state is saved: `ui.json` beside `repositories.json`.
    fn ui_state_path(config: &HostConfig) -> PathBuf {
        config.repository_list.with_file_name("ui.json")
    }

    /// The UI state saved last, or none when absent/unreadable (backing up
    /// corrupt files to `ui.json.corrupt`).
    pub(super) async fn load_ui_state(config: &HostConfig) -> UiState {
        let path = Self::ui_state_path(config);
        match tokio::fs::read_to_string(&path).await {
            Ok(text) => match serde_json::from_str(&text) {
                Ok(state) => state,
                Err(error) => {
                    heiko_ai::files::backup_corrupt_async(&path, &error).await;
                    UiState::default()
                }
            },
            Err(_) => UiState::default(),
        }
    }

    /// The UI state as the host keeps it.
    pub fn ui_state(&self) -> UiState {
        self.ui_state.lock().expect("not poisoned").clone()
    }

    /// Applies `event` and saves the result (ADR 0028).
    pub async fn set_ui(&self, event: &UiEvent) -> anyhow::Result<()> {
        self.apply_ui(event);
        self.save_ui().await
    }

    /// Applies `event` to the UI state the host keeps, at once: events
    /// applied in the order the window made them end as the window does.
    pub fn apply_ui(&self, event: &UiEvent) {
        self.ui_state.lock().expect("not poisoned").apply(event);
        // A pick of who fills a slot holds from now on (ADR 0045).
        if event.plugin == heiko_ui_plugin::slots::PICKS {
            self.slots.lock().expect("not poisoned").pick(
                &event.key,
                event.value.as_ref().and_then(serde_json::Value::as_str),
            );
            self.catalog_changed();
        }
    }

    /// Saves the UI state as it is now.
    pub async fn save_ui(&self) -> anyhow::Result<()> {
        let path = Self::ui_state_path(&self.config);
        self.ui_saving
            .save(
                || self.ui_state(),
                async move |state| {
                    let json = serde_json::to_string(&state)?;
                    super::write_atomic(&path, json.as_bytes()).await
                },
            )
            .await
    }
}
