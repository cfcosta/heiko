//! A session records one owner and at most one local issue link.

use crate::{
    HostEntry,
    HostRecord,
    IssueLink,
    OwnerId,
    RepoId,
    SessionOrigin,
    SessionPlan,
    agents::Hop,
};

fn replay(origin: SessionOrigin, entries: &[HostEntry]) -> Option<HostRecord> {
    let bodies: Vec<_> = entries
        .iter()
        .map(|entry| serde_json::to_string(entry).unwrap())
        .collect();
    HostRecord::of(origin, bodies.iter().map(String::as_str))
}

fn plan(model: &str) -> SessionPlan {
    SessionPlan {
        choice: crate::choice::ModelChoice::new(
            model,
            crate::choice::Effort::Auto,
        ),
        window: Some(10),
        access: "a".into(),
        workspace: "here".into(),
    }
}

#[test]
fn a_receipt_activates_exactly_one_turn_of_an_inbox() {
    let agent = crate::agents::AgentId::allocate();
    let owner = agent.scope();
    let start = |owner, checkout| SessionOrigin { owner, checkout };
    let request = crate::host::RequestId::fresh();
    let delivered = HostEntry::Delivered {
        request,
        plan: plan("wake"),
        via: Some(Hop::FIRST),
    };
    let inbox = start(owner, None);
    let record =
        replay(inbox.clone(), std::slice::from_ref(&delivered)).unwrap();
    assert_eq!(record.plan, Some(plan("wake")));
    assert_eq!(record.via, Some(Hop::FIRST));
    assert!(record.received(agent, request).unwrap());
    assert!(
        !record
            .received(agent, crate::host::RequestId::fresh())
            .unwrap()
    );

    let later = HostEntry::Activated(plan("direct"));
    let record =
        replay(inbox.clone(), &[delivered.clone(), later.clone()]).unwrap();
    assert_eq!(record.plan, Some(plan("direct")));
    assert_eq!(record.via, None);
    assert!(record.received(agent, request).unwrap());
    assert_eq!(
        replay(inbox, &[delivered.clone(), later, delivered.clone()]),
        None
    );

    for other in [
        start(OwnerId::Personal, None),
        start(owner, Some(RepoId("change".into()))),
    ] {
        assert_eq!(replay(other, std::slice::from_ref(&delivered)), None);
    }
}

#[test]
fn a_peer_checkout_keeps_its_depth_through_assignment() {
    let origin = |owner| SessionOrigin {
        owner,
        checkout: Some(RepoId("change".into())),
    };
    let via = Hop::try_from(Hop::LIMIT).unwrap();
    let entries = [
        HostEntry::Peer {
            plan: plan("work"),
            via,
        },
        HostEntry::Assigned {
            issue: "task".to_owned().try_into().unwrap(),
        },
    ];
    let agent = crate::agents::AgentId::allocate();
    assert_eq!(
        replay(origin(agent.scope()), &entries).unwrap().via,
        Some(via)
    );
    assert_eq!(replay(origin(OwnerId::Personal), &entries), None);
}

#[test]
fn only_the_first_activation_can_bind_an_inbox_checkout_grant() {
    let agent = crate::agents::AgentId::allocate();
    let start = |owner, checkout| SessionOrigin { owner, checkout };
    let repo = RepoId("work".into());
    let origin = start(agent.scope(), Some(repo.clone()));
    let grant = serde_json::from_value(serde_json::json!(
        crate::host::RequestId::fresh()
    ))
    .unwrap();
    let launch = HostEntry::FromInbox {
        plan: plan("first"),
        via: Some(Hop::FIRST),
        grant,
    };
    let assigned = HostEntry::Assigned {
        issue: "task".to_owned().try_into().unwrap(),
    };
    let mut history = vec![assigned, launch.clone()];
    let record = replay(origin.clone(), &history).unwrap();
    assert_eq!(record.via, Some(Hop::FIRST));
    assert_eq!(record.checkout_grant, Some(grant));

    let direct = HostEntry::Activated(plan("later"));
    history.push(direct.clone());
    let record = replay(origin.clone(), &history).unwrap();
    assert_eq!(record.checkout_grant, Some(grant));
    assert_eq!(record.issue.unwrap().as_str(), "task");
    assert_eq!(record.via, None);
    assert_eq!(record.plan, Some(plan("later")));

    for previous in [direct, launch.clone()] {
        assert!(replay(origin.clone(), &[previous, launch.clone()]).is_none());
    }
    for invalid in [
        start(OwnerId::Personal, Some(repo)),
        start(agent.scope(), None),
    ] {
        assert!(replay(invalid, std::slice::from_ref(&launch)).is_none());
    }
}

#[test]
fn a_session_has_at_most_one_issue() {
    let bare = SessionOrigin {
        owner: OwnerId::Personal,
        checkout: Some(RepoId("repo".into())),
    };
    let named = |issue: &str| HostEntry::Assigned {
        issue: issue.to_owned().try_into().unwrap(),
    };
    let assigned = named("is-1");
    let empty = replay(bare.clone(), &[]).unwrap();
    assert_eq!(empty.plan, None);
    assert_eq!(empty.issue, None);
    assert_eq!(
        replay(bare.clone(), &[assigned.clone(), named("is-2")]),
        None
    );
    assert_eq!(
        replay(bare, &[assigned.clone(), assigned])
            .unwrap()
            .issue
            .as_ref()
            .map(|issue| issue.as_str()),
        Some("is-1")
    );
    for invalid in [
        r#"{"kind":"assigned","issue":" "}"#,
        r#"{"kind":"assigned","issue":" a"}"#,
        r#"{"kind":"assigned","issue":"a "}"#,
        r#"{"kind":"session","issue":"is-1"}"#,
        r#"{"kind":"activated","workspace":"dir"}"#,
        r#"{"kind":"assigned","owner":null,"issue":"is-1"}"#,
    ] {
        assert!(serde_json::from_str::<HostEntry>(invalid).is_err());
    }
}

#[test]
fn activations_cannot_move_a_session_or_reassign_the_issue() {
    let origin = SessionOrigin {
        owner: OwnerId::Personal,
        checkout: Some(RepoId("repo".into())),
    };
    let second = HostEntry::Activated(plan("new"));
    let mut changed = serde_json::to_value(&second).unwrap();
    changed["checkout"] = "other".into();
    assert!(serde_json::from_value::<HostEntry>(changed).is_err());
    let history = replay(
        origin.clone(),
        &[
            HostEntry::Activated(plan("first")),
            HostEntry::Assigned {
                issue: "one".to_string().try_into().unwrap(),
            },
            second,
        ],
    )
    .unwrap();
    assert_eq!(history.origin, origin);
    assert_eq!(history.plan, Some(plan("new")));
    assert_eq!(history.issue, Some("one".to_string().try_into().unwrap()));
}

#[test]
fn the_same_tracker_link_can_only_announce_the_same_id() {
    let link = IssueLink::default();
    let id = |s: &str| s.to_owned().try_into().unwrap();
    let copy = link.clone();
    link.attach(id("a")).unwrap();
    copy.attach(id("a")).unwrap();
    assert!(copy.attach(id("b")).is_err());
    assert_eq!(link.assignment(), Some(&id("a")));
}

#[test]
fn only_personal_and_canonical_agent_ids_can_own_a_session() {
    let agent = crate::agents::AgentId::allocate();
    for id in [OwnerId::Personal, OwnerId::Agent(agent)] {
        let key = id.to_string();
        assert_eq!(key.parse(), Ok(id));
        let json = serde_json::to_value(id).unwrap();
        assert_eq!(json, key);
        assert_eq!(serde_json::from_value::<OwnerId>(json).unwrap(), id);
        let bytes = minicbor::to_vec(id).unwrap();
        assert_eq!(minicbor::decode::<&str>(&bytes).unwrap(), key);
        assert_eq!(minicbor::decode::<OwnerId>(&bytes).unwrap(), id);
    }
    for wrong in [
        "",
        "work",
        "personal/",
        "Personal",
        "agent-",
        "agent-00000000-0000-0000-0000-000000000000",
        "agent-0199B283-F06A-722B-8C75-476700EE0000",
        &agent.to_string(),
        &format!("agent-{agent}/repo"),
    ] {
        assert!(wrong.parse::<OwnerId>().is_err());
        assert!(serde_json::from_value::<OwnerId>(wrong.into()).is_err());
        assert!(
            minicbor::decode::<OwnerId>(&minicbor::to_vec(wrong).unwrap())
                .is_err()
        );
    }
}
