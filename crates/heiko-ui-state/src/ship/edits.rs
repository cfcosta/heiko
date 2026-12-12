//! Review & ship shows each pull request's whole title and description,
//! lets each repository's be edited before opening, and opens what it
//! shows (issue #104), once per answer (issue #113).

use std::collections::BTreeMap;

use hegel::{TestCase, generators as gs};
use heiko_agent::tool::RunId;
use heiko_crdt::dot::ReplicaId;

use super::{ShipIntent, Stage};
use crate::{
    pull_request::{
        Checks,
        PrDraftEdit,
        PrState,
        PullRequest,
        RepoPullRequest,
        Review,
    },
    update::HostUpdate,
    workspace::{WorkspaceEvent, headless::HeadlessWorkspace},
};

const API: &str = "org/api";
const WEB: &str = "org/web";
const BODY: &str = "Retries 429s.\n\nHonors Retry-After, capped at a minute.";
const WEB_BODY: &str = "Shows the wait.\n\nNo retry button while it waits.";

fn run() -> RunId {
    RunId("retry-after".into())
}

fn drafted() -> PullRequest {
    PullRequest {
        repo: API.into(),
        head: "heiko/retry-after".into(),
        base: "main".into(),
        title: "Honor Retry-After".into(),
        body: BODY.into(),
        draft: true,
        keep_pushing: true,
        siblings: vec![RepoPullRequest {
            repo: WEB.into(),
            head: "heiko/retry-after".into(),
            base: "main".into(),
            title: "Show the retry wait".into(),
            body: WEB_BODY.into(),
            ..RepoPullRequest::default()
        }],
        ..PullRequest::default()
    }
}

fn opened() -> PrState {
    PrState::Opened {
        number: 7,
        url: "https://example.test/7".into(),
        checks: Checks::Running,
        review: Review::None,
        mergeable: true,
    }
}

fn workspace() -> HeadlessWorkspace {
    let mut ws = HeadlessWorkspace::new(ReplicaId::from_bytes([5; 16]));
    ws.apply(
        &HostUpdate::PullRequest {
            run: run(),
            pr: Box::new(drafted()),
        },
        1,
    );
    ws
}

fn state(ws: &mut HeadlessWorkspace, state: PrState, now: u64) {
    ws.apply(&HostUpdate::PullRequestState { run: run(), state }, now);
}

type Sent = (String, String, Vec<PrDraftEdit>);

/// The CreatePullRequest among `events`, if any.
fn sent(events: Vec<WorkspaceEvent>) -> Option<Sent> {
    let mut found = events.into_iter().filter_map(|event| match event {
        WorkspaceEvent::CreatePullRequest {
            title,
            body,
            sibling_edits,
            ..
        } => Some((title, body, sibling_edits)),
        _ => None,
    });
    let first = found.next();
    assert!(found.next().is_none(), "one request per click");
    first
}

fn open(ws: &mut HeadlessWorkspace) -> Option<Sent> {
    sent(ws.ship(&run(), ShipIntent::Open))
}

#[test]
fn the_whole_description_is_shown_and_sent_and_an_edit_reaches_its_repo() {
    let mut ws = workspace();
    assert_eq!(
        ws.pull_request_text(&run(), API),
        Some(("Honor Retry-After".into(), BODY.into()))
    );
    let web_body = format!("{WEB_BODY}\n\nScreenshots below.");
    ws.edit_pull_request(&run(), WEB, "Show the wait".into(), web_body.clone());
    assert_eq!(
        ws.pull_request_text(&run(), WEB),
        Some(("Show the wait".into(), web_body.clone()))
    );
    let (title, body, edits) = open(&mut ws).expect("opens");
    assert_eq!((title.as_str(), body.as_str()), ("Honor Retry-After", BODY));
    assert_eq!(
        edits,
        [PrDraftEdit {
            repo: WEB.into(),
            title: "Show the wait".into(),
            body: web_body,
        }]
    );
}

#[test]
fn an_edit_of_the_first_repo_goes_in_title_and_body_not_sibling_edits() {
    let mut ws = workspace();
    ws.edit_pull_request(&run(), API, "Retry 429s".into(), "Short.".into());
    let (title, body, edits) = open(&mut ws).expect("opens");
    assert_eq!((title.as_str(), body.as_str()), ("Retry 429s", "Short."));
    assert!(edits.is_empty());
}

#[test]
fn an_edit_back_to_the_draft_is_no_edit() {
    let mut ws = workspace();
    ws.edit_pull_request(&run(), WEB, "x".into(), "y".into());
    ws.edit_pull_request(
        &run(),
        WEB,
        "Show the retry wait".into(),
        WEB_BODY.into(),
    );
    assert_eq!(open(&mut ws).expect("opens").2, []);
}

#[test]
fn a_second_click_sends_nothing_until_the_host_answers() {
    let mut ws = workspace();
    assert!(open(&mut ws).is_some());
    assert!(open(&mut ws).is_none(), "repeat click");
    assert!(!ws.can_edit_pull_request(&run()), "no edits while opening");
    assert_eq!(ws.review_ship(&run()).stage, Stage::Opening);
    state(&mut ws, PrState::Creating, 2);
    assert!(open(&mut ws).is_none(), "acknowledged, still opening");
    assert_eq!(ws.review_ship(&run()).stage, Stage::Opening);
    state(&mut ws, PrState::Failed("push rejected".into()), 3);
    assert_eq!(ws.review_ship(&run()).stage, Stage::Failed);
    assert!(
        ws.review_ship(&run()).actions.contains(&ShipIntent::Write),
        "a failure offers writing it again"
    );
    state(&mut ws, opened(), 4);
    assert!(open(&mut ws).is_none(), "opened");
}

#[test]
fn edits_survive_a_failed_opening_and_go_once_opened() {
    let mut ws = workspace();
    ws.edit_pull_request(&run(), WEB, "Wait".into(), "Body".into());
    assert!(open(&mut ws).is_some());
    let mut pr = drafted();
    pr.state = opened();
    ws.apply(
        &HostUpdate::PullRequest {
            run: run(),
            pr: Box::new(pr),
        },
        2,
    );
    assert_eq!(
        ws.pull_request_text(&run(), WEB),
        Some(("Show the retry wait".into(), WEB_BODY.into())),
        "opened, the set's own texts show"
    );
}

/// Edits, clicks and host answers in any order.
struct EditModel {
    ws: HeadlessWorkspace,
    texts: BTreeMap<&'static str, (String, String)>,
    outstanding: bool,
    opened: bool,
    clock: u64,
}

impl EditModel {
    fn tick(&mut self) -> u64 {
        self.clock += 1;
        self.clock
    }

    fn reset_texts(&mut self) {
        let pr = drafted();
        let sib = &pr.siblings[0];
        self.texts = BTreeMap::from([
            (API, (pr.title.clone(), pr.body.clone())),
            (WEB, (sib.title.clone(), sib.body.clone())),
        ]);
    }
}

#[hegel::state_machine]
impl EditModel {
    #[rule]
    fn edit(&mut self, tc: TestCase) {
        let repo = tc.draw(gs::sampled_from(vec![API, WEB]));
        let title =
            tc.draw(gs::sampled_from(vec!["A", "B", "Honor Retry-After"]));
        let body = tc.draw(gs::sampled_from(vec![
            "one",
            "one\n\ntwo",
            BODY,
            WEB_BODY,
        ]));
        self.ws
            .edit_pull_request(&run(), repo, title.into(), body.into());
        if !self.outstanding && !self.opened {
            self.texts.insert(repo, (title.into(), body.into()));
        }
    }

    #[rule]
    fn click_open(&mut self, _tc: TestCase) {
        let event = open(&mut self.ws);
        assert_eq!(
            event.is_some(),
            !self.outstanding && !self.opened,
            "one request per opening"
        );
        if let Some((title, body, edits)) = event {
            assert_eq!((title, body), self.texts[API].clone());
            let pr = drafted();
            let sib = &pr.siblings[0];
            let web = self.texts[WEB].clone();
            let expect: Vec<PrDraftEdit> =
                if web == (sib.title.clone(), sib.body.clone()) {
                    Vec::new()
                } else {
                    vec![PrDraftEdit {
                        repo: WEB.into(),
                        title: web.0,
                        body: web.1,
                    }]
                };
            assert_eq!(edits, expect, "only edited siblings, as shown");
            self.outstanding = true;
        }
    }

    #[rule]
    fn host_answers(&mut self, tc: TestCase) {
        if self.opened || !self.outstanding {
            return;
        }
        let to = tc.draw(gs::integers::<u8>().min_value(0).max_value(2));
        let now = self.tick();
        match to {
            0 => state(&mut self.ws, PrState::Creating, now),
            1 => {
                // Failed, then written again: a fresh draft to open.
                state(&mut self.ws, PrState::Failed("rejected".into()), now);
                let events = self.ws.ship(&run(), ShipIntent::Write);
                assert_eq!(events.len(), 1, "write again");
                self.ws.apply(
                    &HostUpdate::PullRequest {
                        run: run(),
                        pr: Box::new(drafted()),
                    },
                    now,
                );
                self.outstanding = false;
                self.reset_texts();
            }
            _ => {
                state(&mut self.ws, opened(), now);
                self.outstanding = false;
                self.opened = true;
            }
        }
    }

    #[invariant]
    fn screen_shows_what_opening_sends(&self, _tc: TestCase) {
        assert_eq!(
            self.ws.can_edit_pull_request(&run()),
            !self.outstanding && !self.opened
        );
        if !self.opened {
            for (repo, text) in &self.texts {
                assert_eq!(
                    self.ws.pull_request_text(&run(), repo).as_ref(),
                    Some(text)
                );
            }
        }
    }
}

#[hegel::test(test_cases = 100)]
fn the_screen_and_the_request_agree_and_go_out_once(tc: TestCase) {
    let mut model = EditModel {
        ws: workspace(),
        texts: BTreeMap::new(),
        outstanding: false,
        opened: false,
        clock: 10,
    };
    model.reset_texts();
    hegel::stateful::machine(model).steps(40).run(tc);
}
