//! Formatting helpers shared by live and stored Codemode cards.

use heiko_ui_plugin::CallData;
use serde_json::Value;

/// `Script error:` item's message. A call that failed before the script
/// ran (a bad options line) has only its message.
pub fn failure(text: &str, failed: bool) -> Option<String> {
    if !failed {
        return None;
    }
    let Some((_, rest)) = text.split_once("\nOutput:\n") else {
        return Some(text.trim().to_owned());
    };
    let (_, error) = rest.rsplit_once("Script error:\n")?;
    // The list of calls made before it is the card's rows.
    let head = error.split("\n\n").next().unwrap_or(error);
    Some(head.trim().to_owned())
}

/// The script's source, from the call's arguments.
pub fn script(data: &CallData) -> &str {
    data.args
        .get("code")
        .and_then(Value::as_str)
        .unwrap_or_default()
}

/// The script's wall time, as the card's foot says it: `35 ms`,
/// `1.2 s`.
pub fn wall(ms: u64) -> String {
    if ms < 1000 {
        format!("{ms} ms")
    } else {
        format!("{:.1} s", ms as f64 / 1000.0)
    }
}

/// The id the script of the card `call_id` opens under: its UI state
/// key is this id's [`heiko_ui_plugin::tree::open_key`].
pub fn code_key(call_id: &str) -> String {
    format!("codemode-code-{call_id}")
}

/// The id the calls of the card `call_id` open under.
pub fn calls_key(call_id: &str) -> String {
    format!("codemode-calls-{call_id}")
}

/// The id what the script of the card `call_id` printed opens under.
pub fn printed_key(call_id: &str) -> String {
    format!("codemode-printed-{call_id}")
}

/// Its entry on the Plugins screen: the decider is optional.
pub fn description(decide: bool) -> String {
    if decide {
        "Lets agents run sandboxed scripts that compose tool calls in a \
         single step."
            .to_owned()
    } else {
        "Lets agents run sandboxed scripts that compose tool calls in a \
         single step — add a TypeSafe key in Models for in-script decisions."
            .to_owned()
    }
}
