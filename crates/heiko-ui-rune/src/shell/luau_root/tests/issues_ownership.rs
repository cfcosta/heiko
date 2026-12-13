use std::{
    collections::{BTreeMap, BTreeSet},
    num::NonZeroU32,
};

use heiko_crdt::dot::{Hlc, ReplicaId};
use heiko_ui_client::{
    ApiVersion,
    ClientContribution,
    ContributionId,
    contract::FieldType,
    read::FieldValue,
};
use heiko_ui_plugin::client_services::Origin;
use heiko_ui_state::{
    class_a::ClassAState,
    client_field_upgrade::{Error as UpgradeError, Recovery, Scope, Upgrade},
    route::IssuesView,
};

use super::*;
use crate::shell::root::{Catalog as Roots, Choice};

fn load_default_root(roots: &mut Roots) -> ClientContribution {
    let manifest_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let src_dir = manifest_dir.join("../../client/default/src");
    let mut modules = BTreeMap::new();
    for entry in std::fs::read_dir(&src_dir).expect("read client/default/src") {
        let entry = entry.expect("dir entry");
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) == Some("luau") {
            let name = path
                .file_stem()
                .and_then(|s| s.to_str())
                .expect("module stem")
                .to_owned();
            let source = std::fs::read_to_string(&path).expect("read luau");
            modules.insert(name, source);
        }
    }
    let id = ClientContribution {
        api: ApiVersion::V1,
        package: PackageId::new("heiko-default-root"),
        contribution: ContributionId::new("window"),
    };
    roots
        .register_luau(id.clone(), 1, modules, "client".to_owned())
        .expect("register heiko-default-root");
    id
}

#[test]
fn client_issues_ownership_dual_root_views_and_fault_rejection() {
    let mut roots = Roots::default();
    let installed = load_default_root(&mut roots);
    let body_fault = ClientContribution {
        api: ApiVersion::V1,
        package: PackageId::new("faulted-issues-root"),
        contribution: ContributionId::new("window"),
    };
    roots
        .register_luau(
            body_fault.clone(),
            1,
            [(
                "client".to_owned(),
                r#"
local ui = require("heiko").ui
return ui.root { id = "window", render = function(_, _, body)
    return ui.stack({ body })
end }
"#
                .to_owned(),
            )]
            .into(),
            "client".to_owned(),
        )
        .expect("register faulted issues root");

    let routes = [
        Route::Issues {
            view: IssuesView::Board,
            column: None,
            filters: BTreeSet::new(),
        },
        Route::Issues {
            view: IssuesView::List,
            column: None,
            filters: BTreeSet::new(),
        },
        Route::Issues {
            view: IssuesView::Page(0),
            column: None,
            filters: BTreeSet::new(),
        },
        Route::Issue {
            issue: "issue-1".to_owned(),
        },
    ];

    for (width, height, phone) in [(1280.0, 800.0, false), (390.0, 844.0, true)]
    {
        for route in &routes {
            let mut bundled_state = workspace(width);
            bundled_state.window_size = (width, height);
            bundled_state.phone_preview = phone;
            bundled_state.navigate_workspace(route.clone());
            bundled_state.take_workspace_events();
            let mut bundled = RuneScreenRunner::with_root(
                bundled_state,
                (width, height),
                &roots,
                &Choice::Bundled,
            )
            .expect("mount bundled issues route");
            bundled.settle();

            let mut luau_state = workspace(width);
            luau_state.window_size = (width, height);
            luau_state.phone_preview = phone;
            luau_state.navigate_workspace(route.clone());
            luau_state.take_workspace_events();
            let mut luau = RuneScreenRunner::with_root(
                luau_state,
                (width, height),
                &roots,
                &Choice::Installed(installed.clone()),
            )
            .expect("mount luau issues route");
            luau.settle();

            let keys: BTreeSet<String> = luau
                .elements()
                .into_iter()
                .filter_map(|el| el.key)
                .collect();
            assert!(
                keys.contains("luau-window-root"),
                "{route:?} must mount luau-window-root"
            );
            assert!(
                !keys.contains("legacy-root-body"),
                "{route:?} must never mount legacy-root-body"
            );
            assert_eq!(
                bundled.state().with_workspace(|ws| ws.route().clone()),
                luau.state().with_workspace(|ws| ws.route().clone()),
            );

            let mut fault_state = workspace(width);
            fault_state.window_size = (width, height);
            fault_state.phone_preview = phone;
            fault_state.navigate_workspace(route.clone());
            let Err(err) = RuneScreenRunner::with_root(
                fault_state,
                (width, height),
                &roots,
                &Choice::Installed(body_fault.clone()),
            ) else {
                panic!("faulted root must be rejected on {route:?}");
            };
            let summary = format!("{err:?}");
            assert!(
                summary.contains(
                    "issues routes cannot fall back to the legacy body"
                ),
                "unexpected rejection on {route:?}: {summary}"
            );
        }
    }
}

#[test]
fn client_issues_ownership_versioned_field_import_and_returning_legacy_writer()
{
    let owner = PackageId::new("heiko-default-root");
    let origin = Origin {
        host: "host-a".to_owned(),
        principal: "owner".to_owned(),
        package: owner.clone(),
    };
    let wrong_origin = Origin {
        host: "host-a".to_owned(),
        principal: "owner".to_owned(),
        package: PackageId::new("rogue-client"),
    };
    let source_key = "issue-is-3f2a.draft".to_owned();
    let shape = BTreeMap::from([
        ("title".to_owned(), FieldType::String),
        ("triaged".to_owned(), FieldType::Boolean),
    ]);
    let upgrade = Upgrade::new(
        Scope {
            host: "host-a".to_owned(),
            project: "proj-alpha".to_owned(),
            owner: owner.clone(),
            field: "issue_summary".to_owned(),
        },
        source_key.clone(),
        NonZeroU32::new(1).unwrap(),
        NonZeroU32::new(2).unwrap(),
        shape,
    )
    .expect("valid upgrade schema");

    let replica_a = ReplicaId::from_bytes([1; 16]);
    let replica_b = ReplicaId::from_bytes([2; 16]);
    let mut state = ClassAState::default();

    // 1. Legacy v1 collaborative text draft exists; installing v2 does NOT
    // automatically migrate it before an explicit import.
    let _ = state.set_ui(
        owner.as_str(),
        &source_key,
        Some(serde_json::json!("Initial legacy issue notes")),
        replica_a,
        Hlc::new(10, 0, replica_a),
    );
    let before_import = upgrade
        .read(&state, &origin, "proj-alpha")
        .expect("read before explicit import");
    assert_eq!(
        before_import.legacy_text.as_deref(),
        Some("Initial legacy issue notes")
    );
    assert_eq!(
        before_import.value, None,
        "v2 value must stay empty until explicit import (no automatic migration on install)"
    );
    assert_eq!(before_import.recovery, None);

    // 2. Wrong package owner or wrong project is denied.
    assert_eq!(
        upgrade.read(&state, &wrong_origin, "proj-alpha"),
        Err(UpgradeError::Denied)
    );
    assert_eq!(
        upgrade.read(&state, &origin, "proj-beta"),
        Err(UpgradeError::Denied)
    );

    // 3. Explicit import populates v2 while keeping v1 readable.
    let imported = upgrade
        .import(
            &mut state,
            &origin,
            "proj-alpha",
            Hlc::new(20, 0, replica_a),
            |legacy| {
                Some(BTreeMap::from([
                    ("title".to_owned(), FieldValue::String(legacy.to_owned())),
                    ("triaged".to_owned(), FieldValue::Boolean(true)),
                ]))
            },
        )
        .expect("explicit import succeeds");
    assert!(imported.is_some());

    let after_import = upgrade
        .read(&state, &origin, "proj-alpha")
        .expect("read after import");
    assert_eq!(
        after_import.legacy_text.as_deref(),
        Some("Initial legacy issue notes")
    );
    assert_eq!(
        after_import.value.as_ref().and_then(|v| v.get("triaged")),
        Some(&FieldValue::Boolean(true))
    );
    assert_eq!(after_import.recovery, None);

    // 4. A returning legacy writer edits v1 after import -> both versions remain
    // readable and the older writer's edit is surfaced via `Recovery::Changed`.
    let _ = state.set_ui(
        owner.as_str(),
        &source_key,
        Some(serde_json::json!("Updated from older device")),
        replica_b,
        Hlc::new(30, 0, replica_b),
    );
    let after_legacy_return = upgrade
        .read(&state, &origin, "proj-alpha")
        .expect("read after returning legacy writer");
    assert_eq!(
        after_legacy_return.legacy_text.as_deref(),
        Some("Updated from older device")
    );
    assert_eq!(
        after_legacy_return
            .value
            .as_ref()
            .and_then(|v| v.get("title")),
        Some(&FieldValue::String("Initial legacy issue notes".to_owned()))
    );
    assert_eq!(
        after_legacy_return.recovery,
        Some(Recovery::Changed("Updated from older device".to_owned()))
    );
}
