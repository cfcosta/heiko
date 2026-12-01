//! The outbox against what it means: what is pending is every request
//! numbered after the last one the computer took, and saying it took
//! requests is a max, so acknowledgements in any order, repeated or
//! stale, leave the same outbox as the largest of them alone.
//!
//! The model holds for acknowledgements of requests the phone made:
//! one for a number it has not given yet removes nothing, and the
//! request that later takes that number stays pending.

use hegel::{Generator, TestCase, generators as gs};
use heiko_remote::{Payload, Up, outbox::Outbox};

fn p(v: u64) -> Payload {
    Payload::encode_wire(&v).unwrap()
}

#[derive(Debug, Clone)]
enum Step {
    Push,
    /// The computer took every request up to this many before the
    /// last one pushed: it says so only of requests it was sent.
    Taken(u64),
}

hegel::pretty_print_as_debug!(Step);

/// The ids an outbox would send again.
fn ids(outbox: &Outbox) -> Vec<u64> {
    outbox.pending().filter_map(|up| up.id()).collect()
}

/// Steps whose acknowledgements fall on the last request, on one
/// before it, on one taken already, or below the first.
fn steps() -> impl hegel::generators::PrintableGenerator<Vec<Step>> {
    gs::vecs(hegel::one_of!(
        gs::just(Step::Push),
        gs::integers::<u64>()
            .min_value(0)
            .max_value(14)
            .map(Step::Taken),
        gs::just(Step::Taken(u64::MAX)),
    ))
    .max_size(30)
}

/// What is pending is `{i : after < i ≤ last, i > max taken}`, in order,
/// with each request's body as it was pushed.
#[hegel::test(test_cases = 500)]
fn pending_is_what_came_after_the_largest_ack(tc: TestCase) {
    let after: u64 = tc.draw(gs::integers().min_value(0).max_value(1_000));
    let steps = tc.draw(steps());
    let mut outbox = Outbox::new(after);
    let mut last = after;
    let mut taken: Option<u64> = None;
    for step in &steps {
        match *step {
            Step::Push => {
                let up = outbox.push(p(last));
                last += 1;
                assert_eq!(
                    up,
                    Up::Up {
                        id: last,
                        body: p(last - 1),
                    }
                );
            }
            Step::Taken(back) => {
                let id = last.saturating_sub(back);
                outbox.taken(id);
                taken = taken.max(Some(id));
            }
        }
        let pending: Vec<u64> = (after + 1..=last)
            .filter(|i| taken.is_none_or(|taken| *i > taken))
            .collect();
        assert_eq!(ids(&outbox), pending);
        assert_eq!(outbox.len(), pending.len());
        assert_eq!(outbox.is_empty(), pending.is_empty());
        for up in outbox.pending() {
            let Up::Up { id, body } = up else {
                unreachable!("outbox only emits Up::Up");
            };
            assert_eq!(body, p(id - 1));
        }
    }
}

/// `taken(a); taken(b)` leaves the outbox `taken(max a b)` does, for
/// either order: the acknowledgements join as a max.
#[hegel::test(test_cases = 500)]
fn acknowledging_requests_is_a_max(tc: TestCase) {
    let after: u64 = tc.draw(gs::integers().min_value(0).max_value(1_000));
    let pushed: u64 = tc.draw(gs::integers().min_value(0).max_value(10));
    let ack = || {
        gs::integers::<u64>()
            .min_value(after.saturating_sub(2))
            .max_value(after + pushed + 2)
    };
    let a = tc.draw(ack());
    let b = tc.draw(ack());
    let mut outbox = Outbox::new(after);
    for n in 0..pushed {
        outbox.push(p(n));
    }

    let mut both = outbox.clone();
    both.taken(a);
    both.taken(b);
    let mut flipped = outbox.clone();
    flipped.taken(b);
    flipped.taken(a);
    let mut max = outbox.clone();
    max.taken(a.max(b));
    let mut again = max.clone();
    again.taken(a.max(b));

    assert_eq!(ids(&both), ids(&max));
    assert_eq!(ids(&flipped), ids(&max));
    assert_eq!(ids(&again), ids(&max), "an ack twice is an ack once");
}
