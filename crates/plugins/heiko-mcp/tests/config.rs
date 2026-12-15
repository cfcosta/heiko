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
    HttpAuth,
    HttpConfig,
    HttpUrl,
    LoopbackCallback,
    McpConfig,
    NonAuthHeaders,
    NonEmptyString,
    OAuthClient,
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
use serde_json::{Value, json};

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
        let http = match NonAuthHeaders::new(headers.clone()) {
            Ok(non_auth) => HttpConfig {
                url,
                auth: HttpAuth::OAuth {
                    headers: non_auth,
                    config: tc.draw(gs::optional(oauth()).print_as_debug()),
                },
            },
            Err(_) => HttpConfig::with_headers(url, headers),
        };
        Transport::Http(http)
    }
}

/// A valid `oauth` block constructed through the validated typestate types.
#[hegel::composite]
fn oauth(tc: &TestCase) -> OAuthConfig {
    let text = |pattern: &'static str| gs::optional(gs::from_regex(pattern));
    let client = if tc.draw(gs::booleans()) {
        OAuthClient::Registered {
            client_id: NonEmptyString::new(
                tc.draw(gs::from_regex("[a-z0-9-]{1,10}")),
            )
            .unwrap(),
            client_secret: tc
                .draw(text("[a-z0-9${}_]{1,10}"))
                .and_then(NonEmptyString::new),
        }
    } else {
        OAuthClient::Dynamic {
            client_name: tc
                .draw(text("[A-Za-z ]{1,10}"))
                .and_then(NonEmptyString::new),
        }
    };
    let callback = match tc.draw(gs::integers::<u8>().max_value(2)) {
        0 => LoopbackCallback::Default { port: None },
        1 => LoopbackCallback::Default {
            port: NonZeroU16::new(tc.draw(gs::integers().min_value(1_u16))),
        },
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
        client,
        callback,
        scope: tc
            .draw(text("[a-z:]{1,6}( [a-z:]{1,6}){0,2}"))
            .and_then(NonEmptyString::new),
        auth_server_metadata_url: tc
            .draw(text("https://[a-z]{1,8}\\.dev/meta"))
            .map(|url| HttpUrl::parse(&url).unwrap()),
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

/// `object`'s keys in the order `order` gives, as a file may list them.
fn permuted(object: &serde_json::Map<String, Value>, order: &[usize]) -> Value {
    let entries: Vec<(&String, &Value)> = object.iter().collect();
    Value::Object(
        order
            .iter()
            .filter_map(|&index| entries.get(index))
            .map(|&(key, value)| (key.clone(), value.clone()))
            .collect(),
    )
}

/// A server's approval hash does not depend on how its file is laid
/// out: listing the entry's keys, its `env`, its `headers` or its
/// `oauth` block in another order leaves it as it was. `args` and
/// `toolExposure` keep their order, which means something.
/// Generator: any server, printed, with every object but those two
/// reordered by one permutation.
#[hegel::test(test_cases = 300)]
fn the_approval_hash_does_not_depend_on_key_order(tc: TestCase) {
    let server = tc.draw(server("s".into()).print_as_debug());
    let Some(Value::Object(entry)) = server.to_entry() else {
        return;
    };
    let order: Vec<usize> =
        tc.draw(gs::permutations((0..12).collect::<Vec<usize>>()));
    let mut entry = match permuted(&entry, &order) {
        Value::Object(entry) => entry,
        _ => unreachable!("a permuted object is an object"),
    };
    for key in ["env", "headers", "oauth"] {
        if let Some(Value::Object(inner)) = entry.get(key) {
            let inner = permuted(inner, &order);
            entry.insert(key.into(), inner);
        }
    }
    let file = json!({ "mcpServers": { "s": entry } });
    let (parsed, errors) = McpConfig::from_value(&file);
    assert_eq!(errors, Vec::<ConfigError>::new());
    assert_eq!(parsed.servers[0].approval_hash(), server.approval_hash());
}

/// Shrunk from `the_approval_hash_does_not_depend_on_key_order`: a
/// server's `env`, listed in another order, needs no new approval.
#[test]
fn env_in_another_order_keeps_the_approval() {
    let entry = |env: Value| {
        let file = json!({ "mcpServers": { "s": {
            "command": "a", "env": env, "enabled": false,
        } } });
        McpConfig::from_value(&file).0.servers[0].approval_hash()
    };
    assert_eq!(
        entry(json!({ "": "", "0": "" })),
        entry(json!({ "0": "", "": "" }))
    );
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
    let repo = tc.draw(layer().print_as_debug());
    let layers = [
        (Origin::User, &user),
        (Origin::Settings, &settings),
        (Origin::Repo, &repo),
    ];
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
fn files_are_read_from_their_places() {
    let user = tempfile::tempdir().unwrap();
    let repo = tempfile::tempdir().unwrap();
    std::fs::write(
        user.path().join("mcp.json"),
        r#"{"mcpServers": {"a": {"command": "user"}, "b": {"command": "user"}}}"#,
    )
    .unwrap();
    std::fs::create_dir(repo.path().join(".heiko")).unwrap();
    std::fs::write(
        repo.path().join(".heiko/mcp.json"),
        r#"{"mcpServers": {"b": {"command": "repo"}}}"#,
    )
    .unwrap();
    let settings: Settings = serde_json::from_value(json!({
        "mcpServers": {"a": {"command": "settings"}}
    }))
    .unwrap();
    let sources = Sources::load(
        Some(user.path()),
        &settings,
        Some("project"),
        &[repo.path()],
    );
    assert!(sources.errors.is_empty(), "{:?}", sources.errors);
    assert_eq!(sources.servers.len(), 1);
    assert_eq!(sources.servers[0].0, Origin::Settings);
    assert_eq!(sources.pending.len(), 1);
    assert_eq!(sources.pending[0].server.name, "b");

    let empty = tempfile::tempdir().unwrap();
    let sources =
        Sources::load(Some(empty.path()), &Settings::default(), None, &[]);
    assert!(sources.servers.is_empty() && sources.errors.is_empty());
}

/// The files of a project's repositories: one to three, each naming
/// some of five servers, none of which clash.
#[hegel::composite]
fn repo_files(tc: &TestCase) -> Vec<McpConfig> {
    let count = tc.draw(gs::integers::<usize>().min_value(1).max_value(3));
    (0..count)
        .map(|_| {
            let names: Vec<&str> = tc.draw(
                gs::vecs(gs::sampled_from(vec!["a", "b", "c", "d", "e"]))
                    .max_size(4)
                    .unique(true),
            );
            McpConfig {
                servers: names
                    .into_iter()
                    .map(|name| tc.draw_silent(server(name.to_owned())))
                    .collect(),
            }
        })
        .collect()
}

/// The servers `repos` name, each as the last repository to name it
/// writes it, with that repository's place.
fn union(repos: &[McpConfig]) -> BTreeMap<String, (usize, ServerConfig)> {
    let mut all = BTreeMap::new();
    for (at, repo) in repos.iter().enumerate() {
        for server in &repo.servers {
            all.insert(server.name.clone(), (at, server.clone()));
        }
    }
    all
}

fn merged_in(
    settings: &Settings,
    project: &str,
    repos: &[McpConfig],
) -> Sources {
    let repos: Vec<Option<&McpConfig>> = repos.iter().map(Some).collect();
    Sources::merge(None, settings, Some(project), &repos)
}

/// A project's servers are the union of its repositories' files: every
/// server any file names, once, as the last repository to name it
/// writes it, known to come from that repository; waiting until
/// approved, and all running once the project trusts them.
#[hegel::test(test_cases = 300)]
fn a_projects_servers_are_the_union_of_its_repositories_files(tc: TestCase) {
    let repos = tc.draw(repo_files().print_as_debug());
    let expected = union(&repos);
    let mut sources = merged_in(&Settings::default(), "p", &repos);
    assert!(sources.errors.is_empty(), "{:?}", sources.errors);
    assert!(sources.servers.is_empty());
    let waiting: BTreeMap<String, ServerConfig> = sources
        .pending
        .iter()
        .map(|pending| (pending.server.name.clone(), pending.server.clone()))
        .collect();
    assert_eq!(sources.pending.len(), waiting.len());
    let entries: BTreeMap<String, ServerConfig> = expected
        .iter()
        .map(|(name, (_, server))| (name.clone(), server.clone()))
        .collect();
    assert_eq!(waiting, entries);
    let places: BTreeMap<String, usize> = expected
        .iter()
        .map(|(name, (at, _))| (name.clone(), *at))
        .collect();
    assert_eq!(sources.defined_in, places);

    sources.trust_repo();
    let running: BTreeMap<String, ServerConfig> = sources
        .servers
        .iter()
        .map(|(origin, server)| {
            assert_eq!(*origin, Origin::Repo);
            (server.name.clone(), server.clone())
        })
        .collect();
    assert_eq!(running, entries);
}

/// What one project was told is never seen in another: an approval
/// given in project A leaves the same entry waiting in project B, and a
/// server turned off in A is on in B, even when both projects hold the
/// very same files.
#[hegel::test(test_cases = 300)]
fn one_projects_approvals_and_switches_are_not_anothers(tc: TestCase) {
    let repos = tc.draw(repo_files().print_as_debug());
    let all = union(&repos);
    let names: Vec<String> = all.keys().cloned().collect();
    let approved: Vec<String> = tc.draw(
        gs::vecs(gs::sampled_from(vec!["a", "b", "c", "d", "e"]))
            .max_size(5)
            .unique(true)
            .map(|names| names.into_iter().map(str::to_owned).collect()),
    );
    let off: Vec<String> = tc.draw(
        gs::vecs(gs::sampled_from(vec!["a", "b", "c", "d", "e"]))
            .max_size(5)
            .unique(true)
            .map(|names| names.into_iter().map(str::to_owned).collect()),
    );
    let mut settings = Settings::default();
    for name in approved.iter().filter(|name| all.contains_key(*name)) {
        settings.approve("a", &all[name].1.approval_hash());
    }
    for name in &off {
        settings.disabled.set(Some("a"), name, true);
    }

    // In A: what was approved runs, and what was turned off is off.
    let mut mine = merged_in(&settings, "a", &repos);
    mine.disable(&settings, Some("a"));
    let running: Vec<&str> = mine
        .servers
        .iter()
        .map(|(_, server)| server.name.as_str())
        .collect();
    let mut expected: Vec<&str> = names
        .iter()
        .filter(|name| approved.contains(name))
        .map(String::as_str)
        .collect();
    expected.sort_unstable();
    let mut sorted = running.clone();
    sorted.sort_unstable();
    assert_eq!(sorted, expected);
    for (_, server) in &mine.servers {
        let entry_on = all[&server.name].1.enabled;
        assert_eq!(server.enabled, entry_on && !off.contains(&server.name));
    }

    // In B, with the same files: nothing is approved, and once B trusts
    // them all, nothing A turned off is off.
    let mut theirs = merged_in(&settings, "b", &repos);
    assert!(theirs.servers.is_empty());
    assert_eq!(theirs.pending.len(), names.len());
    theirs.trust_repo();
    theirs.disable(&settings, Some("b"));
    for (_, server) in &theirs.servers {
        assert_eq!(server.enabled, all[&server.name].1.enabled);
    }
    assert!(
        !theirs
            .off
            .values()
            .any(|off| *off == heiko_mcp::config::Off::Project)
    );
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
        client: OAuthClient::Registered {
            client_id: NonEmptyString::new("c").unwrap(),
            client_secret: NonEmptyString::new("zqhush"),
        },
        ..OAuthConfig::default()
    };
    assert!(!format!("{secret:?}").contains("zqhush"));
}
