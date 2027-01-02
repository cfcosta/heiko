//! Who worked when, as an app reads it: each session's stretches of work in
//! the last day, and the tokens of the last seven days.

use std::collections::BTreeMap;

use heiko_store::Spend;
use serde_json::{Value, json};

use crate::clock;

const DAY: i64 = 24 * 60 * 60;
/// Answers this close together are one stretch of work.
const PAUSE: i64 = 10 * 60;
/// A charge comes at the end of an answer, which took a while to write.
const ANSWER: i64 = 60;
/// The clock an app sees moves in steps, so that a page does not change
/// while nothing happens.
const STEP: i64 = 5 * 60;
const MAX_SESSIONS: usize = 60;
const DAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];

#[derive(Default)]
struct Session {
    agent: String,
    title: Option<String>,
    tokens: u64,
    last: i64,
    spans: Vec<(i64, i64)>,
}

impl Session {
    fn charged(&mut self, at: i64) {
        self.last = self.last.max(at);
        match self.spans.last_mut() {
            Some((_, to)) if at.saturating_sub(*to) <= PAUSE => {
                *to = (*to).max(at)
            }
            _ => self.spans.push((at.saturating_sub(ANSWER), at)),
        }
    }
}

/// Midnight, six days ago: the first of the seven days that are shown.
pub(super) fn since(clock: &dyn clock::Clock) -> i64 {
    let mut at = clock::midnight(clock, clock.now());
    for _ in 0..6 {
        at = clock::midnight(clock, at.saturating_sub(1));
    }
    at
}

fn time(clock: &dyn clock::Clock, at: i64) -> String {
    clock::local(clock, at).chars().skip(11).take(5).collect()
}

/// `spent` in the order it was charged.
pub(super) fn project(
    clock: &dyn clock::Clock,
    names: &BTreeMap<String, &str>,
    spent: &[Spend],
) -> Value {
    let now = clock.now();
    let day_ago = now.saturating_sub(DAY);
    let mut sessions: BTreeMap<&str, Session> = BTreeMap::new();
    let mut days: BTreeMap<String, u64> = BTreeMap::new();
    // Work from the future was charged while the clock was wrong.
    for spend in spent.iter().filter(|spend| spend.at <= now) {
        let Some(name) =
            spend.agent.as_deref().and_then(|agent| names.get(agent))
        else {
            continue;
        };
        *days.entry(clock::day(clock, spend.at)).or_default() += spend.tokens;
        if spend.at < day_ago {
            continue;
        }
        let session = sessions.entry(&spend.run).or_default();
        session.agent = (*name).to_owned();
        session.title.clone_from(&spend.title);
        session.tokens += spend.tokens;
        session.charged(spend.at);
    }
    let step = now.saturating_sub(now.rem_euclid(STEP));
    let shown = sessions.values().map(|s| s.last).fold(step, i64::max);
    let mut listed: Vec<_> = sessions.into_iter().collect();
    listed.sort_by_key(|(_, session)| std::cmp::Reverse(session.last));
    listed.truncate(MAX_SESSIONS);
    let sessions: Vec<_> = listed
        .into_iter()
        .map(|(run, session)| {
            json!({
                "id": run,
                "agent": session.agent,
                "title": session.title.unwrap_or_default(),
                "tokens": session.tokens,
                "last": session.last,
                "last_time": time(clock, session.last),
                "spans": session.spans.iter()
                    .map(|(from, to)| json!({"from": from, "to": to}))
                    .collect::<Vec<_>>(),
            })
        })
        .collect();
    let mut week = Vec::new();
    let mut at = since(clock);
    for _ in 0..7 {
        let date = clock::day(clock, at);
        week.push(json!({
            "day": DAYS[clock::weekday(clock, at)],
            "tokens": days.get(&date).copied().unwrap_or(0),
            "date": date,
        }));
        // A day can have 23 or 25 hours.
        at = clock::midnight(clock, at.saturating_add(DAY + DAY / 2));
    }
    let offset = i64::from(clock.offset(now));
    let hour = day_ago.saturating_add(offset).div_euclid(3600);
    // A day back has 24 whole hours, whatever the clock says.
    let hours: Vec<_> = (1..=24)
        .map(|after| ((hour + after).saturating_mul(3600)) - offset)
        .filter(|at| *at <= shown)
        .map(|at| json!({"at": at, "time": time(clock, at)}))
        .collect();
    json!({
        "now": shown,
        "time": time(clock, shown),
        "sessions": sessions,
        "days": week,
        "hours": hours,
    })
}

#[cfg(test)]
mod tests {
    use hegel::{TestCase, generators as gs};

    use super::*;
    use crate::clock::{Clock, FakeClock};

    /// Saturday, January 2, 2027, at 08:02 UTC.
    const NOW: i64 = 1_798_876_920;
    const HOUR: i64 = 3600;

    fn spend(run: &str, agent: &str, at: i64, tokens: u64) -> Spend {
        Spend {
            run: run.to_owned(),
            agent: Some(agent.to_owned()),
            title: Some(format!("About {run}")),
            at,
            tokens,
        }
    }

    fn names() -> BTreeMap<String, &'static str> {
        [("1".to_owned(), "ceo"), ("2".to_owned(), "writer")].into()
    }

    fn work(clock: &dyn Clock, spent: &[Spend]) -> Value {
        project(clock, &names(), spent)
    }

    fn list<'a>(value: &'a Value, key: &str) -> &'a [Value] {
        value[key].as_array().unwrap()
    }

    fn span(value: &Value) -> (i64, i64) {
        (
            value["from"].as_i64().unwrap(),
            value["to"].as_i64().unwrap(),
        )
    }

    #[test]
    fn answers_close_together_are_one_stretch_of_work() {
        let clock = FakeClock::new(NOW, 0);
        let start = NOW - HOUR;
        let shown = work(
            &clock,
            &[
                spend("a", "1", start, 10),
                spend("a", "1", start + PAUSE, 20),
                spend("a", "1", start + 2 * PAUSE + 1, 30),
            ],
        );
        let session = &list(&shown, "sessions")[0];
        assert_eq!(session["agent"], "ceo");
        assert_eq!(session["title"], "About a");
        assert_eq!(session["tokens"], 60);
        let spans: Vec<_> = list(session, "spans").iter().map(span).collect();
        let second = start + 2 * PAUSE + 1;
        assert_eq!(
            spans,
            [(start - ANSWER, start + PAUSE), (second - ANSWER, second)]
        );
    }

    #[test]
    fn the_last_seven_days_are_there_even_without_work() {
        let clock = FakeClock::new(NOW, 0);
        let shown = work(&clock, &[spend("a", "1", NOW - 2 * DAY, 7)]);
        let days: Vec<_> = list(&shown, "days")
            .iter()
            .map(|day| {
                (
                    day["day"].as_str().unwrap(),
                    day["tokens"].as_u64().unwrap(),
                )
            })
            .collect();
        assert_eq!(
            days,
            [
                ("Sun", 0),
                ("Mon", 0),
                ("Tue", 0),
                ("Wed", 0),
                ("Thu", 7),
                ("Fri", 0),
                ("Sat", 0)
            ]
        );
        assert_eq!(list(&shown, "days")[6]["date"], "2027-01-02");
        // Work of two days ago is in no line of the last day.
        assert!(list(&shown, "sessions").is_empty());
    }

    #[test]
    fn hours_are_whole_where_the_person_is() {
        // India is 5 hours and 30 minutes ahead.
        let clock = FakeClock::new(NOW, 19_800);
        let shown = work(&clock, &[]);
        assert_eq!(shown["time"], "13:30");
        let hours = list(&shown, "hours");
        assert_eq!(hours.len(), 24);
        assert_eq!(hours[0]["time"], "14:00");
        assert_eq!(hours[23]["time"], "13:00");
    }

    #[test]
    fn a_session_without_a_title_or_of_an_agent_that_left() {
        let clock = FakeClock::new(NOW, 0);
        let mut untitled = spend("a", "1", NOW, 1);
        untitled.title = None;
        let mut nobody = spend("b", "1", NOW, 1);
        nobody.agent = None;
        let shown =
            work(&clock, &[untitled, nobody, spend("c", "gone", NOW, 1)]);
        let sessions = list(&shown, "sessions");
        assert_eq!(sessions.len(), 1);
        // An app reads words, never a null.
        assert_eq!(sessions[0]["title"], "");
        assert_eq!(list(&shown, "days")[6]["tokens"], 1);
    }

    /// Found by a test that took all the memory of the computer.
    #[test]
    fn a_clock_that_was_wrong_does_not_stretch_the_day() {
        let later = spend("a", "1", NOW + 9 * 365 * DAY, 5);
        let shown = work(&FakeClock::new(NOW, 0), &[later]);
        assert_eq!(list(&shown, "hours").len(), 24);
        assert!(list(&shown, "sessions").is_empty());
        for now in [-400 * 365 * DAY, 0, i64::MIN, i64::MAX] {
            let shown = work(&FakeClock::new(now, 0), &[]);
            assert!(list(&shown, "hours").len() <= 24, "{now}");
            assert_eq!(list(&shown, "days").len(), 7, "{now}");
        }
    }

    /// Any clock and any stored time, however wrong: what an app reads is
    /// never longer than a day, a week and the work that was done.
    #[hegel::test(test_cases = 300)]
    fn no_clock_makes_it_longer(tc: TestCase) {
        let clock = FakeClock::new(
            tc.draw(gs::integers::<i64>()),
            tc.draw(gs::integers::<i32>().min_value(-14).max_value(14)) * 3600,
        );
        let mut times: Vec<i64> =
            tc.draw(gs::vecs(gs::integers::<i64>()).max_size(20));
        times.sort_unstable();
        let spent: Vec<_> =
            times.iter().map(|at| spend("a", "1", *at, 1)).collect();
        let shown = work(&clock, &spent);
        assert!(list(&shown, "hours").len() <= 24);
        assert_eq!(list(&shown, "days").len(), 7);
        for session in list(&shown, "sessions") {
            assert!(list(session, "spans").len() <= spent.len());
        }
    }

    /// The clocks go from `before` to `after` at `change`.
    struct Changes {
        now: i64,
        change: i64,
        before: i32,
        after: i32,
    }

    impl Clock for Changes {
        fn now(&self) -> i64 {
            self.now
        }

        fn offset(&self, at: i64) -> i32 {
            if at < self.change {
                self.before
            } else {
                self.after
            }
        }
    }

    /// Whoever worked whenever, wherever the clocks change: the week is
    /// seven different days that end today and holds every token since it
    /// began, and the stretches of a session are in order, apart by more
    /// than a pause, and hold every answer.
    #[hegel::test(test_cases = 300)]
    fn every_answer_is_in_one_stretch_and_one_day(tc: TestCase) {
        let hours = || gs::integers::<i32>().min_value(-12).max_value(14);
        let before = tc.draw(hours()) * 3600;
        let shift = tc.draw(gs::integers::<i32>().min_value(-1).max_value(1));
        let within =
            |most: i64| gs::integers::<i64>().min_value(0).max_value(most);
        let clock = Changes {
            now: NOW + tc.draw(within(DAY)),
            change: NOW - tc.draw(within(8 * DAY)),
            before,
            after: before + shift * 3600,
        };
        let first = since(&clock);
        assert_eq!(clock::midnight(&clock, first), first);
        let answers: Vec<(i64, bool)> = tc.draw(
            gs::vecs(gs::tuples!(
                // Some of it from a clock that was ahead.
                within(clock.now - first + DAY),
                gs::booleans()
            ))
            .max_size(40),
        );
        let mut spent: Vec<_> = answers
            .iter()
            .map(|(after, one)| {
                let (run, agent) = if *one { ("a", "1") } else { ("b", "2") };
                spend(run, agent, first + after, 3)
            })
            .collect();
        spent.sort_by_key(|spend| spend.at);
        let shown = work(&clock, &spent);
        spent.retain(|spend| spend.at <= clock.now);

        let days = list(&shown, "days");
        assert_eq!(days.len(), 7);
        let dates: std::collections::BTreeSet<_> = days
            .iter()
            .map(|day| day["date"].as_str().unwrap())
            .collect();
        assert_eq!(dates.len(), 7);
        assert_eq!(days[6]["date"], clock::day(&clock, clock.now));
        let total: u64 =
            days.iter().map(|day| day["tokens"].as_u64().unwrap()).sum();
        assert_eq!(total, 3 * spent.len() as u64);

        for session in list(&shown, "sessions") {
            let spans: Vec<_> =
                list(session, "spans").iter().map(span).collect();
            assert!(spans.iter().all(|(from, to)| from < to));
            assert!(
                spans.windows(2).all(|two| two[1].0 > two[0].1),
                "{spans:?}"
            );
            let recent: Vec<_> = spent
                .iter()
                .filter(|spend| {
                    session["id"] == spend.run.as_str()
                        && spend.at >= clock.now - DAY
                })
                .collect();
            assert_eq!(session["tokens"], 3 * recent.len() as u64);
            for spend in recent {
                let holds = spans
                    .iter()
                    .filter(|(from, to)| (*from..=*to).contains(&spend.at));
                assert_eq!(holds.count(), 1, "{} in {spans:?}", spend.at);
            }
        }
        let now = shown["now"].as_i64().unwrap();
        assert!((clock.now - STEP..=clock.now).contains(&now));
        assert_eq!(list(&shown, "hours").len(), 24);
        assert!(
            list(&shown, "hours")
                .iter()
                .all(|hour| hour["time"].as_str().unwrap().ends_with(":00"))
        );
    }
}
