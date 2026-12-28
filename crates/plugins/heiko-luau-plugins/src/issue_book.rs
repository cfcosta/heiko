use heiko_ui_plugin::points::IssueBook;
use serde_json::Value;

/// The board and the tracker share a single Luau decoding boundary.
/// View links need their plugin and scope, and are bound by the UI.
pub(crate) fn parse(issues: &Value) -> Option<(IssueBook, Value)> {
    let mut table = issues.as_object()?.clone();
    let views = table.remove("views").unwrap_or_default();
    // An empty Luau table reads as no list.
    as_lists(
        &mut table,
        &["columns", "issues", "moves", "filters", "priorities"],
    );
    for issue in table.get_mut("issues")?.as_array_mut()? {
        as_lists(
            issue.as_object_mut()?,
            &[
                "runs",
                "waits_on",
                "blocks",
                "tags",
                "prs",
                "github_issues",
                "triage",
            ],
        );
    }
    let book: IssueBook = serde_json::from_value(Value::Object(table)).ok()?;
    Some((book, views))
}

/// Makes each of `table`'s `keys` a list: one left out, or an empty
/// table, is an empty one.
fn as_lists(table: &mut serde_json::Map<String, Value>, keys: &[&str]) {
    for key in keys {
        let value = table.entry(*key).or_insert(Value::Null);
        if value
            .as_object()
            .map_or(value.is_null(), |map| map.is_empty())
        {
            *value = Value::Array(Vec::new());
        }
    }
}
