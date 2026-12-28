//! Nearest-rank percentiles in microseconds, calculated after timing.
//! Each measured run contributes one first turn, even if it shared a socket.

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
    // The executable verifies every offered turn. A wrong answer fails
    // the entire trial before reporting any throughput.
    if let Ok(limit) = std::env::var("SLO_US") {
        let us = limit.parse::<u64>().expect("SLO_US must be microseconds");
        let target = Duration::from_micros(us);
        let good = runs
            .iter()
            .flatten()
            .filter(|s| s.complete <= target)
            .count();
        let ns = metrics["wall_ns"]
            .as_u64()
            .expect("wall time in nanoseconds");
        metrics["slo_us"] = json!(us);
        metrics["on_time"] = json!(good);
        metrics["on_time_per_second"] = json!(good as f64 * 1e9 / ns as f64);
    }
    metrics["first_turn"] = summary(runs.iter().filter_map(|run| run.first()));
    metrics["later_turns"] =
        summary(runs.iter().flat_map(|run| run.iter().skip(1)));
    metrics
}
