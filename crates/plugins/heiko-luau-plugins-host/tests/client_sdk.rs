use std::{collections::BTreeMap, sync::Arc, time::Duration};

use heiko_luau_plugins_host::runtime::{Files, evaluate};
use heiko_ui_client::PackageId;
use heiko_ui_client_luau::{Cancellation, ClientVm, Program};
use tokio_util::sync::CancellationToken;

const EXAMPLE: &str = r#"
local heiko = require("heiko")
local ui = heiko.ui
local machine = heiko.machine({
    states = { idle = {"count"} },
    initial = { state = "idle", count = 0 },
    on = {
        increment = { idle = function(state, e)
            return { state = "idle", count = state.count + e.amount }, {"refresh"}
        end },
    },
})
local first, effects = machine:step(nil, { event = "increment", amount = 2 })
local second = machine:step(first, { event = "increment", amount = 3 })
assert(first.count == 2 and second.count == 5)
assert(machine.initial.count == 0)
local plan = ui.stack({ ui.row({ "Ready", ui.badge(second.count, true) }), ui.stack() })
local row = plan.children[1]
local badge = row.children[2]
assert(plan.piece == "stack" and row.piece == "row" and badge.piece == "badge")
assert(row.children[1].piece == "text" and #plan.children[2].children == 0)
return row.children[1].text .. ":" .. badge.text .. ":" .. tostring(badge.hot) .. ":" .. effects[1]
"#;

#[tokio::test]
async fn client_pure_sdk_matches_the_legacy_machine_and_layout() {
    let files = Files::default();
    let modules = Arc::new(files.modules().unwrap());
    let run_host = |source: &str| {
        evaluate(
            "layout",
            Arc::clone(&modules),
            source.to_owned(),
            Duration::from_secs(2),
            CancellationToken::new(),
        )
    };
    let bad = "return require('heiko').ui.badge('invalid', 1)";
    let mut vm = ClientVm::new(Program::v1(
        PackageId::new("layout"),
        BTreeMap::from([
            ("client".to_owned(), EXAMPLE.to_owned()),
            ("bad".to_owned(), bad.to_owned()),
        ]),
    ))
    .unwrap();
    let client = vm.load_string("client", Cancellation::default()).unwrap();
    assert_eq!(client, "Ready:5:true:refresh");
    let host = format!("return {{ result = (function()\n{EXAMPLE}\nend)() }}");
    assert_eq!(
        run_host(&host).await.unwrap(),
        serde_json::json!({ "result": client })
    );
    for error in [
        run_host(bad).await.unwrap_err(),
        vm.load_string("bad", Cancellation::default())
            .unwrap_err()
            .to_string(),
    ] {
        assert!(error.contains("a badge's hot is true or false"), "{error}");
    }
}
