//! Independent expectations for the demo workspace. A change of selection
//! can affect only a border, while filtering changes both rows and indices.
use serde_json::{Value, json};

use super::{
    Transition,
    actions::{Outcome, check},
};

const PROJECT: &str = "heiko-agent";
const FILES: [(&str, &str, &[&str]); 4] = [
    (PROJECT, "crates/heiko-ai/src/retry.rs", &["retry-after"]),
    (
        PROJECT,
        "crates/heiko-ai/src/ws/io/driver.rs",
        &["rotation-jitter"],
    ),
    (
        PROJECT,
        "crates/heiko-ai/tests/retry_after.rs",
        &["retry-after", "mutants-triage"],
    ),
    (
        "heiko-plugins",
        "plugins/heiko-checks/init.luau",
        &["mutants-triage"],
    ),
];

fn rows<'a>(elements: &'a Value, prefix: &str) -> Vec<(&'a str, &'a str)> {
    elements
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|el| {
            Some((
                el["id"].as_str()?.strip_prefix(prefix)?,
                el["text"].as_str()?,
            ))
        })
        .collect()
}

pub(super) fn applies(id: &str) -> bool {
    id.starts_with("ws-filter-")
        || id.starts_with("ws-combined-file-")
        || id.starts_with("ws-dirty-select-")
}

impl Transition<'_> {
    pub(super) fn workspace_action(
        &self,
        id: &str,
        commands: &[&str],
        selected: &Value,
    ) -> Outcome {
        let local = self.from == "Workspace" && self.from == self.to;
        let mut expected =
            json!({"project":PROJECT,"repo":null,"run":null,"file":null});
        if let Some(index) = id.strip_prefix("ws-dirty-select-") {
            let (repo, path, _) = match index {
                "0" => FILES[0],
                "1" => FILES[3],
                _ => return Ok(None),
            };
            expected["file"] = json!([repo, path]);
            return check(
                local && commands.is_empty() && selected == &expected,
                "selection",
                &format!("dirty selection {expected}"),
            );
        }
        let mut visible = vec![0, 1, 2, 3];
        // File zero is already expanded when either combined view opens.
        let mut expanded = Some(0);
        let mut read = false;
        match id {
            "ws-filter-repo-all" | "ws-filter-run-all" => {}
            "ws-filter-repo-heiko-agent" | "ws-filter-repo-heiko-plugins" => {
                expected["repo"] =
                    json!(id.trim_start_matches("ws-filter-repo-"));
                visible.retain(|&i| expected["repo"] == FILES[i].0);
            }
            "ws-filter-run-retry-after"
            | "ws-filter-run-rotation-jitter"
            | "ws-filter-run-mutants-triage" => {
                let run = id.trim_start_matches("ws-filter-run-");
                expected["run"] = json!(run);
                visible.retain(|&i| FILES[i].2.contains(&run));
            }
            "ws-combined-file-0" => expanded = None,
            "ws-combined-file-1" | "ws-combined-file-2"
            | "ws-combined-file-3" => {
                expanded =
                    id.trim_start_matches("ws-combined-file-").parse().ok();
                read = true;
            }
            _ => return Ok(None),
        }
        let mut paths = vec![];
        let mut open = vec![];
        let mut effects = commands.is_empty();
        for (row, &i) in visible.iter().enumerate() {
            let (repo, path, _) = FILES[i];
            let title = if expected["repo"].is_null() {
                format!("{repo}/{path}")
            } else {
                path.to_owned()
            };
            if Some(i) == expanded {
                expected["file"] = json!([repo, path]);
                open.push((row.to_string(), title.clone()));
                if read {
                    let load = &self.events[0]["LoadProjectWorkspaceFileDiff"];
                    effects = commands == ["LoadProjectWorkspaceFileDiff"]
                        && load["project"] == PROJECT
                        && load["repo"] == repo
                        && load["path"] == path;
                }
            }
            paths.push((row.to_string(), title));
        }
        let matches = |prefix, want: &[(String, String)]| {
            rows(self.after, prefix)
                .into_iter()
                .eq(want.iter().map(|(n, label)| (n.as_str(), label.as_str())))
        };
        check(
            local
                && effects
                && selected == &expected
                && matches("ws-combined-file-", &paths)
                && matches("ws-combined-full-path-", &open),
            if read { "command" } else { "selection" },
            &format!(
                "selection {expected}, rows {paths:?} and matching diff reads"
            ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reject_stale_row_and_hidden_selection() {
        let route = json!("Workspace");
        let empty = json!([]);
        let rows = json!([{"id":"ws-combined-file-0","text":"plugins/heiko-checks/init.luau"}]);
        let edge = Transition {
            screen: "workspace",
            mode: "phone",
            from: &route,
            to: &route,
            before: &empty,
            after: &rows,
            events: &empty,
        };
        let id = "ws-filter-repo-heiko-plugins";
        let mut state = json!({"project":PROJECT,"repo":"heiko-plugins","run":null,"file":null});
        assert_eq!(
            edge.workspace_action(id, &[], &state),
            Ok(Some("selection"))
        );
        let missing = Transition {
            after: &empty,
            ..edge
        };
        assert!(missing.workspace_action(id, &[], &state).is_err());
        state["file"] = json!([PROJECT, FILES[0].1]);
        assert!(edge.workspace_action(id, &[], &state).is_err());
    }
}
