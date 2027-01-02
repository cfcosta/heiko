//! What a press changed in an app, and the step that pressed it (ADR
//! 0093). An app names a record on a page, a card, a table's row or a
//! timeline's entry. The host compares how the records are drawn before
//! and after a press, so no app has to report its own changes.

use std::collections::BTreeSet;

use heiko_agent::tool::RunId;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{Label, Page, Piece, View};
use crate::client_surface::canonical_digest;

/// The tool call a command came from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Step {
    pub run: RunId,
    pub call: String,
}

/// A record on the page that draws it. `title` is the first words drawn,
/// because `record` is an opaque key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Place {
    pub page: Label,
    pub record: Label,
    pub title: String,
}

/// One press.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Change {
    pub at: i64,
    pub page: Label,
    pub by: super::Editor,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub records: Vec<Place>,
}

/// The records one press may be said to change.
pub const MAX_CHANGED: usize = 8;
/// The presses an app remembers.
pub const MAX_CHANGES: usize = 64;
const MAX_TITLE: usize = 80;

/// A record as one page draws it.
struct Drawn<'a> {
    record: &'a Label,
    /// It has the page to itself, as in an editor.
    whole_page: bool,
    title: String,
    /// All that shows, without the actions behind it: an app may put a
    /// counter or a version in a button's arguments.
    content: String,
}

impl Drawn<'_> {
    fn sight(&self, page: &Page) -> Sight {
        Sight(
            short(self.record),
            short((&page.title, self.whole_page)),
            short(&self.content),
        )
    }
}

fn strip(value: &mut Value) {
    match value {
        Value::Object(map) => {
            for key in ["action", "args", "record", "records"] {
                map.remove(key);
            }
            map.values_mut().for_each(strip);
        }
        Value::Array(list) => list.iter_mut().for_each(strip),
        _ => (),
    }
}

fn shown(parts: &impl Serialize) -> String {
    let mut value = serde_json::to_value(parts).unwrap_or_default();
    strip(&mut value);
    value.to_string()
}

fn first_words<'a>(pieces: impl IntoIterator<Item = &'a Piece>) -> String {
    fn words(piece: &Piece) -> Option<&str> {
        let own = match piece {
            Piece::Heading { text } => text.as_str(),
            Piece::Text { text }
            | Piece::Mono { text }
            | Piece::Badge { text, .. } => text,
            Piece::Prose { markdown } => markdown,
            Piece::Title { text, .. } | Piece::Item { title: text, .. } => text,
            Piece::Button { label, .. }
            | Piece::Tile { label, .. }
            | Piece::Metric { label, .. }
            | Piece::Switch { label, .. } => label.as_str(),
            Piece::Disclosure { title, .. } => title.as_str(),
            Piece::Row { children }
            | Piece::Stack { children }
            | Piece::Card { children, .. } => {
                return children.iter().find_map(words);
            }
            _ => return None,
        };
        own.lines().map(str::trim).find(|line| !line.is_empty())
    }
    pieces
        .into_iter()
        .find_map(words)
        .unwrap_or_default()
        .chars()
        .take(MAX_TITLE)
        .collect()
}

fn visit<'a>(piece: &'a Piece, under: &str, out: &mut Vec<Drawn<'a>>) {
    let mut each = |children: &'a [Piece], under: &str| {
        for child in children {
            visit(child, under, out);
        }
    };
    match piece {
        Piece::Row { children }
        | Piece::Stack { children }
        | Piece::Disclosure { children, .. }
        | Piece::Drawer { children, .. } => each(children, under),
        Piece::Card { children, record } => {
            if let Some(record) = record {
                out.push(Drawn {
                    record,
                    whole_page: false,
                    title: first_words(children),
                    content: shown(&(under, children)),
                });
            }
            for child in children {
                visit(child, under, out);
            }
        }
        Piece::Item {
            title,
            record,
            children,
            ..
        } => {
            if let Some(record) = record {
                out.push(Drawn {
                    record,
                    whole_page: false,
                    title: title.lines().next().unwrap_or_default().to_owned(),
                    content: shown(&(under, piece)),
                });
            }
            for child in children {
                visit(child, under, out);
            }
        }
        Piece::Table { rows, records, .. } => {
            for (at, row) in rows.iter().enumerate() {
                if let Some(record) = records.get(at) {
                    out.push(Drawn {
                        record,
                        whole_page: false,
                        title: first_words(row),
                        content: shown(&(under, row)),
                    });
                }
                for cell in row {
                    visit(cell, under, out);
                }
            }
        }
        Piece::Details { rows } => {
            for row in rows {
                visit(&row.value, under, out);
            }
        }
        // The column says where a card stands: moving one changes it.
        Piece::Board { columns } => {
            for column in columns {
                each(&column.items, column.title.as_str());
            }
        }
        Piece::Timeline { items } => {
            for item in items {
                if let Some(record) = &item.record {
                    out.push(Drawn {
                        record,
                        whole_page: false,
                        title: item.title.as_str().to_owned(),
                        content: shown(&(under, item)),
                    });
                }
                for child in &item.children {
                    visit(child, under, out);
                }
            }
        }
        _ => (),
    }
}

impl Page {
    fn drawn(&self) -> Vec<Drawn<'_>> {
        let mut out = Vec::new();
        if let Some(record) = &self.record {
            out.push(Drawn {
                record,
                whole_page: true,
                title: first_words([&self.body]),
                content: shown(&self.body),
            });
        }
        for piece in std::iter::once(&self.body).chain(&self.aside) {
            visit(piece, "", &mut out);
        }
        out
    }

    /// The records the page draws one by one, with their names. A page
    /// that shows one record is not among them.
    pub fn named_records(&self) -> impl Iterator<Item = (&Label, String)> {
        self.drawn()
            .into_iter()
            .filter(|drawn| !drawn.whole_page)
            .map(|drawn| (drawn.record, drawn.title))
    }

    /// The records the page draws, in order.
    pub fn records(&self) -> impl Iterator<Item = &Label> {
        self.drawn().into_iter().map(|drawn| drawn.record)
    }
}

/// How an app's records were last drawn. An editor takes the place of the
/// list it came from, and a long list shows a part of itself. A record
/// that comes back is compared with the last time it was on show.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Seen(Vec<Sight>);

/// Short digests, because an app can hold many records.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Sight(String, String, String);

const MAX_SEEN: usize = 512;

fn short(value: impl Serialize) -> String {
    let mut digest = canonical_digest(value);
    digest.truncate(12);
    digest
}

impl Seen {
    pub fn of(view: &View) -> Self {
        let mut seen = Self::default();
        seen.note(view);
        seen
    }

    /// Remembers how `view` draws its records.
    pub fn note(&mut self, view: &View) {
        for page in view.pages() {
            for drawn in page.drawn() {
                let sight = drawn.sight(page);
                self.0
                    .retain(|old| (&old.0, &old.1) != (&sight.0, &sight.1));
                self.0.push(sight);
            }
        }
        let old = self.0.len().saturating_sub(MAX_SEEN);
        self.0.drain(..old);
    }

    /// The records a press on the page `pressed` of `old` changed, now that
    /// the app draws `new`. That page comes first, and each record is named
    /// once.
    ///
    /// Another filter or another part of a list also shows records for the
    /// first time. Nothing says that they are new, so a record counts as
    /// added only when it is the only such one, and when it did not move up
    /// to fill a place at the end of its list.
    pub fn press(
        &mut self,
        old: &View,
        new: &View,
        pressed: &Label,
    ) -> Vec<Place> {
        self.note(old);
        let mut pages: Vec<&Page> = new.pages().iter().collect();
        pages.sort_by_key(|page| page.title != *pressed);
        let mut named = BTreeSet::new();
        let mut added = BTreeSet::new();
        let mut changed = Vec::new();
        for page in pages {
            let drawn = page.drawn();
            let now: BTreeSet<_> = drawn.iter().map(|d| d.record).collect();
            let lost = old
                .pages()
                .iter()
                .filter(|was| was.title == page.title)
                .flat_map(Page::records)
                .any(|record| !now.contains(record));
            let last = drawn.len().saturating_sub(1);
            for (at, record) in drawn.into_iter().enumerate() {
                let Sight(id, place, content) = record.sight(page);
                let is_new = !self.0.iter().any(|sight| sight.0 == id);
                let otherwise = self.0.iter().any(|sight| {
                    (&sight.0, &sight.1) == (&id, &place) && sight.2 != content
                });
                if is_new {
                    added.insert(record.record);
                    if lost && at == last {
                        continue;
                    }
                } else if !otherwise {
                    continue;
                }
                if named.insert(record.record) {
                    changed.push((
                        is_new,
                        Place {
                            page: page.title.clone(),
                            record: record.record.clone(),
                            title: record.title,
                        },
                    ));
                }
            }
        }
        changed.retain(|(is_new, _)| !is_new || added.len() == 1);
        self.note(new);
        changed
            .into_iter()
            .map(|(_, place)| place)
            .take(MAX_CHANGED)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use hegel::{TestCase, generators as gs};
    use serde_json::{Value, json};

    use super::*;

    fn view(pages: Value) -> View {
        serde_json::from_value(json!({"title": "CRM", "pages": pages})).unwrap()
    }

    fn row(name: &str, stage: &str) -> Value {
        json!([
            {"piece": "button", "label": name, "action": "edit",
             "args": {"id": name}},
            {"piece": "badge", "text": stage},
        ])
    }

    fn table(rows: &[(&str, &str)]) -> Value {
        json!({
            "piece": "table", "head": ["Company", "Stage"],
            "rows": rows.iter().map(|(n, s)| row(n, s)).collect::<Vec<_>>(),
            "records": rows.iter().map(|(n, _)| n).collect::<Vec<_>>(),
        })
    }

    fn list(rows: &[(&str, &str)]) -> View {
        view(json!([{"title": "All", "body": table(rows)}]))
    }

    fn label(text: &str) -> Label {
        text.to_owned().try_into().unwrap()
    }

    fn names(new: &View, old: &View) -> Vec<String> {
        Seen::default()
            .press(old, new, &label("All"))
            .into_iter()
            .map(|place| place.record.as_str().to_owned())
            .collect()
    }

    #[test]
    fn a_press_changes_the_row_it_rewrote_and_the_one_it_added() {
        let old = list(&[("orbit", "Lead"), ("acme", "Won")]);
        let moved = list(&[("orbit", "Proposal"), ("acme", "Won")]);
        assert_eq!(names(&moved, &old), ["orbit"]);
        let added =
            list(&[("lua", "Lead"), ("orbit", "Lead"), ("acme", "Won")]);
        assert_eq!(names(&added, &old), ["lua"]);
        assert_eq!(names(&old, &old), Vec::<String>::new());
        let place = &Seen::default().press(&old, &moved, &label("All"))[0];
        assert_eq!((place.page.as_str(), &*place.title), ("All", "orbit"));
    }

    #[test]
    fn another_part_of_a_list_is_no_change() {
        let old = list(&[("a", "Lead"), ("b", "Lead")]);
        let next = list(&[("c", "Lead"), ("d", "Lead")]);
        assert!(names(&next, &old).is_empty());
        // Removing `a` pulls `c` in at the end.
        let removed = list(&[("b", "Lead"), ("c", "Lead")]);
        assert!(names(&removed, &old).is_empty());
        // Adding `z` to a full list pushes `b` out.
        let added = list(&[("z", "Lead"), ("a", "Lead")]);
        assert_eq!(names(&added, &old), ["z"]);
    }

    /// An editor hides the list. Only a save changes the record.
    #[test]
    fn saving_an_editor_changes_the_record_and_leaving_it_does_not() {
        let list = |stage| list(&[("a", stage), ("b", "Won")]);
        let editor = view(json!([{"title": "All", "record": "a", "body": {
            "piece": "input", "id": "stage", "initial": "Lead",
        }}]));
        let press = |seen: &mut Seen, old: &View, new: &View| {
            seen.press(old, new, &label("All")).len()
        };
        let mut seen = Seen::of(&list("Lead"));
        assert_eq!(press(&mut seen, &list("Lead"), &editor), 0);
        assert_eq!(press(&mut seen, &editor, &list("Lead")), 0);
        assert_eq!(press(&mut seen, &list("Lead"), &editor), 0);
        let saved = seen.press(&editor, &list("Won"), &label("All"));
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].record.as_str(), "a");
    }

    #[test]
    fn a_part_of_a_list_that_comes_back_is_no_change() {
        let first = list(&[("a", "Lead"), ("b", "Lead")]);
        let next = list(&[("c", "Lead")]);
        let mut seen = Seen::of(&first);
        assert!(seen.press(&first, &next, &label("All")).is_empty());
        assert!(seen.press(&next, &first, &label("All")).is_empty());
    }

    #[test]
    fn a_card_changes_when_it_moves_to_another_column() {
        let board = |first: &[&str], second: &[&str]| {
            let cards = |ids: &[&str]| {
                ids.iter()
                    .map(|id| {
                        json!({"piece": "card", "record": id, "children": [
                            {"piece": "heading", "text": id},
                        ]})
                    })
                    .collect::<Vec<_>>()
            };
            view(
                json!([{"title": "All", "body": {"piece": "board", "columns": [
                    {"title": "Lead", "items": cards(first)},
                    {"title": "Won", "items": cards(second)},
                ]}}]),
            )
        };
        let old = board(&["a", "b"], &[]);
        assert_eq!(names(&board(&["b"], &["a"]), &old), ["a"]);
    }

    #[test]
    fn what_a_button_carries_is_no_change() {
        let page = |version: u32| {
            view(json!([{"title": "All", "body": {
                "piece": "card", "record": "a", "children": [{
                    "piece": "button", "label": "Save", "action": "save",
                    "args": {"version": version},
                }],
            }}]))
        };
        assert!(names(&page(2), &page(1)).is_empty());
    }

    #[test]
    fn the_page_of_the_press_names_the_record() {
        let pages = |stage| {
            view(json!([
                {"title": "All", "body": table(&[("a", stage)])},
                {"title": "Due", "body": table(&[("a", stage)])},
            ]))
        };
        let changed =
            Seen::default().press(&pages("Lead"), &pages("Won"), &label("Due"));
        assert_eq!(changed.len(), 1);
        assert_eq!(changed[0].page.as_str(), "Due");
    }

    /// Whatever a press does to a list: a record drawn as before is never
    /// named, one drawn otherwise always is, and none is named twice.
    #[hegel::test(test_cases = 300)]
    fn only_what_is_drawn_otherwise_is_named(tc: TestCase) {
        const IDS: [&str; 6] = ["a", "b", "c", "d", "e", "f"];
        const STAGES: [&str; 3] = ["Lead", "Proposal", "Won"];
        let draw = |tc: &TestCase| -> Vec<(&str, &str)> {
            IDS.iter()
                .filter_map(|id| {
                    let stage = tc.draw(gs::integers::<usize>().max_value(3));
                    STAGES.get(stage).map(|stage| (*id, *stage))
                })
                .collect()
        };
        let (before, after) = (draw(&tc), draw(&tc));
        let named = names(&list(&after), &list(&before));
        let unique: BTreeSet<_> = named.iter().collect();
        assert_eq!(unique.len(), named.len());
        assert!(named.len() <= MAX_CHANGED);
        for (id, stage) in &after {
            let was = before.iter().find(|(other, _)| other == id);
            let is_named = named.iter().any(|name| name == id);
            match was {
                Some((_, old)) => assert_eq!(is_named, old != stage, "{id}"),
                None if is_named => {
                    let gained = after
                        .iter()
                        .filter(|(id, _)| {
                            before.iter().all(|(other, _)| other != id)
                        })
                        .count();
                    assert_eq!(gained, 1);
                }
                None => (),
            }
        }
    }
}
