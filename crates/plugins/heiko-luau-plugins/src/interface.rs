//! A UI request can come from a rendered control or a host action.
//! Turn either into the same authorized instruction before recording it.

use std::collections::BTreeMap;

use heiko_agent::tool::RunId;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{Declaration, Scope, ui::PageParams};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum InterfaceAction {
    Steer(String),
    Send(String),
    Composer(String),
    Draft {
        id: String,
        text: String,
    },
    Alert {
        title: String,
        message: String,
    },
    Details,
    Pane,
    Copy {
        text: String,
        url: Option<String>,
    },
    OpenUrl(String),
    SetupDone,
    OpenRun(RunId),
    Cancel,
    Open {
        page: String,
        scope: Scope,
        params: PageParams,
    },
}

impl InterfaceAction {
    pub(crate) fn parse(
        declaration: &Declaration,
        built_in: bool,
        action: &str,
        args: &Value,
    ) -> Result<Self, String> {
        let required = |key: &str| {
            args[key]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .ok_or_else(|| format!("`heiko.{action}` needs a {key}"))
        };
        let url = || {
            let url = required("url")?;
            let host = https_host(&url).ok_or_else(|| {
                format!("`{url}` is not a valid https:// URL")
            })?;
            if !declaration
                .uses
                .network
                .iter()
                .any(|allowed| allowed.eq_ignore_ascii_case(host))
            {
                return Err(format!(
                    "this plugin does not reach `{host}`: add it to `uses.network`"
                ));
            }
            Ok(url)
        };
        let text = || args["text"].as_str().unwrap_or_default().to_owned();
        Ok(match action {
            "send" | "steer"
                if !declaration.uses.chats
                    && declaration.commands.is_empty()
                    && !declaration.listed_commands =>
            {
                return Err(format!(
                    "`heiko.{action}` requires `uses.chats` or declared commands"
                ));
            }
            "send" => Self::Send(required("text")?),
            "steer" => Self::Steer(required("text")?),
            "composer" => Self::Composer(text()),
            "draft" => Self::Draft {
                id: required("id")?,
                text: text(),
            },
            "alert" => Self::Alert {
                title: required("title")?,
                message: args["message"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned(),
            },
            "details" => Self::Details,
            "pane" => Self::Pane,
            "copy" => Self::Copy {
                text: text(),
                url: match &args["url"] {
                    Value::Null => None,
                    Value::String(s) if s.is_empty() => None,
                    _ => Some(url()?),
                },
            },
            "open_url" => Self::OpenUrl(url()?),
            "setup_done" if built_in && declaration.hooks.setup => {
                Self::SetupDone
            }
            "setup_done" => {
                return Err(
                    "`heiko.setup_done` is reserved for built-in setup plugins"
                        .into(),
                );
            }
            "open_run" => Self::OpenRun(RunId(required("run")?.into())),
            "cancel" => Self::Cancel,
            "open" => {
                #[derive(Deserialize)]
                #[serde(deny_unknown_fields)]
                struct Open {
                    page: String,
                    #[serde(default)]
                    project: Option<heiko_ui_plugin::OwnerId>,
                    #[serde(default)]
                    params: BTreeMap<String, Value>,
                }
                let Open {
                    page,
                    project,
                    params,
                } = serde_json::from_value(args.clone())
                    .map_err(|e| format!("Invalid page address: {e}"))?;
                if page.trim().is_empty() {
                    return Err("Missing page name".into());
                }
                Self::Open {
                    page,
                    scope: project.map_or(Scope::App, Scope::Owner),
                    params: params
                        .into_iter()
                        .map(|(name, value)| {
                            (
                                name,
                                match value {
                                    Value::String(s) => s,
                                    other => other.to_string(),
                                },
                            )
                        })
                        .collect::<BTreeMap<_, _>>()
                        .into(),
                }
            }
            _ => {
                return Err(format!(
                    "`heiko.{action}` is not one of heiko's actions"
                ));
            }
        })
    }
}

/// The host of an `https://` URL, rejecting userinfo (`@`), backslashes, and
/// empty or malformed hosts.
fn https_host(url: &str) -> Option<&str> {
    let rest = url.strip_prefix("https://")?;
    let authority = rest.split(['/', '?', '#']).next()?;
    if authority.is_empty()
        || authority.contains('@')
        || authority.contains('\\')
        || authority.bytes().any(|b| b.is_ascii_control() || b == b' ')
    {
        return None;
    }
    let host = if let Some(bracketed) = authority.strip_prefix('[') {
        bracketed.split(']').next()?
    } else {
        authority.split(':').next()?
    };
    (!host.is_empty()).then_some(host)
}
