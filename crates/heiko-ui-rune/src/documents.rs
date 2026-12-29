//! Only a local request can open a save picker. Await the user's
//! destination before writing any bytes, on desktop or phone.

use heiko_ui_plugin::client_surface::{
    ActionResult,
    SaveDocument,
    submission::Resolution,
};

use crate::RuneShellState;

#[derive(Clone, Default)]
pub(crate) enum Documents {
    #[default]
    Idle,
    Pending(SaveDocument),
    Choosing,
}

impl Documents {
    pub(crate) fn queue(
        &mut self,
        document: SaveDocument,
    ) -> Result<(), &'static str> {
        if !matches!(self, Self::Idle) {
            return Err("Finish saving the other file first.");
        }
        *self = Self::Pending(document);
        Ok(())
    }
}

impl RuneShellState {
    pub fn poll_documents(&mut self, tx: &mut rune::Tx) -> bool {
        self.present_document(tx, |file, text| {
            file.write_bytes(text.as_bytes())
        })
    }

    pub(crate) fn present_document(
        &mut self,
        tx: &mut rune::Tx,
        save: impl FnOnce(rune::FileHandle, String) -> std::io::Result<()> + 'static,
    ) -> bool {
        let prior = std::mem::replace(&mut self.documents, Documents::Choosing);
        let Documents::Pending(document) = prior else {
            self.documents = prior;
            return false;
        };
        let options = rune::FileDialogOptions {
            title: "Save a copy".into(),
            file_name: Some(document.file_name),
            add_to_recent: false,
            ..Default::default()
        };
        tx.pick_save_file(options, move |state: &mut Self, answer, _| {
            let error = match answer {
                Ok(Some(file)) => save(file, document.contents)
                    .err()
                    .map(|e| format!("Could not save the file. {e}")),
                Ok(None) => None,
                Err(e) => Some(format!("Could not choose a destination. {e}")),
            };
            state.documents = Documents::Idle;
            let done = ActionResult {
                plugin: document.plugin,
                request: document.request,
                outcome: error
                    .as_deref()
                    .map_or(Resolution::Applied, Resolution::Rejected),
            };
            heiko_ui_state::plugins::registry()
                .notify_plugin_action_finished(&done, state);
        });
        true
    }
}

#[cfg(test)]
mod tests {
    use heiko_ui_plugin::client_surface::OperationId;

    use super::*;
    use crate::shell::view;

    #[test]
    fn only_the_chosen_destination_receives_the_requested_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("chosen.csv");
        let mut window = rune::Runtime::new(
            RuneShellState::sample(),
            view,
            (1280.0, 800.0),
            rune::Env::new(true, 1.0),
        );
        heiko_ui_kit_rune::assets::register_fonts(&mut window);
        let document = SaveDocument {
            plugin: "example",
            request: OperationId::new(),
            file_name: "suggested.csv".into(),
            contents: "Company\r\nCafé\r\n".into(),
        };
        window.state.documents.queue(document.clone()).unwrap();
        assert!(window.update_if(RuneShellState::poll_documents));
        assert!(window.state.documents.queue(document.clone()).is_err());
        window.resolve_file_dialog(None).unwrap();
        window.frame(0.0);
        assert!(!file.exists());
        window.state.documents.queue(document.clone()).unwrap();
        assert!(window.update_if(RuneShellState::poll_documents));
        window.resolve_file_dialog(Some(file.clone())).unwrap();
        window.frame(0.0);
        assert_eq!(std::fs::read_to_string(file).unwrap(), document.contents);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }
}
