//! A person can point at records of an app in a message to its agent
//! (ADR 0093). They follow the text, one line each, so the agent reads
//! which app, page and record is meant, and a client can draw them.

use serde::{Deserialize, Serialize};

use super::{AppId, Label};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct About {
    pub app: AppId,
    pub page: Label,
    pub record: Label,
    /// How the app names the record.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub title: String,
}

impl About {
    pub fn name(&self) -> &str {
        if self.title.is_empty() {
            self.record.as_str()
        } else {
            &self.title
        }
    }
}

const MAX_ABOUT: usize = 8;

const OPEN: &str = "<about>";
const CLOSE: &str = "</about>";

/// Points at one more record. A second press on a record takes it out, and
/// the oldest one makes room for one too many.
pub fn point_at(records: &mut Vec<About>, about: About) {
    let same =
        |old: &About| (&old.app, &old.record) == (&about.app, &about.record);
    if let Some(at) = records.iter().position(same) {
        records.remove(at);
        return;
    }
    if records.len() >= MAX_ABOUT {
        records.remove(0);
    }
    records.push(about);
}

/// `text` with the records it is about after it.
pub fn write_about(text: &str, records: &[About]) -> String {
    let mut out = text.trim_end().to_owned();
    for (at, record) in records.iter().enumerate() {
        out.push_str(if at == 0 { "\n\n" } else { "\n" });
        let record = serde_json::to_string(record).unwrap_or_default();
        out.push_str(&format!("{OPEN}{record}{CLOSE}"));
    }
    out
}

/// The person's own words, and the records after them.
pub fn read_about(message: &str) -> (&str, Vec<About>) {
    let mut text = message.trim_end();
    let mut records = Vec::new();
    while records.len() < MAX_ABOUT {
        let (rest, line) = text.rsplit_once('\n').unwrap_or(("", text));
        let record = line
            .strip_prefix(OPEN)
            .and_then(|line| line.strip_suffix(CLOSE))
            .and_then(|record| serde_json::from_str(record).ok());
        let Some(record) = record else {
            break;
        };
        records.push(record);
        text = rest.trim_end();
    }
    if records.is_empty() {
        return (message, records);
    }
    records.reverse();
    (text, records)
}

#[cfg(test)]
mod tests {
    use hegel::{TestCase, generators as gs};

    use super::*;

    fn about(record: &str, title: &str) -> About {
        About {
            app: "customers".to_owned().try_into().unwrap(),
            page: "Customers".to_owned().try_into().unwrap(),
            record: record.to_owned().try_into().unwrap(),
            title: title.into(),
        }
    }

    #[test]
    fn a_message_without_records_stays_as_it_was_written() {
        for text in ["", "  Hello \n", "<about>x</about>", "a <about>{}"] {
            assert_eq!(read_about(text), (text, Vec::new()));
        }
    }

    #[test]
    fn the_agent_reads_which_record_is_meant() {
        let message =
            write_about("Remind me", &[about("customer-2", "Orbit Freight")]);
        assert_eq!(
            message,
            "Remind me\n\n<about>{\"app\":\"customers\",\"page\":\"Customers\",\
             \"record\":\"customer-2\",\"title\":\"Orbit Freight\"}</about>"
        );
    }

    #[hegel::test(test_cases = 200)]
    fn a_press_points_at_a_record_and_the_next_one_takes_it_out(tc: TestCase) {
        let presses =
            tc.draw(gs::vecs(gs::integers::<u8>().max_value(11)).max_size(30));
        let mut records = Vec::new();
        let mut model: Vec<u8> = Vec::new();
        for press in presses {
            point_at(&mut records, about(&format!("customer-{press}"), ""));
            if let Some(at) = model.iter().position(|old| *old == press) {
                model.remove(at);
            } else {
                model.push(press);
                if model.len() > MAX_ABOUT {
                    model.remove(0);
                }
            }
            let expected: Vec<_> = model
                .iter()
                .map(|id| about(&format!("customer-{id}"), ""))
                .collect();
            assert_eq!(records, expected);
        }
    }

    #[hegel::test(test_cases = 200)]
    fn what_is_written_is_read_back(tc: TestCase) {
        let text = tc.draw(gs::text().max_size(40));
        let titles =
            tc.draw(gs::vecs(gs::text().max_size(12)).max_size(MAX_ABOUT));
        let records: Vec<_> = titles
            .iter()
            .enumerate()
            .map(|(at, title)| about(&format!("customer-{at}"), title))
            .collect();
        let message = write_about(&text, &records);
        let (said, read) = read_about(&message);
        assert_eq!(read, records);
        assert_eq!(said.trim_end(), text.trim_end());
    }
}
