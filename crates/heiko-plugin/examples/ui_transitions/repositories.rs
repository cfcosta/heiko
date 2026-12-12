//! Repository rows are mutually exclusive. Moving a repository must offer
//! the other projects, even when its owner is not the active project.
use serde_json::json;

use super::{
    App,
    Transition,
    actions::{Outcome, check},
    label,
};

impl Transition<'_> {
    pub(super) fn repository_row(
        &self,
        id: &str,
        commands: &[&str],
    ) -> Outcome {
        let Some(repo) = id.strip_prefix("repo-") else {
            return Ok(None);
        };
        let owner = match repo {
            "heiko-agent" | "heiko-plugins" => "heiko-agent",
            "docbert" => "docbert",
            "homelab.nix" => "homelab",
            _ => return Ok(None),
        };
        let mut wanted = vec![];
        if self.screen != "repository-open" || repo != "heiko-plugins" {
            wanted.push(format!("repo-update-{repo}"));
            for project in ["heiko-agent", "docbert", "homelab"] {
                if project != owner {
                    wanted.push(format!("repo-move-{repo}-{project}"));
                }
            }
            wanted.push(format!("repo-remove-{repo}"));
        }
        let actions = self
            .after
            .as_array()
            .ok_or("missing rows")?
            .iter()
            .filter_map(|el| el["id"].as_str())
            .filter(|id| {
                ["repo-update-", "repo-remove-", "repo-move-"]
                    .iter()
                    .any(|prefix| id.starts_with(prefix))
            });
        check(
            self.from == "Repositories"
                && self.to == self.from
                && commands.is_empty()
                && label(self.before, id) == Some(repo)
                && actions.eq(wanted.iter().map(String::as_str)),
            "selection",
            &format!("only the applicable actions {wanted:?}"),
        )
    }

    // Open the actual headless dialog. Cancellation must restore the button
    // and must never enqueue an import.
    pub(super) fn folder_dialog(
        &self,
        app: &mut App,
        commands: &[&str],
    ) -> Outcome {
        let button =
            json!({"op":"assert_hittable","selector":"add-local-folder"});
        let pending = app.call(button.clone()).is_err();
        app.call(json!({"op":"resolve_file_dialog","path":null}))?;
        app.call(button)?;
        let events = app.call(json!({"op":"take_events"}))?;
        check(
            self.mode == "desktop"
                && self.from == "Repositories"
                && self.to == self.from
                && commands.is_empty()
                && pending
                && events == json!([])
                && app.call(json!({"op":"route"}))? == *self.from,
            "overlay",
            "a cancellable folder chooser, no import and a reusable button",
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn collapse_must_hide_all_repository_actions() {
        let page = json!("Repositories");
        let before =
            json!([{"id":"repo-heiko-plugins","text":"heiko-plugins"}]);
        let stale = json!([{"id":"repo-remove-heiko-agent"}]);
        let empty = json!([]);
        let edge = Transition {
            screen: "repository-open",
            mode: "desktop",
            from: &page,
            to: &page,
            before: &before,
            after: &stale,
            events: &empty,
        };
        assert!(edge.repository_row("repo-heiko-plugins", &[]).is_err());
        let closed = Transition {
            after: &before,
            ..edge
        };
        assert_eq!(
            closed.repository_row("repo-heiko-plugins", &[]),
            Ok(Some("selection"))
        );
    }
}
