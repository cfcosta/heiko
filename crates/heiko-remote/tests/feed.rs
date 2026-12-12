//! The feed against a model of what each phone must end up with: the
//! host's whole log, with no message lost, repeated or out of order,
//! whether the phone stays, comes back in time for a replay, or comes
//! back too late and needs a snapshot. Messages go on while a snapshot
//! is asked for and before it is answered.

use std::collections::VecDeque;

use hegel::{Generator, TestCase, generators as gs};
use heiko_remote::{
    Down,
    FeedCursor,
    Payload,
    ReplicaId,
    feed::{Feed, Joined},
};

fn p<T: serde::Serialize + ?Sized>(v: &T) -> Payload {
    Payload::encode_wire(v).unwrap()
}

/// Numbers start here, as they start from the clock on a computer.
const FIRST: u64 = 1_000;
/// A small buffer, so phones fall behind it.
const KEEP: usize = 4;

#[derive(Debug, Default)]
struct Phone {
    /// Its connection, while it has one.
    conn: Option<u32>,
    /// What was sent to it and has not arrived.
    inbox: VecDeque<Down>,
    /// What it applied: the host's log, as far as it got.
    seen: Vec<i64>,
    /// The last message's number it applied.
    last: Option<u64>,
    /// It asked for a snapshot that has not been answered.
    waiting: bool,
    /// Transient messages it got.
    transients: usize,
}

struct Machine {
    feed: Feed<u32>,
    /// What the host sent, in order.
    log: Vec<i64>,
    phones: Vec<Phone>,
    next_conn: u32,
}

impl Machine {
    fn phone(&self, tc: &TestCase) -> usize {
        tc.draw(gs::integers().min_value(0).max_value(self.phones.len() - 1))
    }

    fn arrive(phone: &mut Phone, down: Down) {
        match down {
            Down::Message { seq, body } => {
                assert_eq!(
                    Some(seq),
                    phone.last.map(|last| last + 1),
                    "a message out of order, repeated, or after a gap"
                );
                phone.seen.push(body.decode::<i64>().unwrap());
                phone.last = Some(seq);
            }
            Down::Snapshot { seq, bodies } => {
                let [log]: [Payload; 1] = bodies.try_into().unwrap();
                phone.seen = log.decode().unwrap();
                phone.last = Some(seq);
            }
            Down::Ack { .. }
            | Down::Chunk { .. }
            | Down::ClientReply { .. } => {
                unreachable!("the feed emits only shared app messages")
            }
            // Not part of the log: it takes no number, and a phone that
            // was away never gets it.
            Down::Transient { body } => {
                assert_eq!(body, p("transient"));
                phone.transients += 1;
            }
        }
    }
}

#[hegel::state_machine]
impl Machine {
    /// A transient message goes to the phones taking messages now, and
    /// leaves the numbering alone: the next message follows the last.
    #[rule]
    fn host_sends_transient(&mut self, _tc: TestCase) {
        let (down, to) = self.feed.transient(p("transient"));
        for phone in &mut self.phones {
            if phone.conn.is_some_and(|conn| to.contains(&conn)) {
                phone.inbox.push_back(down.clone());
            }
        }
    }

    #[rule(weight = 3)]
    fn host_sends(&mut self, tc: TestCase) {
        let value: i64 = tc.draw(gs::integers().min_value(0).max_value(99));
        self.log.push(value);
        let (down, to) = self.feed.broadcast(p(&value));
        for phone in &mut self.phones {
            if phone.conn.is_some_and(|conn| to.contains(&conn)) {
                phone.inbox.push_back(down.clone());
            }
        }
    }

    #[rule(weight = 3)]
    fn one_arrives(&mut self, tc: TestCase) {
        let i = self.phone(&tc);
        let phone = &mut self.phones[i];
        let Some(down) = phone.inbox.pop_front() else {
            tc.reject()
        };
        Self::arrive(phone, down);
    }

    #[rule]
    fn host_answers_snapshot(&mut self, tc: TestCase) {
        let i = self.phone(&tc);
        let phone = &mut self.phones[i];
        tc.assume(phone.waiting);
        phone.waiting = false;
        let conn = phone.conn.unwrap();
        let down = self.feed.snapshot(conn, vec![p(&self.log)]).unwrap();
        phone.inbox.push_back(down);
    }

    #[rule]
    fn phone_drops(&mut self, tc: TestCase) {
        let i = self.phone(&tc);
        let phone = &mut self.phones[i];
        let Some(conn) = phone.conn.take() else {
            tc.reject()
        };
        // What was on its way is lost with the connection.
        phone.inbox.clear();
        phone.waiting = false;
        self.feed.leave(conn);
    }

    #[rule]
    fn phone_connects(&mut self, tc: TestCase) {
        let i = self.phone(&tc);
        let phone = &mut self.phones[i];
        tc.assume(phone.conn.is_none());
        let conn = self.next_conn;
        self.next_conn += 1;
        phone.conn = Some(conn);
        match self
            .feed
            .join(conn, phone.last.map(|seq| self.feed.cursor(seq)))
        {
            Joined::Replay(missed) => {
                // A transient message is for who was there: a phone that
                // comes back never gets one it missed.
                assert!(
                    !missed
                        .iter()
                        .any(|down| matches!(down, Down::Transient { .. })),
                    "a transient message replayed: {missed:?}"
                );
                phone.inbox.extend(missed)
            }
            Joined::NeedSnapshot => phone.waiting = true,
        }
    }

    /// The host answers a snapshot to a phone that takes messages
    /// already, as a snapshot asked twice: it starts over from it, and
    /// misses nothing after.
    #[rule]
    fn host_answers_a_snapshot_again(&mut self, tc: TestCase) {
        let i = self.phone(&tc);
        let phone = &mut self.phones[i];
        let Some(conn) = phone.conn else { tc.reject() };
        tc.assume(!phone.waiting);
        let down = self.feed.snapshot(conn, vec![p(&self.log)]).unwrap();
        phone.inbox.push_back(down);
    }

    /// A phone comes back with a number the host never gave, as one
    /// from a computer whose clock was ahead: it gets a snapshot.
    #[rule]
    fn phone_comes_back_from_ahead(&mut self, tc: TestCase) {
        let i = self.phone(&tc);
        let ahead = tc.draw(gs::integers::<u64>().min_value(1).max_value(9));
        let seq = self.feed.seq();
        let phone = &mut self.phones[i];
        tc.assume(phone.conn.is_none());
        let conn = self.next_conn;
        self.next_conn += 1;
        phone.conn = Some(conn);
        let joined = self.feed.join(conn, Some(self.feed.cursor(seq + ahead)));
        assert_eq!(
            joined,
            Joined::NeedSnapshot,
            "it was given what it had not"
        );
        phone.waiting = true;
    }

    /// Whatever a phone applied is the start of the host's log, and its
    /// number says how far into it.
    #[invariant(always_run)]
    fn phones_follow_the_log(&self, _tc: TestCase) {
        for phone in &self.phones {
            assert_eq!(phone.seen[..], self.log[..phone.seen.len()]);
            if let Some(last) = phone.last {
                assert_eq!(last, FIRST + phone.seen.len() as u64);
            }
        }
    }

    /// A connected phone with nothing on its way and no snapshot owed
    /// has all of it.
    #[invariant(always_run)]
    fn settled_phones_have_everything(&self, _tc: TestCase) {
        for phone in &self.phones {
            if phone.conn.is_some() && phone.inbox.is_empty() && !phone.waiting
            {
                assert_eq!(phone.seen, self.log);
            }
        }
    }
}

#[hegel::test(test_cases = 300)]
fn every_phone_ends_with_the_whole_log(tc: TestCase) {
    let phones: usize = tc.draw(gs::integers().min_value(1).max_value(3));
    let machine = Machine {
        feed: Feed::keeping(FIRST, KEEP),
        log: Vec::new(),
        phones: (0..phones).map(|_| Phone::default()).collect(),
        next_conn: 0,
    };
    hegel::stateful::machine(machine).steps(60).run(tc);
}

/// A phone that comes back with `last` gets a replay exactly when it
/// had the last message or the feed still holds every one after it,
/// and the replay is those messages, numbered `last + 1` to the last.
/// Otherwise it needs a snapshot. The numbers it comes back with sit
/// at the edges: the feed's start, the oldest message held, the last
/// one, one past it, and a number no host gave.
#[hegel::test(test_cases = 1000)]
fn a_returning_phone_gets_a_snapshot_only_when_it_must(tc: TestCase) {
    let after: u64 = tc.draw(gs::integers().min_value(0).max_value(50));
    let keep: usize = tc.draw(gs::integers().min_value(0).max_value(6));
    let sent: u64 = tc.draw(gs::integers().min_value(0).max_value(12));
    let mut feed = Feed::<u32>::keeping(after, keep);
    for n in 0..sent {
        feed.broadcast(p(&n));
    }
    let seq = feed.seq();
    let held = sent.min(keep as u64);
    let last: Option<u64> = tc.draw(hegel::one_of!(
        gs::just(None),
        gs::integers::<u64>()
            .min_value(after.saturating_sub(2))
            .max_value(seq + 2)
            .map(Some),
        gs::sampled_from(vec![
            Some(seq),
            Some(seq - held),
            Some((seq - held).saturating_sub(1)),
            Some(u64::MAX),
        ]),
    ));

    let same_feed = tc.draw(gs::booleans());
    let feed_id = if same_feed {
        feed.id()
    } else {
        ReplicaId::random()
    };
    let cursor = last.map(|seq| FeedCursor { feed: feed_id, seq });
    let joined = feed.join(0, cursor);

    let must_replay = same_feed
        && last.is_some_and(|l| l == seq || (l < seq && seq - l <= held));
    if must_replay {
        let l = last.unwrap();
        let missed: Vec<Down> = (l + 1..=seq)
            .map(|seq| Down::Message {
                seq,
                body: p(&(seq - after - 1)),
            })
            .collect();
        assert_eq!(joined, Joined::Replay(missed));
    } else {
        assert_eq!(joined, Joined::NeedSnapshot);
    }
}
