//! Each agent sees only its own startup problems.

use std::rc::Rc;

use heiko_agents::{
    Agent,
    NAME,
    Overview,
    Status,
    ui::{self, AgentsUi, BROKEN_ITEM},
};
use heiko_ui_plugin::{
    Handle,
    points::{InboxItem, InboxMark},
    tree::State,
};

fn inbox_of(
    owner: heiko_ui_plugin::OwnerId,
    agents: &[Agent],
) -> Vec<InboxItem> {
    let overview = Overview {
        agents: agents.to_vec(),
        ..Overview::default()
    };
    heiko_ui_plugin::testing::with_view(
        &AgentsUi,
        overview,
        Handle::new(NAME, Rc::new(|_, _| {})),
        |view| ui::inbox(&owner, view),
    )
}

#[test]
fn an_agents_inbox_only_shows_its_own_program_error() {
    let mut broken = crate::common::stub_agent("triage");
    broken.status = Status::Broken {
        paused: false,
        error: "triage: agent.luau:3".into(),
    };
    let mut capped = crate::common::stub_agent("deps");
    capped.status = Status::AtCap;
    let agents = [broken, capped];
    for owner in [
        heiko_ui_plugin::OwnerId::Personal,
        heiko_ui_plugin::agents::AgentId::allocate().scope(),
        agents[1].id.scope(),
    ] {
        assert!(inbox_of(owner, &agents).is_empty());
    }
    let items = inbox_of(agents[0].id.scope(), &agents);
    let [item] = items.as_slice() else {
        panic!("{items:?}")
    };
    assert_eq!(item.id, BROKEN_ITEM);
    assert_eq!(item.title, "triage");
    assert_eq!(item.mark, InboxMark::Status(State::Stopped));
    assert!(format!("{:?}", item.detail).contains("agent.luau:3"));
    assert!(item.actions.is_empty() && item.prompt.is_empty());
    assert_eq!((&item.run, &item.issue), (&None, &None));
}
