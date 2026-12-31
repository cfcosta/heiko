//! A change to an app shows in the app's own tab (ADR 0093): the app as it
//! is, the app as it would be, the code and the tests. This window keeps
//! which of them is open and the copy it asked for.

use std::collections::BTreeSet;

use heiko_ui_plugin::{
    agents::work::RequestKey,
    client_surface::{
        ActionResult,
        OperationId,
        submission::{Reply, Resolution, Submission},
    },
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{
    NAME,
    apps::{App, Preview, Proposed, Review, ViewVersion},
};

#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub(super) enum Side {
    #[default]
    Now,
    New,
    Code,
    Tests,
}

/// What a request is for, until its result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
enum Ask {
    Read(Taken),
    Decide,
}

/// The code a copy runs, and the records it was made from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Taken {
    revision: String,
    records: ViewVersion,
}

#[derive(Default, Serialize, Deserialize)]
pub(super) struct Desk {
    side: Side,
    key: Option<RequestKey>,
    copy: Option<(Taken, Preview)>,
    folded: BTreeSet<String>,
    /// A button of the new version was pressed. It does nothing yet.
    tried: bool,
    asked: Submission<Ask>,
}

const LOST: &str = "The change did not arrive. Open it again.";

impl Desk {
    /// The change on show, or the newest one when the app itself is.
    pub(super) fn change<'a>(&self, app: &'a App) -> Option<&'a Proposed> {
        let key = self.key.as_ref();
        let chosen = app.proposed.iter().find(|c| Some(&c.key) == key);
        chosen.or(app.proposed.last())
    }

    /// A change that is gone leaves the app on show.
    pub(super) fn side(&self, app: &App) -> Side {
        let there = app
            .proposed
            .iter()
            .any(|c| Some(&c.key) == self.key.as_ref());
        if there { self.side } else { Side::Now }
    }

    /// The copy of `change`, once it is there.
    pub(super) fn copy(&self, change: &Proposed) -> Option<&Preview> {
        let (taken, preview) = self.copy.as_ref()?;
        (taken.revision == change.revision).then_some(preview)
    }

    pub(super) fn show(
        &mut self,
        side: Side,
        change: &Proposed,
        records: ViewVersion,
    ) -> Option<(OperationId, Review)> {
        self.side = side;
        self.tried = false;
        if self.key.as_ref() != Some(&change.key) {
            self.key = Some(change.key.clone());
            self.folded.clear();
        }
        let wanted = Taken {
            revision: change.revision.clone(),
            records,
        };
        if side == Side::Now
            || self
                .copy
                .as_ref()
                .is_some_and(|(taken, _)| *taken == wanted)
        {
            return None;
        }
        match self.waits_for() {
            Some(Ask::Decide) => return None,
            Some(Ask::Read(taken)) if *taken == wanted => return None,
            _ => {}
        }
        Some((self.ask(Ask::Read(wanted)), Review::Read))
    }

    /// Only the version on show can be published.
    pub(super) fn publish(
        &mut self,
        change: &Proposed,
    ) -> Option<(OperationId, Review)> {
        self.copy(change)?;
        self.decide(Review::Publish {
            revision: change.revision.clone(),
        })
    }

    pub(super) fn decide(
        &mut self,
        review: Review,
    ) -> Option<(OperationId, Review)> {
        if self.deciding() {
            return None;
        }
        Some((self.ask(Ask::Decide), review))
    }

    fn ask(&mut self, ask: Ask) -> OperationId {
        let request = OperationId::new();
        self.asked = Submission::tracking(NAME, request, Some(ask));
        request
    }

    fn waits_for(&self) -> Option<&Ask> {
        let request = self.asked.request().filter(|_| self.asked.pending())?;
        self.asked.receipt(request)
    }

    pub(super) fn reading(&self) -> bool {
        matches!(self.waits_for(), Some(Ask::Read(_)))
    }

    pub(super) fn deciding(&self) -> bool {
        matches!(self.waits_for(), Some(Ask::Decide))
    }

    pub(super) fn request(&self) -> Option<OperationId> {
        self.asked.request()
    }

    pub(super) fn error(&self) -> Option<&str> {
        self.asked.error()
    }

    pub(super) fn receive(&mut self, request: OperationId, reply: &Value) {
        let Some(Ask::Read(taken)) = self.asked.receipt(request) else {
            return;
        };
        let preview = Preview::deserialize(reply).ok();
        let Some(preview) =
            preview.filter(|preview| preview.revision == taken.revision)
        else {
            return;
        };
        self.copy = Some((taken.clone(), preview));
    }

    pub(super) fn finish(&mut self, done: &ActionResult<'_>) {
        let read = self
            .asked
            .receipt(done.request)
            .is_some_and(|ask| matches!(ask, Ask::Read(_)));
        if read && matches!(done.outcome, Resolution::Unconfirmed) {
            self.asked = Submission::failed(LOST);
            return;
        }
        match self.asked.finish(done, || ()) {
            Reply::Clear(Some(Ask::Decide)) => *self = Self::default(),
            Reply::Clear(Some(Ask::Read(taken)))
                if self.copy.as_ref().is_none_or(|(own, _)| *own != taken) =>
            {
                self.asked = Submission::failed(LOST);
            }
            _ => {}
        }
    }

    pub(super) fn try_button(&mut self) {
        self.tried = true;
    }

    pub(super) fn tried(&self) -> bool {
        self.tried
    }

    pub(super) fn toggle(&mut self, path: String) {
        if !self.folded.remove(&path) {
            self.folded.insert(path);
        }
    }

    pub(super) fn unfolded(&self, path: &str) -> bool {
        !self.folded.contains(path)
    }

    pub(super) fn tests(preview: &Preview) -> Value {
        preview
            .tests
            .iter()
            .map(|test| {
                json!({
                    "name": test.name, "file": test.file,
                    "passed": test.passed, "millis": test.millis,
                })
            })
            .collect()
    }
}

/// What only holds other pieces. A change inside does not mark the whole.
fn holds(piece: &Value) -> bool {
    matches!(piece["piece"].as_str(), Some("stack" | "row"))
}

fn pieces_of(piece: &Value, found: &mut BTreeSet<String>) {
    found.insert(piece.to_string());
    if holds(piece) {
        for child in piece["children"].as_array().into_iter().flatten() {
            pieces_of(child, found);
        }
    }
}

/// Marks the pieces of a new page that the page of today does not have.
/// A page that is new as a whole needs no marks.
pub(super) fn mark_new(body: &mut Value, now: Option<Value>) {
    let Some(now) = now else {
        return;
    };
    let mut known = BTreeSet::new();
    pieces_of(&now, &mut known);
    mark(body, &known);
}

fn mark(piece: &mut Value, known: &BTreeSet<String>) {
    if known.contains(&piece.to_string()) {
        return;
    }
    if !holds(piece) {
        piece["changed"] = json!(true);
        return;
    }
    let children = piece["children"].as_array_mut();
    for child in children.into_iter().flatten() {
        mark(child, known);
    }
}

#[cfg(test)]
mod tests {
    use hegel::{TestCase, generators as gs};
    use heiko_ui_plugin::agents::AgentId;

    use super::*;
    use crate::apps::Drawn;

    fn change(key: &str, revision: &str) -> Proposed {
        Proposed {
            key: key.to_owned().try_into().unwrap(),
            from: AgentId::allocate(),
            summary: "A summary".to_owned().try_into().unwrap(),
            revision: revision.into(),
            step: None,
            outdated: false,
        }
    }

    fn preview(revision: &str) -> Value {
        json!(Preview {
            revision: revision.into(),
            drawn: Drawn::Failed("no view here".into()),
            tests: Vec::new(),
            files: Vec::new(),
        })
    }

    fn done(
        request: OperationId,
        outcome: Resolution<'static>,
    ) -> ActionResult<'static> {
        ActionResult {
            plugin: NAME,
            request,
            outcome,
        }
    }

    fn app(proposed: Vec<Proposed>) -> App {
        serde_json::from_value(json!({
            "target": {
                "app": "crm",
                "version": "0199b283-f06a-722b-8c75-476700ee2001",
            },
            "installation": "0199b283-f06a-722b-8c75-476700ee2002",
            "can_revert": false,
            "view": {"title": "CRM", "pages": [{
                "title": "Deals", "body": {"piece": "text", "text": "x"},
            }]},
            "proposed": proposed,
        }))
        .unwrap()
    }

    #[test]
    fn a_late_copy_never_stands_for_another_change() {
        let (one, two) = (change("one", "aa"), change("two", "bb"));
        let records = ViewVersion::fresh();
        let mut desk = Desk::default();
        let (first, _) = desk.show(Side::New, &one, records).unwrap();
        let (second, _) = desk.show(Side::Code, &two, records).unwrap();
        desk.receive(first, &preview("aa"));
        assert!(desk.copy(&two).is_none());
        desk.receive(second, &preview("bb"));
        desk.finish(&done(second, Resolution::Applied));
        assert!(desk.copy(&two).is_some() && desk.error().is_none());
        assert!(desk.show(Side::Tests, &two, records).is_none());
        // Other records make another copy.
        assert!(desk.show(Side::New, &two, ViewVersion::fresh()).is_some());
    }

    #[test]
    fn only_a_change_that_was_seen_can_be_published_and_only_once() {
        let one = change("one", "aa");
        let mut desk = Desk::default();
        assert!(desk.publish(&one).is_none());
        let (read, _) =
            desk.show(Side::New, &one, ViewVersion::fresh()).unwrap();
        desk.receive(read, &preview("aa"));
        desk.finish(&done(read, Resolution::Applied));
        assert!(desk.publish(&change("one", "cc")).is_none());
        let (publish, review) = desk.publish(&one).unwrap();
        assert_eq!(
            review,
            Review::Publish {
                revision: "aa".into()
            }
        );
        assert!(desk.publish(&one).is_none());
        assert!(desk.decide(Review::Dismiss).is_none());
        desk.finish(&done(publish, Resolution::Rejected("It changed")));
        assert_eq!(desk.error(), Some("It changed"));
        assert_eq!(desk.side(&app(vec![one.clone()])), Side::New);
        let (publish, _) = desk.publish(&one).unwrap();
        desk.finish(&done(publish, Resolution::Applied));
        assert_eq!(desk.side(&app(vec![one])), Side::Now);
    }

    #[test]
    fn a_copy_that_never_arrives_says_so_and_can_be_asked_for_again() {
        let one = change("one", "aa");
        let records = ViewVersion::fresh();
        for outcome in [Resolution::Applied, Resolution::Unconfirmed] {
            let mut desk = Desk::default();
            let (read, _) = desk.show(Side::New, &one, records).unwrap();
            assert!(desk.reading());
            desk.finish(&done(read, outcome));
            assert_eq!(desk.error(), Some(LOST));
            assert!(desk.show(Side::New, &one, records).is_some());
        }
    }

    #[test]
    fn only_the_new_pieces_are_marked() {
        let text = |text: &str| json!({"piece": "text", "text": text});
        let now = json!({"piece": "stack", "children": [
            text("a"), {"piece": "row", "children": [text("b")]},
        ]});
        let mut new = json!({"piece": "stack", "children": [
            {"piece": "row", "children": [text("b"), text("c")]}, text("a"),
            {"piece": "card", "children": [text("a")]},
        ]});
        mark_new(&mut new, Some(now.clone()));
        let marked = |piece: &Value| piece["changed"] == true;
        let children = new["children"].as_array().unwrap();
        assert_eq!(
            children.iter().map(marked).collect::<Vec<_>>(),
            [false, false, true],
        );
        assert!(!marked(&children[0]["children"][0]));
        assert!(marked(&children[0]["children"][1]));
        let mut same = now.clone();
        mark_new(&mut same, Some(now.clone()));
        assert_eq!(same, now);
        mark_new(&mut same, None);
        assert_eq!(same, now);
    }

    #[test]
    fn the_app_shows_again_once_its_change_is_gone() {
        let (one, two) = (change("one", "aa"), change("two", "bb"));
        let mut desk = Desk::default();
        desk.show(Side::Code, &one, ViewVersion::fresh());
        assert_eq!(desk.side(&app(vec![one, two.clone()])), Side::Code);
        assert_eq!(desk.side(&app(vec![two])), Side::Now);
        assert_eq!(desk.side(&app(vec![])), Side::Now);
    }

    /// In any order of clicks and answers: a copy on show is one of the
    /// change on show, and at most one decision is under way.
    #[hegel::test(test_cases = 200)]
    fn the_copy_on_show_is_always_of_the_change_on_show(tc: TestCase) {
        let changes = [change("one", "aa"), change("two", "bb")];
        let records = [ViewVersion::fresh(), ViewVersion::fresh()];
        let open = app(changes.to_vec());
        let mut desk = Desk::default();
        let mut sent: Vec<(OperationId, Option<String>)> = Vec::new();
        for _ in 0..tc.draw(gs::integers::<usize>().max_value(24)) {
            let at = tc.draw(gs::integers::<usize>().max_value(1));
            match tc.draw(gs::integers::<u8>().max_value(4)) {
                0 | 1 => {
                    let side = [Side::Now, Side::New, Side::Code, Side::Tests]
                        [tc.draw(gs::integers::<usize>().max_value(3))];
                    let was_deciding = desk.deciding();
                    let ask = desk.show(side, &changes[at], records[at]);
                    assert!(!(was_deciding && ask.is_some()));
                    assert_eq!(desk.side(&open), side);
                    if let Some((id, _)) = ask {
                        sent.push((id, Some(changes[at].revision.clone())));
                    }
                }
                2 => {
                    let was_deciding = desk.deciding();
                    if let Some((id, _)) = desk.publish(&changes[at]) {
                        assert!(!was_deciding);
                        sent.push((id, None));
                    }
                }
                _ if sent.is_empty() => {}
                step => {
                    let index = tc.draw(
                        gs::integers::<usize>().max_value(sent.len() - 1),
                    );
                    let (id, revision) = sent.swap_remove(index);
                    if let Some(revision) = revision.filter(|_| step == 3) {
                        desk.receive(id, &preview(&revision));
                    }
                    let outcome = [
                        Resolution::Applied,
                        Resolution::Rejected("no"),
                        Resolution::Unconfirmed,
                    ][tc.draw(gs::integers::<usize>().max_value(2))];
                    desk.finish(&done(id, outcome));
                }
            }
            for change in &changes {
                if let Some(copy) = desk.copy(change) {
                    assert_eq!(copy.revision, change.revision);
                }
            }
            assert!(!(desk.reading() && desk.deciding()));
            desk = serde_json::from_value(json!(desk)).unwrap();
        }
    }
}
