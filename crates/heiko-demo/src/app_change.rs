//! A change that `frontend` proposed to the Customers app of `sales`: the
//! chart takes the place of the won share.

use heiko_ui_plugin::client_surface::OperationId;
use heiko_ui_state::update::HostUpdate;
use serde_json::{Value, json};

pub const SESSION: &str = "0199b283-f06a-722b-8c75-476700ee3002";
pub const CALL: &str = "call_propose/1";
pub const KEY: &str = "stage-chart";
pub const REVISION: &str = "5f0c2b7de1";
pub const SUMMARY: &str = "Customers shows the open value of each stage. The \
                           won share went, as the Won metric already says it.";

fn fixture() -> Value {
    serde_json::from_str(include_str!("../fixtures/customers-change.json"))
        .expect("the change is JSON")
}

/// The Customers app as its shipped example draws it.
pub fn customers_view() -> Value {
    serde_json::from_str(include_str!("../fixtures/customers-app.json"))
        .expect("the app's view is JSON")
}

/// What the host says when a person opens the change.
pub fn preview() -> Value {
    let mut change = fixture();
    let mut view = customers_view();
    let body = view["pages"][0]["body"]["children"]
        .as_array_mut()
        .expect("the page has pieces");
    for piece in body {
        if piece["piece"] == "progress" {
            *piece = change["chart"].take();
        }
    }
    json!({
        "revision": REVISION, "drawn": {"view": view},
        "tests": change["tests"], "files": change["files"],
    })
}

/// The reply to a request to read the change, or none for other requests.
pub fn reply(plugin: &str, action: &Value) -> Option<Value> {
    let asks = plugin == heiko_agents::NAME
        && action.to_string().contains("\"review\":\"read\"");
    asks.then(preview)
}

/// The updates that carry [`reply`] to the window.
pub fn answer(
    plugin: &str,
    request: OperationId,
    reply: Value,
) -> [HostUpdate; 2] {
    [
        HostUpdate::PluginReply {
            plugin: plugin.into(),
            reply,
            request: Some(request),
            setup_scope: None,
        },
        HostUpdate::PluginActionFinished(
            heiko_ui_plugin::client_surface::PluginActionFinished {
                plugin: plugin.into(),
                request,
                error: None,
            },
        ),
    ]
}

#[cfg(test)]
mod tests {
    use heiko_ui_plugin::agents::apps::{Drawn, Preview};
    use serde::Deserialize;

    #[test]
    fn the_demo_change_is_one_a_host_could_send() {
        let preview = Preview::deserialize(super::preview()).unwrap();
        assert!(matches!(preview.drawn, Drawn::View(_)));
        assert!(preview.tests.iter().all(|test| test.passed));
        assert_eq!(preview.files.len(), 2);
    }
}
