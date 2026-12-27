//! Nearest-rank percentiles in microseconds, calculated after timing.
//! Each session contributes one first turn, even if it shared a socket.

use std::time::Duration;

use serde_json::{Value, json};

pub struct Sample {
    pub first_text: Option<Duration>,
    pub complete: Duration,
}

fn distribution(mut times: Vec<Duration>) -> Value {
    if times.is_empty() {
        return Value::Null;
    }
    times.sort_unstable();
    let nth = |p: usize| times[(times.len() * p).div_ceil(100) - 1].as_micros();
    json!({"p50":nth(50),"p95":nth(95),"p99":nth(99),"max":nth(100)})
}

fn summary<'a>(turns: impl Iterator<Item = &'a Sample>) -> Value {
    let mut first = Vec::new();
    let mut complete = Vec::new();
    for turn in turns {
        if let Some(ttft) = turn.first_text {
            first.push(ttft);
        }
        complete.push(turn.complete);
    }
    json!({"count":complete.len(),"ttft_us":distribution(first),"turn_us":distribution(complete)})
}

pub fn report(mut metrics: Value, runs: &[Vec<Sample>]) -> Value {
    let all = summary(runs.iter().flatten());
    metrics
        .as_object_mut()
        .unwrap()
        .extend(all.as_object().unwrap().clone());
    metrics["first_turn"] = summary(runs.iter().filter_map(|run| run.first()));
    metrics["later_turns"] =
        summary(runs.iter().flat_map(|run| run.iter().skip(1)));
    metrics
}
