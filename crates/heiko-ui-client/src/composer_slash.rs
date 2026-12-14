//! Bounded read model and actions for composer slash suggestions, dismissal,
//! and command consumption (issue #337).

use serde::{Deserialize, Serialize};

use crate::common::{bind_revision, impl_revision_view};

/// Maximum number of slash command items exposed in one composer snapshot.
pub const MAX_ITEMS: usize = 64;

/// Named sealed child slot for a provider-owned command popover.
pub const PROVIDER_POPOVER_SLOT: &str = "native/composer-slash-popover";

/// Luau type definitions exported by `heiko-plugin` for composer slash props.
pub const LUAU_TYPES: &str = concat!(
    "export type ComposerSlashOwner = {\n",
    "    read package: string,\n",
    "    read plugin: string?,\n",
    "}\n",
    "export type ComposerSlashItem = {\n",
    "    read name: string,\n",
    "    read hint: string,\n",
    "    read summary: string,\n",
    "    read owner: ComposerSlashOwner,\n",
    "    read popover_mount: string?,\n",
    "}\n",
    "export type ComposerSlashView = {\n",
    "    read revision: string,\n",
    "    read open: boolean,\n",
    "    read active_index: number?,\n",
    "    read items: { read [number]: ComposerSlashItem },\n",
    "    read provider_popover_mount: string?,\n",
    "}\n",
    "export type ComposerSlashAction =\n",
    "    | { read kind: \"toggle\" }\n",
    "    | { read kind: \"dismiss\" }\n",
    "    | { read kind: \"select\", read name: string }\n",
);

/// Identifies who owns a suggested slash command (built-in or plugin).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandOwner {
    pub package: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugin: Option<String>,
}

/// One slash command suggestion presented by the composer popover.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandItem {
    pub name: String,
    pub hint: String,
    pub summary: String,
    pub owner: CommandOwner,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub popover_mount: Option<String>,
}

/// Public read-only snapshot of slash suggestions and provider popover state.
#[derive(Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct View {
    pub revision: String,
    pub open: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_index: Option<usize>,
    pub items: Vec<CommandItem>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_popover_mount: Option<String>,
}

/// Typed client actions for the composer slash control and suggestion popover.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Toggle,
    Dismiss,
    Select { name: String },
}

/// A slash action bound to the exact snapshot revision that offered it.
pub type Binding = crate::RevisionBinding<Action>;

impl View {
    /// Stable UI element key for a slash command row (`slash-<name>`).
    pub fn key_for_command(name: &str) -> String {
        format!("slash-{}", name.trim_start_matches('/'))
    }

    /// Looks up a currently offered slash command by its exact canonical name.
    pub fn item(&self, name: &str) -> Option<&CommandItem> {
        self.items.iter().find(|item| item.name == name)
    }

    /// Returns the currently highlighted suggestion item, if any.
    pub fn active_item(&self) -> Option<&CommandItem> {
        if !self.open {
            return None;
        }
        let index = self.active_index.unwrap_or(0);
        self.items.get(index)
    }

    /// Binds an action only when it is currently admitted by this snapshot.
    pub fn bind(&self, action: Action) -> Option<Binding> {
        if self.revision.is_empty() {
            return None;
        }
        let allowed = match &action {
            Action::Toggle => true,
            Action::Dismiss => {
                self.open || self.provider_popover_mount.is_some()
            }
            Action::Select { name } => {
                self.open && self.items.iter().any(|item| item.name == *name)
            }
        };
        bind_revision(allowed, &self.revision, action)
    }
}

impl_revision_view!(View, Action);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_kit::{
        assert_action_deserializes,
        assert_bind_admits_and_rejects_stale,
        assert_rejects_unknown_action_field,
        assert_view_json_roundtrip,
    };

    fn sample_view(open: bool) -> View {
        View {
            revision: "rev-1".into(),
            open,
            active_index: open.then_some(0),
            items: vec![
                CommandItem {
                    name: "/goal".into(),
                    hint: "/goal --budget 2m".into(),
                    summary: "Run until verification passes".into(),
                    owner: CommandOwner {
                        package: "heiko".into(),
                        plugin: None,
                    },
                    popover_mount: None,
                },
                CommandItem {
                    name: "/deploy".into(),
                    hint: "/deploy staging".into(),
                    summary: "Deploy current branch".into(),
                    owner: CommandOwner {
                        package: "heiko-deploy".into(),
                        plugin: Some("heiko-deploy".into()),
                    },
                    popover_mount: Some(PROVIDER_POPOVER_SLOT.into()),
                },
            ],
            provider_popover_mount: None,
        }
    }

    #[test]
    fn composer_slash_binds_and_rejects_stale_closed_or_removed_commands() {
        let open_view = sample_view(true);

        assert_bind_admits_and_rejects_stale(
            &open_view,
            Action::Toggle,
            "rev-1",
        );
        assert_bind_admits_and_rejects_stale(
            &open_view,
            Action::Dismiss,
            "rev-1",
        );
        let select = assert_bind_admits_and_rejects_stale(
            &open_view,
            Action::Select {
                name: "/deploy".into(),
            },
            "rev-1",
        );
        assert_eq!(View::key_for_command("/deploy"), "slash-deploy");
        assert_eq!(
            open_view.active_item().map(|item| item.name.as_str()),
            Some("/goal")
        );

        // Unknown / removed command is rejected.
        assert!(
            open_view
                .bind(Action::Select {
                    name: "/revoked".into(),
                })
                .is_none()
        );

        // Removing a command rejects its prior select binding even on same rev.
        let mut removed = open_view.clone();
        removed.items.retain(|item| item.name != "/deploy");
        assert!(!removed.admits(&select));

        // Closed popover rejects Dismiss and Select, but admits Toggle.
        let closed = sample_view(false);
        assert!(closed.bind(Action::Toggle).is_some());
        assert!(closed.bind(Action::Dismiss).is_none());
        assert!(
            closed
                .bind(Action::Select {
                    name: "/goal".into(),
                })
                .is_none()
        );
        assert!(closed.active_item().is_none());

        // Provider-owned popover admits Dismiss even when suggestion list is closed.
        let mut with_provider = closed;
        with_provider.provider_popover_mount =
            Some(PROVIDER_POPOVER_SLOT.into());
        assert!(with_provider.bind(Action::Dismiss).is_some());
    }

    #[test]
    fn composer_slash_json_roundtrip_and_unknown_field_rejection() {
        assert_view_json_roundtrip(&sample_view(true));
        assert_action_deserializes(
            r#"{"kind":"select","name":"/goal"}"#,
            Action::Select {
                name: "/goal".into(),
            },
        );
        assert_action_deserializes(r#"{"kind":"toggle"}"#, Action::Toggle);
        assert_action_deserializes(r#"{"kind":"dismiss"}"#, Action::Dismiss);
        assert_rejects_unknown_action_field::<Action>(
            r#"{"kind":"select","name":"/goal","extra":true}"#,
        );
    }
}
