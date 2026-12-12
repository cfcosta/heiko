use std::collections::BTreeMap;

use heiko_ui_client::{
    PackageId,
    RecordId,
    Revision,
    contract::ServiceContract,
    decode_json,
    graph::{GraphResult, Incomplete},
    imports::ServiceImport,
    read::{QueryKey, QueryScope},
    resolve::{PublicPin, PublishedService, Resolution, Resolutions, resolve},
};

const GRAPH: &str = r#"{"graph":{"version":1,"scope":"project","row":{"title":"string","type":"string","column":"string"},"queries":{"read":{"returns":{"graph":{"links":{"kinds":["blocks","parent"],"limit":2}}},"limit":4}}}}"#;
const TASKS: &str = r#"{"tasks":{"version":1,"scope":"project","row":{"title":"string","done":"boolean"},"queries":{"list":{"returns":"rows","limit":50}},"commands":{"finish":{"target":"row","returns":"row","offline":"queue"}}}}"#;
const COMPLETE: &str = r#"{
    "status":"complete", "project":"project-1", "snapshot":"rev-9", "epic":"E", "picker":["E","other"],
    "records":{
        "E":{"fields":{"title":"An epic","type":"epic","column":"ready"},"links":[]},
        "A":{"fields":{"title":"Blocker","type":"task","column":"ready"},"links":[{"kind":"parent","id":"E"}]},
        "B":{"fields":{"title":"Blocked","type":"task","column":"ready"},"links":[{"kind":"parent","id":"E"},{"kind":"blocks","id":"A"}]}
    }
}"#;

fn pin(
    schema: &str,
    provider: &str,
    name: &str,
    method: &str,
    commands: &[&str],
) -> PublicPin {
    let contract = ServiceContract::parse_json(schema).unwrap();
    let local_name = name.split_once('.').unwrap().1;
    let published = &contract.0[local_name];
    let provider = PublishedService {
        provider: PackageId::new(provider),
        name: name.into(),
        schema: published.clone(),
    };
    let request = ServiceImport {
        service: name.into(),
        version: published.version,
        queries: [method.to_owned()].into(),
        commands: commands
            .iter()
            .map(|command| (*command).to_owned())
            .collect(),
        optional: false,
    };
    let mut results = resolve(
        &PackageId::new("layout"),
        &[],
        &[provider],
        &BTreeMap::new(),
        [("list".into(), request)],
        &Resolutions::new(),
    )
    .unwrap();
    let Resolution::Available(service) = results.remove("list").unwrap() else {
        panic!("expected a public service");
    };
    service.public
}

fn key() -> QueryKey {
    QueryKey {
        scope: QueryScope {
            host: "computer".into(),
            principal: "phone".into(),
            provider: PackageId::new("heiko-issues"),
            service: "issues.graph".into(),
            project: "project-1".into(),
            version: 1.try_into().unwrap(),
            query: "read".into(),
            arguments: BTreeMap::new(),
        },
        cursor: None,
    }
}

fn validate(
    source: &str,
) -> Result<GraphResult, heiko_ui_client::ContractError> {
    let contract = ServiceContract::parse_json(GRAPH).unwrap();
    let schema = &contract.0["graph"];
    decode_json::<GraphResult>(source)?.validate(
        &key(),
        &schema.queries["read"],
        &schema.row,
    )
}

#[test]
fn client_graph_shape_pins_bounds_and_nested_link_kinds_without_changing_rows()
{
    let original = pin(GRAPH, "heiko-issues", "issues.graph", "read", &[]);
    assert!(original.fingerprints_match());
    assert_eq!(
        decode_json::<PublicPin>(&serde_json::to_string(&original).unwrap())
            .unwrap(),
        original
    );
    for changed in [
        GRAPH.replace("\"limit\":2", "\"limit\":3"),
        GRAPH.replace(
            "\"blocks\",\"parent\"",
            "\"blocks\",\"parent\",\"related\"",
        ),
        GRAPH.replace("\"limit\":4", "\"limit\":5"),
    ] {
        assert_ne!(
            pin(&changed, "heiko-issues", "issues.graph", "read", &[])
                .fingerprint,
            original.fingerprint
        );
    }
    let unchanged =
        pin(TASKS, "checklist", "checklist.tasks", "list", &["finish"]);
    assert_eq!(
        unchanged.fingerprint,
        "062ebc554693094f8a01596559f7c303fc35af0137871c12d5d063be09bebf5d"
    );
    assert_eq!(
        serde_json::to_value(&unchanged.queries["list"]).unwrap(),
        serde_json::json!({"returns":"rows","limit":50})
    );
}

#[test]
fn client_graph_shape_preserves_record_identity_and_distinguishes_partial_and_empty()
 {
    let found = validate(COMPLETE).unwrap();
    let GraphResult::Complete {
        project,
        snapshot,
        epic,
        picker,
        records,
    } = &found
    else {
        panic!("the E/A/B graph is complete");
    };
    assert_eq!(project, "project-1");
    assert_eq!(snapshot, &Revision::new("rev-9"));
    assert_eq!(epic, &Some(RecordId::new("E")));
    assert_eq!(picker, &[RecordId::new("E"), RecordId::new("other")]);
    assert_eq!(records.keys().cloned().collect::<Vec<_>>(), ["A", "B", "E"]);
    assert_eq!(records["B"].links[1].id, RecordId::new("A"));
    assert_eq!(
        validate(&serde_json::to_string(&found).unwrap()).unwrap(),
        found
    );
    let partial = COMPLETE.replace(
        "\"kind\":\"blocks\",\"id\":\"A\"",
        "\"kind\":\"blocks\",\"id\":\"missing\"",
    );
    assert!(matches!(
        validate(&partial).unwrap(),
        GraphResult::Incomplete {
            reason: Incomplete::LinkClosure,
            ..
        }
    ));
    assert!(matches!(validate(r#"{"status":"complete","project":"project-1","snapshot":"rev-10","epic":null,"picker":[],"records":{}}"#).unwrap(), GraphResult::Complete { epic: None, .. }));
}

#[test]
fn client_graph_shape_rejects_malformed_oversized_and_writable_projections() {
    let bad_cases = [
        (COMPLETE.replace("\"title\":\"An epic\",", ""), "records.E.fields.title"),
        (COMPLETE.replace("\"E\",\"other\"", "\"E\",\"E\""), "picker[1]"),
        (COMPLETE.replace("\"B\":", "\"A\":"), "duplicate name"),
        (COMPLETE.replace("\"kind\":\"blocks\"", "\"kind\":\"made_up\""), "unknown variant"),
        (COMPLETE.replace("\"kind\":\"blocks\"", "\"kind\":\"related\""), "records.B.links[1].kind"),
        (COMPLETE.replace("\"E\",\"other\"", "\"E\",\"u\",\"v\",\"w\",\"x\""), "picker"),
        (COMPLETE.replace("\"E\":{", "\"x\":{\"fields\":{},\"links\":[]},\"y\":{\"fields\":{},\"links\":[]},\"E\":{"), "records"),
        (COMPLETE.replace("{\"kind\":\"blocks\",\"id\":\"A\"}", "{\"kind\":\"blocks\",\"id\":\"A\"},{\"kind\":\"blocks\",\"id\":\"A\"}"), "records.B.links"),
        (COMPLETE.replace("\"title\":\"Blocker\"", "\"$heiko.service\":\"issues.graph\",\"title\":\"Blocker\""), "records.A.fields.$heiko.service"),
        (COMPLETE.replace("\"project-1\"", "\"project-2\""), "project"),
    ];
    for (source, path) in bad_cases {
        let error = validate(&source).unwrap_err();
        assert!(error.to_string().contains(path), "{path}: {error}");
    }
    let writable = GRAPH.replace("\"row\":", "\"commands\":{\"finish\":{\"target\":\"row\",\"returns\":\"row\"}},\"row\":");
    assert_eq!(
        ServiceContract::parse_json(&writable).unwrap_err().path,
        "graph.commands"
    );
}
