//! The pieces a page about a team at work is made of (ADR 0098).

use heiko_agent::tool::RunId;
use heiko_ui_data::assets::Icon;
use serde::{Deserialize, Serialize};

use super::{AppId, Label, Tone};

/// What stands before a line to recognize it by.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Face {
    /// An agent, by name.
    Agent(Label),
    /// An app, by title.
    App(Label),
    Icon(IconName),
    Number(u16),
}

/// An icon that heiko has. The author hears about any other name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct IconName(String);

impl TryFrom<String> for IconName {
    type Error = String;

    fn try_from(name: String) -> Result<Self, Self::Error> {
        if Icon::named(&name).is_some() {
            return Ok(Self(name));
        }
        let known: Vec<_> = Icon::ALL.into_iter().map(Icon::name).collect();
        Err(format!(
            "There is no icon \"{name}\". Use one of {}",
            known.join(", ")
        ))
    }
}

/// A line under a tile's text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Note {
    pub text: Label,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub face: Option<Face>,
}

/// A place in heiko an app may lead to. Going there changes nothing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Destination {
    /// Where the person adds a repository, and signs in to GitHub.
    Repositories,
    Phones,
    /// Where the person connects other tools.
    Plugins,
    Models,
    Issues,
    ActiveWork,
    /// The chat with an agent, by name.
    Agent(Label),
    App(AppId),
    Session(RunId),
}

/// Who did what when: a line for each agent, along the same time.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Lanes {
    pub from: f64,
    pub to: f64,
    #[serde(default)]
    pub ticks: Vec<Tick>,
    pub rows: Vec<Lane>,
    /// What the share at the end of each line is of.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub share: Option<Label>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tick {
    pub at: f64,
    pub label: Label,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Lane {
    pub title: Label,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub face: Option<Face>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(default)]
    pub spans: Vec<Span>,
    /// From 0 to 100.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub share: Option<u8>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Span {
    pub from: f64,
    pub to: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<Label>,
    #[serde(default)]
    pub tone: Tone,
}

impl Lanes {
    pub(super) fn check(&self) -> Result<(), &'static str> {
        let Self {
            from,
            to,
            ticks,
            rows,
            ..
        } = self;
        if !(from.is_finite() && to.is_finite() && from < to) {
            return Err("Lanes need a \"from\" that comes before \"to\"");
        }
        if !(1..=24).contains(&rows.len()) || ticks.len() > 12 {
            return Err("Lanes have 1 to 24 rows and at most 12 ticks");
        }
        let inside = |at: f64| (*from..=*to).contains(&at);
        if !ticks.iter().all(|tick| inside(tick.at)) {
            return Err("A tick is outside the lanes");
        }
        for row in rows {
            if row.spans.len() > 48 {
                return Err("A lane has at most 48 spans");
            }
            if row.share.is_some_and(|share| share > 100) {
                return Err("A lane's share is from 0 to 100");
            }
            let fits = |span: &Span| {
                inside(span.from) && inside(span.to) && span.from <= span.to
            };
            if !row.spans.iter().all(fits) {
                return Err("A span is outside the lanes, or ends too early");
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use hegel::{TestCase, generators as gs};
    use serde_json::json;

    use super::*;

    fn lanes(ticks: &[i32], spans: &[(i32, i32)], share: u8) -> Lanes {
        let ticks: Vec<_> = ticks
            .iter()
            .map(|at| json!({"at": at, "label": "now"}))
            .collect();
        let spans: Vec<_> = spans
            .iter()
            .map(|(from, to)| json!({"from": from, "to": to}))
            .collect();
        serde_json::from_value(json!({
            "from": 0, "to": 10, "ticks": ticks,
            "rows": [{"title": "ceo", "spans": spans, "share": share}],
        }))
        .unwrap()
    }

    #[test]
    fn lanes_hold_their_own_time_only() {
        assert!(lanes(&[0, 10], &[(0, 10), (3, 3)], 100).check().is_ok());
        assert!(lanes(&[11], &[], 0).check().is_err());
        assert!(lanes(&[], &[(-1, 2)], 0).check().is_err());
        assert!(lanes(&[], &[(4, 3)], 0).check().is_err());
        assert!(lanes(&[], &[], 101).check().is_err());
        assert!(lanes(&[0; 13], &[], 0).check().is_err());
        assert!(lanes(&[], &[(1, 2); 49], 0).check().is_err());
        let mut empty = lanes(&[], &[], 0);
        empty.rows.clear();
        assert!(empty.check().is_err());
        let mut endless = lanes(&[], &[], 0);
        endless.to = f64::INFINITY;
        assert!(endless.check().is_err());
    }

    #[hegel::test(test_cases = 300)]
    fn lanes_are_taken_when_all_of_them_is_inside(tc: TestCase) {
        let at = || gs::integers::<i32>().min_value(-2).max_value(12);
        let ticks = tc.draw(gs::vecs(at()).max_size(3));
        let spans = tc.draw(gs::vecs(gs::tuples!(at(), at())).max_size(3));
        let inside = |at: &i32| (0..=10).contains(at);
        let fits = ticks.iter().all(inside)
            && spans
                .iter()
                .all(|(from, to)| inside(from) && inside(to) && from <= to);
        assert_eq!(lanes(&ticks, &spans, 50).check().is_ok(), fits);
    }
}
