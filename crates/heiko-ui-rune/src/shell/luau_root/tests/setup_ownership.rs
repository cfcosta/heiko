use heiko_ui_client::{ApiVersion, ClientContribution, ContributionId};
use heiko_ui_state::pairing::PairStep;

use super::*;
use crate::shell::root::{Catalog as Roots, Choice};

#[test]
fn client_setup_ownership_rejects_empty_pair_stack() {
    let mut roots = Roots::default();
    let empty_fault = ClientContribution {
        api: ApiVersion::V1,
        package: PackageId::new("faulted-pair-empty-root"),
        contribution: ContributionId::new("window"),
    };
    roots
        .register_luau(
            empty_fault.clone(),
            1,
            [(
                "client".to_owned(),
                r#"
local ui = require("heiko").ui
return ui.root { id = "window", render = function(_, _, _)
    return ui.stack({})
end }
"#
                .to_owned(),
            )]
            .into(),
            "client".to_owned(),
        )
        .expect("register empty fault root");

    for (width, height, phone) in [(1280.0, 800.0, false), (390.0, 844.0, true)]
    {
        let mut pair_state = workspace(width);
        pair_state.window_size = (width, height);
        pair_state.set_phone_preview(phone);
        pair_state.navigate_workspace(Route::Pair(PairStep::Address));
        let Err(err) = RuneScreenRunner::with_root(
            pair_state,
            (width, height),
            &roots,
            &Choice::Installed(empty_fault.clone()),
        ) else {
            panic!("empty-stack root must be rejected on Route::Pair");
        };
        let summary = format!("{err:?}");
        assert!(
            summary.contains(
                "setup, pairing, models, and repository routes cannot fall back to the legacy body"
            ),
            "unexpected empty-stack rejection on Route::Pair: {summary}"
        );
    }
}
