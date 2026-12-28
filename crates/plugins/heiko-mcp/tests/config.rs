//! The configuration's laws (`docs/reference/mcp.md`, "Tests"):
//! printing and parsing round-trips; merging is last-wins by name; names
//! that differ only in `-` and `_` clash; `${VAR}` expansion leaves text
//! without `${` unchanged; a tool's exposure follows its exact name, then
//! the first glob; a glob matches what its regular expression matches.

use std::{collections::BTreeMap, num::NonZeroU16};

use hegel::{
    TestCase,
    generators::{self as gs, Generator},
};
use heiko_mcp::config::{
    ConfigError,
    Exposure,
    HttpConfig,
    LoopbackCallback,
    McpConfig,
    OAuthConfig,
    Origin,
    SSE_REFUSED,
    ServerConfig,
    Settings,
    Sources,
    StdioConfig,
    Transport,
    expand_vars,
    glob_matches,
    merge,
};
use serde_json::json;

#[hegel::composite]
fn exposure(tc: &TestCase) -> Exposure {
    let index: usize = tc.draw(gs::integers().max_value(2_usize));
    Exposure::ALL[index]
}

#[hegel::composite]
fn pairs(tc: &TestCase) -> Vec<(String, String)> {
    let map: BTreeMap<String, String> = tc.draw(
        gs::btree_maps(gs::text().max_size(8), gs::text().max_size(12))
            .max_size(3),
    );
    map.into_iter().collect()
}

#[hegel::composite]
fn transport(tc: &TestCase) -> Transport {
    if tc.draw(gs::booleans()) {
        Transport::Stdio(StdioConfig {
            command: tc.draw(gs::from_regex("[a-z~/._-]{0,10}[a-z]")),
            args: tc.draw(gs::vecs(gs::text().max_size(10)).max_size(3)),
            env: tc.draw(pairs()),
            cwd: tc.draw(gs::optional(gs::text().max_size(10))),
        })
    } else {
        let url = tc.draw(gs::from_regex("https?://[a-z0-9.:/${}_]{1,20}"));
        let headers = tc.draw(pairs());
        let oauth = if headers
            .iter()
            .any(|(k, _)| k.eq_ignore_ascii_case("authorization"))
        {
            None
        } else {
            tc.draw(gs::optional(oauth()).print_as_debug())
        };
        Transport::Http(HttpConfig::from_parts(url, headers, oauth).unwrap())
    }
}

/// A valid `oauth` block.
#[hegel::composite]
fn oauth(tc: &TestCase) -> OAuthConfig {
    let text = |pattern: &'static str| gs::optional(gs::from_regex(pattern));
    let ne = |v: Option<String>| v.filter(|s| !s.is_empty());
    let (client_id, client_secret, client_name) = if tc.draw(gs::booleans()) {
        (
            Some(tc.draw(gs::from_regex("[a-z0-9-]{1,10}"))),
            ne(tc.draw(text("[a-z0-9${}_]{1,10}"))),
            None,
        )
    } else {
        (None, None, ne(tc.draw(text("[A-Za-z ]{1,10}"))))
    };
    let callback = match tc.draw(gs::integers::<u8>().max_value(2)) {
        0 => LoopbackCallback::default(),
        1 => LoopbackCallback::with_port(
            NonZeroU16::new(tc.draw(gs::integers().min_value(1_u16))).unwrap(),
        ),
        _ => {
            let port: u16 = tc.draw(gs::integers().min_value(1_u16));
            let host = tc.draw(gs::sampled_from(vec![
                "127.0.0.1",
                "localhost",
                "[::1]",
            ]));
            LoopbackCallback::parse(
                Some(&format!("http://{host}:{port}/cb")),
                None,
            )
            .unwrap()
        }
    };
    OAuthConfig {
        client_id,
        client_secret,
        client_name,
        callback,
        scope: ne(tc.draw(text("[a-z:]{1,6}( [a-z:]{1,6}){0,2}"))),
        auth_server_metadata_url: tc
            .draw(text("https://[a-z]{1,8}\\.dev/meta")),
    }
}

#[hegel::composite]
fn server(tc: &TestCase, name: String) -> ServerConfig {
    let rules: BTreeMap<String, usize> = tc.draw(
        gs::btree_maps(
            gs::from_regex("[a-z*_]{0,6}"),
            gs::integers().max_value(2_usize),
        )
        .max_size(3),
    );
    let timeout: f64 = tc.draw(hegel::one_of!(
        gs::just(60.0),
        gs::floats::<f64>()
            .min_value_exclusive(0.0)
            .max_value(1e9)
            .allow_nan(false)
            .allow_infinity(false)
    ));
    ServerConfig {
        name,
        transport: tc.draw_silent(transport()),
        exposure: tc.draw_silent(exposure()),
        tool_exposure: rules
            .into_iter()
            .map(|(pattern, index)| (pattern, Exposure::ALL[index]))
            .collect(),
        description: tc.draw(gs::optional(gs::text().max_size(20))),
        enabled: tc.draw(gs::booleans()),
        timeout,
    }
}

#[hegel::composite]
fn config(tc: &TestCase) -> McpConfig {
    let names: Vec<String> = tc.draw(
        gs::vecs(gs::from_regex("[A-Za-z0-9_-]{1,8}"))
            .max_size(4)
            .unique(true),
    );
    McpConfig {
        servers: names
            .into_iter()
            .map(|name| tc.draw_silent(server(name)))
            .collect(),
    }
}

/// Printing a config and parsing it gives the same servers, in order,
/// and no errors.
#[hegel::test(test_cases = 300)]
fn printing_and_parsing_round_trips(tc: TestCase) {
    let config = tc.draw(config().print_as_debug());
    let (parsed, errors) = McpConfig::parse(&config.to_json());
    assert_eq!(errors, Vec::<ConfigError>::new());
    assert_eq!(parsed, config);
}

/// Merging keeps one server per name: the last layer's entry, in the
/// place the name first appeared.
#[hegel::test(test_cases = 300)]
fn merging_is_last_wins_by_name(tc: TestCase) {
    // Names without `-` and `_`, so no two clash.
    let layer = || {
        hegel::compose!(|tc| {
            let names: Vec<String> = tc.draw(
                gs::vecs(gs::sampled_from(vec!["a", "b", "c", "d", "e"]))
                    .max_size(4)
                    .unique(true)
                    .map(|names| {
                        names.into_iter().map(str::to_owned).collect()
                    }),
            );
            McpConfig {
                servers: names
                    .into_iter()
                    .map(|name| tc.draw_silent(server(name)))
                    .collect(),
            }
        })
    };
    let user = tc.draw(layer().print_as_debug());
    let settings = tc.draw(layer().print_as_debug());
    let layers = [(Origin::User, &user), (Origin::Settings, &settings)];
    let (merged, errors) = merge(&layers);
    assert!(errors.is_empty());

    let mut order: Vec<String> = Vec::new();
    let mut last: BTreeMap<String, (Origin, ServerConfig)> = BTreeMap::new();
    for (origin, config) in layers {
        for server in &config.servers {
            if !order.contains(&server.name) {
                order.push(server.name.clone());
            }
            last.insert(server.name.clone(), (origin, server.clone()));
        }
    }
    let expected: Vec<(Origin, ServerConfig)> =
        order.iter().map(|name| last[name].clone()).collect();
    assert_eq!(merged, expected);
}

/// Of names that differ only in `-` and `_`, the first is kept and each
/// later one is reported as a clash; no two kept servers share a
/// namespace.
#[hegel::test(test_cases = 300)]
fn names_that_differ_in_dash_and_underscore_clash(tc: TestCase) {
    let names: Vec<String> = tc.draw(
        gs::vecs(gs::from_regex("[ab_-]{1,4}"))
            .min_size(1)
            .max_size(6)
            .unique(true),
    );
    let layer = McpConfig {
        servers: names
            .iter()
            .map(|name| {
                ServerConfig::new(
                    name.clone(),
                    Transport::Stdio(StdioConfig {
                        command: "x".into(),
                        ..StdioConfig::default()
                    }),
                )
            })
            .collect(),
    };
    let (merged, errors) = merge(&[(Origin::User, &layer)]);

    let mut seen: Vec<String> = Vec::new();
    let mut clashing: Vec<String> = Vec::new();
    for name in &names {
        let space = name.replace('-', "_");
        if seen.contains(&space) {
            clashing.push(name.clone());
        } else {
            seen.push(space);
        }
    }
    let kept: Vec<&str> = merged.iter().map(|(_, s)| s.name.as_str()).collect();
    let expected: Vec<&str> = names
        .iter()
        .filter(|name| !clashing.contains(name))
        .map(String::as_str)
        .collect();
    assert_eq!(kept, expected);
    let reported: Vec<String> =
        errors.iter().filter_map(|e| e.server.clone()).collect();
    assert_eq!(reported, clashing);
}

/// Text without `${` comes out of expansion unchanged, and no variable
/// is looked up.
#[hegel::test(test_cases = 500)]
fn expansion_leaves_text_without_a_reference_alone(tc: TestCase) {
    let mut text: String =
        tc.draw(gs::text().max_size(40).alphabet("ab${}_ \u{e9}"));
    while text.contains("${") {
        text = text.replace("${", "$");
    }
    let expanded = expand_vars(&text, &|name| panic!("looked up {name}"));
    assert_eq!(expanded.as_deref(), Ok(text.as_str()));
}

/// Literal pieces and `${NAME}` references expand to the pieces and the
/// values, in order.
#[hegel::test(test_cases = 300)]
fn expansion_substitutes_every_reference(tc: TestCase) {
    let pieces: Vec<(bool, String)> = tc.draw(
        gs::vecs(hegel::tuples!(
            gs::booleans(),
            gs::from_regex("[A-Z_][A-Z0-9_]{0,5}|[a-z }]{0,5}")
        ))
        .max_size(6),
    );
    let mut text = String::new();
    let mut expected = String::new();
    for (reference, piece) in &pieces {
        let is_name = piece
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_uppercase() || c == '_');
        if *reference && is_name {
            text.push_str(&format!("${{{piece}}}"));
            expected.push_str(&format!("<{piece}>"));
        } else {
            let literal = piece.replace('$', "");
            text.push_str(&literal);
            expected.push_str(&literal);
        }
    }
    let lookup = |name: &str| Some(format!("<{name}>"));
    assert_eq!(expand_vars(&text, &lookup), Ok(expected));
}

/// A glob as a regular expression: the reference for `exposure_of`.
fn glob_regex(pattern: &str) -> regex::Regex {
    let body: Vec<String> = pattern.split('*').map(regex::escape).collect();
    regex::Regex::new(&format!("^{}$", body.join(".*"))).unwrap()
}

/// A glob matches exactly the texts its regular expression does: `*` is
/// any run of characters, everything else is literal, and the match is
/// whole. Patterns and texts share a small alphabet so they often match,
/// and the oracle is `regex`, not the hand-written matcher.
#[hegel::test(test_cases = 500)]
fn a_glob_matches_what_its_regular_expression_matches(tc: TestCase) {
    let pattern: String =
        tc.draw(gs::from_regex("[ab_*]{0,6}").fullmatch(true));
    let text: String = tc.draw(gs::from_regex("[ab_]{0,8}").fullmatch(true));
    assert_eq!(
        glob_matches(&pattern, &text),
        glob_regex(&pattern).is_match(&text),
        "{pattern:?} against {text:?}"
    );
}

#[test]
fn invalid_entries_are_reported_and_skipped() {
    let (config, errors) = McpConfig::parse(
        &json!({
            "mcpServers": {
                "bad name": {"command": "x"},
                "both": {"command": "x", "url": "https://x"},
                "neither": {},
                "sse": {"type": "sse", "url": "https://x"},
                "ftp": {"url": "ftp://x"},
                "exposure": {"command": "x", "exposure": "deferred"},
                "timeout": {"command": "x", "timeout": 0},
                "args": {"command": "x", "args": [1]},
                "good": {"url": "https://x", "headers": {"A": "${T}"}}
            }
        })
        .to_string(),
    );
    assert_eq!(
        config
            .servers
            .iter()
            .map(|s| s.name.as_str())
            .collect::<Vec<_>>(),
        ["good"]
    );
    let messages: Vec<String> =
        errors.iter().map(ToString::to_string).collect();
    assert_eq!(messages.len(), 8, "{messages:#?}");
    assert!(messages.contains(&format!("server `sse`: {SSE_REFUSED}")));
}

/// The two files are read from the documented places, the settings'
/// servers go between them, and a missing file is no servers.
#[test]
fn resolve_user_file_settings_and_switches_once() {
    let user = tempfile::tempdir().unwrap();
    std::fs::write(user.path().join("mcp.json"), r#"{"mcpServers":{"a":{"command":"file"},"b":{"command":"only-file"},"c":{"command":"off","enabled":false}}}"#).unwrap();
    let settings: Settings = serde_json::from_value(json!({
        "mcpServers":{"a":{"command":"settings"}},
        "disabledServers":["b"]
    }))
    .unwrap();
    let sources = Sources::resolve(
        heiko_mcp::config::Read::user(Some(user.path())),
        &settings,
        &[],
    );
    assert!(sources.errors.is_empty());
    assert_eq!(sources.servers.len(), 3);
    let server = |name: &str| {
        sources
            .servers
            .iter()
            .find(|(_, s)| s.name == name)
            .unwrap()
    };
    assert_eq!(server("a").0, Origin::Settings);
    assert_eq!(server("a").1.to_entry().unwrap()["command"], "settings");
    assert!(server("a").1.enabled);
    assert_eq!(server("b").0, Origin::User);
    assert!(!server("b").1.enabled);
    assert_eq!(sources.off["b"], heiko_mcp::config::Off::Everywhere);
    assert!(!server("c").1.enabled);
    assert_eq!(sources.off["c"], heiko_mcp::config::Off::Entry);
}

/// JSON boundary validation for `oauth` blocks: invalid wire shapes are
/// rejected at parse time, empty strings / nulls normalize to absent,
/// loopback URLs (including port 80 and `[::1]`) resolve their port, and
/// `client_secret` is redacted in `Debug`.
#[test]
fn oauth_json_boundary_validation_and_redaction() {
    let bad_entries = [
        (
            json!({ "url": "https://mcp.dev/mcp", "headers": { "Authorization": "Bearer x" }, "oauth": {} }),
            "`Authorization`",
        ),
        (
            json!({ "url": "https://mcp.dev/mcp", "oauth": { "clientSecret": "x" } }),
            "needs `oauth.clientId`",
        ),
        (
            json!({ "url": "https://mcp.dev/mcp", "oauth": { "callbackUrl": "http://example.com:9/cb" } }),
            "loopback host",
        ),
        (
            json!({ "url": "https://mcp.dev/mcp", "oauth": { "callbackUrl": "https://127.0.0.1:9/cb" } }),
            "http://",
        ),
        (
            json!({ "url": "https://mcp.dev/mcp", "oauth": { "callbackUrl": "http://user@127.0.0.1:9/cb" } }),
            "user or password",
        ),
        (
            json!({ "url": "https://mcp.dev/mcp", "oauth": { "callbackUrl": "http://127.0.0.1:9/cb?x=1" } }),
            "query or fragment",
        ),
        (
            json!({ "url": "https://mcp.dev/mcp", "oauth": { "callbackUrl": "http://127.0.0.1/cb" } }),
            "must name its port",
        ),
        (
            json!({ "url": "https://mcp.dev/mcp", "oauth": { "callbackUrl": "http://127.0.0.1:0/cb" } }),
            "1 to 65535",
        ),
        (
            json!({ "url": "https://mcp.dev/mcp", "oauth": { "callbackUrl": "http://127.0.0.1:9/cb", "callbackPort": 10 } }),
            "says port 9",
        ),
        (
            json!({ "url": "https://mcp.dev/mcp", "oauth": { "callbackPort": 0 } }),
            "1 to 65535",
        ),
        (
            json!({ "url": "https://mcp.dev/mcp", "oauth": "yes" }),
            "`oauth` must be an object",
        ),
        (
            json!({ "url": "https://mcp.dev/mcp", "oauth": { "clientId": 7 } }),
            "must be a string",
        ),
        (
            json!({ "url": "https://mcp.dev/mcp", "oauth": { "authServerMetadataUrl": "ftp://auth.dev/meta" } }),
            "`oauth.authServerMetadataUrl` must be an http",
        ),
    ];
    for (entry, expected) in bad_entries {
        let (config, errors) =
            McpConfig::from_value(&json!({ "mcpServers": { "s": entry } }));
        assert!(config.servers.is_empty(), "{entry}");
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(
            errors[0].message.contains(expected),
            "{entry} -> {}",
            errors[0].message
        );
    }

    // Empty strings and nulls are treated as absent; loopback port 80 and
    // URL + matching callbackPort are accepted.
    let (config, errors) = McpConfig::from_value(&json!({
        "mcpServers": {
            "a": {
                "url": "https://mcp.dev/mcp",
                "oauth": {
                    "clientId": "",
                    "clientSecret": null,
                    "callbackUrl": "http://LOCALHOST:80/cb",
                    "callbackPort": 80,
                    "scope": "",
                    "clientName": null,
                    "authServerMetadataUrl": ""
                }
            },
            "b": {
                "url": "https://mcp.dev/mcp",
                "oauth": {
                    "callbackUrl": "http://[::1]/cb",
                    "callbackPort": 9000
                }
            }
        }
    }));
    assert!(errors.is_empty(), "{errors:?}");
    let Transport::Http(a) = &config.servers[0].transport else {
        panic!("expected HTTP");
    };
    let cb_a = &a.oauth().unwrap().callback;
    assert_eq!(
        (cb_a.port(), cb_a.host(), cb_a.path()),
        (80, "localhost", "/cb")
    );
    let Transport::Http(b) = &config.servers[1].transport else {
        panic!("expected HTTP");
    };
    let cb_b = &b.oauth().unwrap().callback;
    assert_eq!(
        (cb_b.port(), cb_b.host(), cb_b.path()),
        (9000, "[::1]", "/cb")
    );

    let secret = OAuthConfig {
        client_id: Some("c".into()),
        client_secret: Some("zqhush".into()),
        ..OAuthConfig::default()
    };
    assert!(!format!("{secret:?}").contains("zqhush"));
}
