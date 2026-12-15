//! Values shared by UI clients, independent of their renderer and runtime.

use std::fmt;
pub mod activation;
pub mod active_work;
pub mod agent_form;
pub mod agent_keys;
pub mod agent_panel;
pub mod agent_settings;
pub mod agent_wakes;
pub mod agents_notices;
pub mod agents_overview;
pub mod beads_page;
pub mod binding;
pub mod bundle;
pub mod chatgpt_account;
pub mod codemode_card;
pub mod common;
pub mod compare_forks;
pub mod composer;
pub mod composer_context;
pub mod composer_media;
pub mod composer_model;
pub mod composer_slash;
pub mod composer_submit;
pub mod contract;
pub mod decide_settings;
pub mod diagnostic;
pub mod direnv_contributions;
pub mod direnv_settings;
pub mod google_account;
pub mod graph;
pub mod history;
pub mod imports;
pub mod inbox_list;
pub mod inbox_preview;
pub mod inspector;
pub mod issue_detail;
pub mod issue_form;
pub mod issue_triage;
pub mod issues_board;
pub mod luau_sdk;
pub mod mcp_actions;
pub mod mcp_contributions;
pub mod mcp_editor;
pub mod mcp_summary;
pub mod models_page;
pub mod new_run;
pub mod oauth_account;
pub mod openrouter_account;
pub mod operation;
pub mod outputs_destination;
pub mod outputs_read;
pub mod pair_flow;
pub mod phone_navigation;
pub mod phones_management;
pub mod plan;
pub mod plan_screen;
pub mod plugin_chats;
pub mod plugin_details;
pub mod plugin_directory;
pub mod points;
pub mod project_picker;
pub mod read;
pub mod release;
pub mod remote;
pub mod repository_add;
pub mod repository_rows;
pub mod resolve;
pub mod review_draft;
pub mod review_merge;
pub mod review_open;
pub mod review_status;
pub mod route;
pub mod run_fork;
pub mod run_header;
pub mod run_steer;
pub mod search;
pub mod secret_entry;
pub mod setup;
pub mod setup_ready;
pub mod setup_repos;
pub mod sidebar;
pub mod slice;
#[cfg(test)]
pub(crate) mod test_kit;
pub mod tool_artifacts;
pub mod tool_output;
pub mod transcript_page;
pub mod transcript_text;
pub mod transcript_tools;
pub mod type_names;
pub mod vcs_cards;
pub mod vcs_landed;
pub mod workspace_conflicts;
pub mod workspace_diff;
pub mod workspace_discard;
pub mod workspace_extract;
pub mod workspace_filter;
pub mod workspace_move;
pub mod workspace_rail;
pub mod workspace_terminal;

use serde::{Deserialize, Serialize, de::DeserializeOwned};

/// Required client API version. Unknown versions are rejected on input.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "u32", into = "u32")]
pub enum ApiVersion {
    V1,
}

impl TryFrom<u32> for ApiVersion {
    type Error = String;

    fn try_from(value: u32) -> Result<Self, Self::Error> {
        match value {
            1 => Ok(Self::V1),
            _ => Err(format!("unsupported client API version {value}")),
        }
    }
}

impl From<ApiVersion> for u32 {
    fn from(_: ApiVersion) -> Self {
        1
    }
}

macro_rules! string_identifier {
    ($name:ident) => {
        #[derive(
            Debug,
            Clone,
            PartialEq,
            Eq,
            PartialOrd,
            Ord,
            Hash,
            Serialize,
            Deserialize,
        )]
        #[serde(transparent)]
        pub struct $name(String);

        impl $name {
            pub fn new(value: impl Into<String>) -> Self {
                Self(value.into())
            }

            pub fn as_str(&self) -> &str {
                &self.0
            }
        }
    };
}

string_identifier!(PackageId);
string_identifier!(ContributionId);
string_identifier!(RecordId);
string_identifier!(Revision);

/// A contribution's name within a package and the API it requires.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClientContribution {
    pub api: ApiVersion,
    pub package: PackageId,
    pub contribution: ContributionId,
}

/// A client action bound to the exact snapshot revision that offered it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RevisionBinding<A> {
    pub action: A,
    pub revision: String,
}

impl<A> RevisionBinding<A> {
    pub fn new(revision: impl Into<String>, action: A) -> Self {
        Self {
            action,
            revision: revision.into(),
        }
    }
}

/// A client action bound to both a run identifier and snapshot revision.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunBinding<A> {
    pub run: String,
    pub revision: String,
    pub action: A,
}

impl<A> RunBinding<A> {
    pub fn new(
        run: impl Into<String>,
        revision: impl Into<String>,
        action: A,
    ) -> Self {
        Self {
            run: run.into(),
            revision: revision.into(),
            action,
        }
    }
}

/// A client action bound to a form instance identifier and snapshot revision.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstanceBinding<A> {
    pub instance: String,
    pub revision: String,
    pub action: A,
}

impl<A> InstanceBinding<A> {
    pub fn new(
        instance: impl Into<String>,
        revision: impl Into<String>,
        action: A,
    ) -> Self {
        Self {
            instance: instance.into(),
            revision: revision.into(),
            action,
        }
    }
}

/// The exact reference for a row, including the revision the client saw.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecordRef {
    pub id: RecordId,
    pub revision: Revision,
}

/// A malformed client value, with the path of the first invalid field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContractError {
    pub path: String,
    pub message: String,
}

impl fmt::Display for ContractError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.path, self.message)
    }
}

impl std::error::Error for ContractError {}

/// Decodes a client value and preserves the failing field's path.
pub fn decode_json<T: DeserializeOwned>(
    input: &str,
) -> Result<T, ContractError> {
    let mut decoder = serde_json::Deserializer::from_str(input);
    let value =
        serde_path_to_error::deserialize(&mut decoder).map_err(|error| {
            ContractError {
                path: error.path().to_string(),
                message: error.inner().to_string(),
            }
        })?;
    decoder.end().map_err(|error| ContractError {
        path: ".".to_owned(),
        message: error.to_string(),
    })?;
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Serialize, Deserialize)]
    struct Selection {
        target: RecordRef,
    }

    #[test]
    fn client_api_version_rejects_unknown_versions_and_numeric_identifiers() {
        let valid =
            r#"{"api":1,"package":"checklist","contribution":"overview"}"#;
        let contribution = decode_json::<ClientContribution>(valid).unwrap();
        assert_eq!(serde_json::to_string(&contribution).unwrap(), valid);
        let newer = valid.replace(r#""api":1"#, r#""api":2"#);
        let error = decode_json::<ClientContribution>(&newer).unwrap_err();
        assert_eq!(error.path, "api");
        assert!(error.message.contains("unsupported client API version 2"));

        for (input, field) in [
            (
                r#"{"target":{"id":9007199254740993,"revision":"007"}}"#,
                "target.id",
            ),
            (
                r#"{"target":{"id":"007","revision":{"invalid":true}}}"#,
                "target.revision",
            ),
        ] {
            let result = decode_json::<Selection>(input);
            assert_eq!(result.err().unwrap().path, field);
        }
        for (id, version) in [("9007199254740993", "007"), ("café/🏔", "零")]
        {
            assert_exact_strings(id, version);
        }
    }

    fn assert_exact_strings(id: &str, revision: &str) {
        let record = RecordRef {
            id: RecordId::new(id),
            revision: Revision::new(revision),
        };
        let once =
            decode_json::<RecordRef>(&serde_json::to_string(&record).unwrap())
                .unwrap();
        let twice =
            decode_json::<RecordRef>(&serde_json::to_string(&once).unwrap())
                .unwrap();
        assert_eq!(twice.id.as_str(), id);
        assert_eq!(twice.revision.as_str(), revision);
    }

    #[hegel::test(test_cases = 100)]
    fn client_api_version_preserves_generated_exact_ids(tc: hegel::TestCase) {
        let id = tc.draw(hegel::generators::text().max_size(60));
        let revision = tc.draw(hegel::generators::text().max_size(60));
        assert_exact_strings(&id, &revision);
    }

    #[test]
    fn client_api_version_dependency_boundary() {
        let output = std::process::Command::new(env!("CARGO"))
            .args([
                "tree",
                "--offline",
                "--locked",
                "-p",
                "heiko-ui-client",
                "-e",
                "normal",
                "--prefix",
                "none",
                "--format",
                "{p}",
            ])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        for line in String::from_utf8(output.stdout).unwrap().lines() {
            let name = line.split_whitespace().next().unwrap();
            assert!(
                name == "heiko-ui-client" || !name.starts_with("heiko-"),
                "{line}"
            );
            assert!(
                !matches!(name, "mlua" | "mlua-sys" | "rune" | "rune-core"),
                "{line}"
            );
        }
    }
}
