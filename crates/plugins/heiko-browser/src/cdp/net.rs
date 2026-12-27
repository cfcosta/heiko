//! Formatter for browser resource timing entries from
//! `Performance.getEntriesByType('resource')`.

use serde_json::Value;

/// Default maximum number of resource entries included before truncation.
pub const DEFAULT_MAX_ENTRIES: usize = 200;

/// Formats `Performance.getEntriesByType('resource')` JSON into a compact,
/// human/LLM-readable list using [`DEFAULT_MAX_ENTRIES`].
pub fn format_net_entries(raw: &Value) -> String {
    format_net_entries_with_limit(raw, DEFAULT_MAX_ENTRIES)
}

/// Formats resource timing entries with an explicit entry cap.
pub fn format_net_entries_with_limit(
    raw: &Value,
    max_entries: usize,
) -> String {
    let entries = extract_entries(raw);
    if entries.is_empty() {
        return "(no network entries)".to_string();
    }

    let total = entries.len();
    let mut lines = Vec::with_capacity(total.min(max_entries) + 1);

    for entry in entries.iter().take(max_entries) {
        lines.push(format_entry(entry));
    }

    if total > max_entries {
        lines.push(format!(
            "... (truncated after {max_entries} entries; {total} total)"
        ));
    }

    lines.join("\n")
}

fn extract_entries(raw: &Value) -> &[Value] {
    if let Some(arr) = raw.as_array() {
        return arr;
    }
    if let Some(arr) = raw.get("entries").and_then(Value::as_array) {
        return arr;
    }
    if let Some(arr) = raw
        .get("result")
        .and_then(|r| r.get("value"))
        .and_then(Value::as_array)
    {
        return arr;
    }
    &[]
}

fn format_entry(entry: &Value) -> String {
    let initiator = entry
        .get("initiatorType")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or("other");

    let status = entry
        .get("responseStatus")
        .and_then(Value::as_u64)
        .filter(|&code| code > 0);

    let duration_ms = entry.get("duration").and_then(Value::as_f64);
    let transfer_size = entry.get("transferSize").and_then(Value::as_u64);
    let encoded_size = entry.get("encodedBodySize").and_then(Value::as_u64);
    let decoded_size = entry.get("decodedBodySize").and_then(Value::as_u64);

    let cached = transfer_size == Some(0) && decoded_size.unwrap_or(0) > 0;
    let display_bytes = transfer_size
        .filter(|&b| b > 0)
        .or_else(|| encoded_size.filter(|&b| b > 0))
        .or(decoded_size)
        .or(transfer_size);

    let url = entry
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or("<unknown>");

    let mut parts = vec![format!("[{initiator}]")];
    if let Some(code) = status {
        parts.push(code.to_string());
    }
    if let Some(ms) = duration_ms {
        parts.push(format_duration(ms));
    }
    if let Some(bytes) = display_bytes {
        if cached {
            parts.push(format!("{} (cached)", format_bytes(bytes)));
        } else {
            parts.push(format_bytes(bytes));
        }
    }
    parts.push(url.to_string());

    parts.join(" ")
}

fn format_duration(ms: f64) -> String {
    if !ms.is_finite() || ms < 0.0 {
        return "0ms".to_string();
    }
    if ms >= 1000.0 {
        format!("{:.2}s", ms / 1000.0)
    } else if ms >= 10.0 {
        format!("{}ms", ms.round() as u64)
    } else {
        format!("{ms:.1}ms")
    }
}

fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    if bytes as f64 >= MB {
        format!("{:.1}MB", bytes as f64 / MB)
    } else if bytes as f64 >= KB {
        format!("{:.1}KB", bytes as f64 / KB)
    } else {
        format!("{bytes}B")
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn formats_resource_entries_with_status_duration_size_and_cache_flag() {
        let raw = json!([
            {
                "name": "https://example.com/app.js",
                "initiatorType": "script",
                "responseStatus": 200,
                "duration": 42.4,
                "transferSize": 18432,
                "decodedBodySize": 52000
            },
            {
                "name": "https://example.com/logo.png",
                "initiatorType": "img",
                "responseStatus": 200,
                "duration": 3.25,
                "transferSize": 0,
                "decodedBodySize": 2048
            },
            {
                "name": "https://example.com/api/data",
                "initiatorType": "fetch",
                "responseStatus": 500,
                "duration": 1520.0,
                "transferSize": 512
            }
        ]);

        let formatted = format_net_entries(&raw);
        let expected = [
            "[script] 200 42ms 18.0KB https://example.com/app.js",
            "[img] 200 3.2ms 2.0KB (cached) https://example.com/logo.png",
            "[fetch] 500 1.52s 512B https://example.com/api/data",
        ]
        .join("\n");
        assert_eq!(formatted, expected);
    }

    #[test]
    fn accepts_wrapped_entries_and_caps_large_lists() {
        let raw = json!({
            "result": {
                "value": [
                    { "name": "https://a.test/1", "initiatorType": "fetch", "duration": 10.0, "transferSize": 100 },
                    { "name": "https://a.test/2", "initiatorType": "fetch", "duration": 20.0, "transferSize": 200 },
                    { "name": "https://a.test/3", "initiatorType": "fetch", "duration": 30.0, "transferSize": 300 }
                ]
            }
        });

        let formatted = format_net_entries_with_limit(&raw, 2);
        let lines: Vec<&str> = formatted.lines().collect();
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0], "[fetch] 10ms 100B https://a.test/1");
        assert_eq!(lines[1], "[fetch] 20ms 200B https://a.test/2");
        assert_eq!(lines[2], "... (truncated after 2 entries; 3 total)");
    }

    #[test]
    fn empty_entries_renders_placeholder() {
        assert_eq!(format_net_entries(&json!([])), "(no network entries)");
        assert_eq!(format_net_entries(&Value::Null), "(no network entries)");
    }
}
