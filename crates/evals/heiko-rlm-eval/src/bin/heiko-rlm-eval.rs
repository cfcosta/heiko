//! Runs the recursive-language-model evaluation against a real model and
//! prints a table per task, size and arm. It costs money.

use std::{path::PathBuf, process::ExitCode, sync::Arc};

use heiko_ai::{
    chatgpt::{AccountId, ChatGpt, Store},
    client::OpenAi,
    llm::Llm,
};
use heiko_rlm_eval::{
    access,
    arm::Arm,
    metrics,
    runner::{self, Config},
    task::Kind,
};

const USAGE: &str = "\
heiko-rlm-eval: long-context tasks (Recursive Language Models, arXiv
2512.24601) under four arms: plain (coding tools), codemode (tools.infer at
its default limits), codemode_wide (limits raised) and rlm (limits raised and
the paper's strategy in the instructions). It makes real model calls.

Usage: heiko-rlm-eval [options]

  --task NAME       count, top, needle, docs (repeat, or comma-separated)
  --arm NAME        plain, codemode, codemode_wide, rlm
  --lines N         input sizes in lines (repeat, or comma-separated;
                    default 1000,6000)
  --trials N        repetitions (default 1)
  --model ID        the model (default: gpt-5.5)
  --budget-usd USD  stop once this much is spent
  --json PATH       also write every trial and summary to PATH
  --chatgpt ID      use this ChatGPT account's plan
  --max-turns N     turns a run may take (default 40)
  --docs DIR        the documents for the docs task (default: docs)
  --work DIR        where inputs are made (default: the temp dir)
  --help            print this
";

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("heiko-rlm-eval: {error}");
            ExitCode::FAILURE
        }
    }
}

struct Options {
    kinds: Vec<Kind>,
    arms: Vec<Arm>,
    sizes: Vec<usize>,
    trials: u32,
    max_turns: u32,
    model: Option<String>,
    budget: Option<f64>,
    json: Option<PathBuf>,
    chatgpt: Option<AccountId>,
    work: Option<PathBuf>,
    docs: Option<PathBuf>,
    help: bool,
}

fn parse(mut args: impl Iterator<Item = String>) -> Result<Options, String> {
    let mut options = Options {
        kinds: Vec::new(),
        arms: Vec::new(),
        sizes: Vec::new(),
        trials: 1,
        max_turns: 40,
        model: None,
        budget: None,
        json: None,
        chatgpt: None,
        work: None,
        docs: None,
        help: false,
    };
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or(format!("{arg} takes a value"));
        match arg.as_str() {
            "--task" => {
                for name in value()?.split(',') {
                    options.kinds.push(
                        Kind::parse(name.trim())
                            .ok_or(format!("no task {name:?}"))?,
                    );
                }
            }
            "--arm" => {
                for name in value()?.split(',') {
                    options.arms.push(
                        Arm::parse(name.trim())
                            .ok_or(format!("no arm {name:?}"))?,
                    );
                }
            }
            "--lines" => {
                for n in value()?.split(',') {
                    options.sizes.push(
                        n.trim().parse::<usize>().map_err(|e| e.to_string())?,
                    );
                }
            }
            "--trials" => {
                options.trials = value()?
                    .parse()
                    .map_err(|e: std::num::ParseIntError| e.to_string())?
            }
            "--max-turns" => {
                options.max_turns = value()?
                    .parse()
                    .map_err(|e: std::num::ParseIntError| e.to_string())?
            }
            "--model" => options.model = Some(value()?),
            "--budget-usd" => {
                let usd = value()?.parse::<f64>().map_err(|e| e.to_string())?;
                if !usd.is_finite() || usd <= 0.0 {
                    return Err("--budget-usd must be more than zero".into());
                }
                options.budget = Some(usd);
            }
            "--json" => options.json = Some(value()?.into()),
            "--chatgpt" => {
                let id = value()?;
                options.chatgpt = Some(
                    AccountId::parse(&id)
                        .ok_or(format!("{id:?} is not an account id"))?,
                );
            }
            "--work" => options.work = Some(value()?.into()),
            "--docs" => options.docs = Some(value()?.into()),
            "--help" | "-h" => options.help = true,
            other => {
                return Err(format!("unknown argument {other:?}; see --help"));
            }
        }
    }
    Ok(options)
}

#[allow(
    clippy::disallowed_methods,
    reason = "the process's entry point runs its async work here (ADR 0028)"
)]
fn run() -> Result<(), String> {
    let Options {
        kinds,
        arms,
        sizes,
        trials,
        max_turns,
        model,
        budget,
        json,
        chatgpt,
        work,
        docs,
        help,
    } = parse(std::env::args().skip(1))?;
    if help {
        print!("{USAGE}");
        return Ok(());
    }
    let access = access::resolve(chatgpt, access::config_dir().as_deref())
        .ok_or("no model access: sign in with ChatGPT in heiko, or pass --chatgpt ID")?;
    let work = work.unwrap_or_else(std::env::temp_dir);
    std::fs::create_dir_all(&work).map_err(|e| e.to_string())?;
    let root = tempfile::Builder::new()
        .prefix("heiko-rlm-eval-")
        .tempdir_in(&work)
        .map_err(|e| e.to_string())?;
    let mut config = Config::new(
        model.unwrap_or_else(|| access::DEFAULT_MODEL.into()),
        root.path(),
    );
    if !kinds.is_empty() {
        config.kinds = kinds;
    }
    if !arms.is_empty() {
        config.arms = arms;
    }
    if !sizes.is_empty() {
        config.sizes = sizes;
    }
    if let Some(docs) = docs {
        config.docs = docs;
    }
    config.trials = trials;
    config.max_turns = max_turns;
    config.budget_usd = budget;

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    let llm: Arc<dyn Llm> = {
        let _guard = runtime.enter();
        Arc::new(OpenAi::chatgpt(
            ChatGpt::new(
                Store::open(&access.store).map_err(|e| e.to_string())?,
            ),
            access.account.clone(),
        ))
    };
    eprintln!(
        "{} trials on {} through {}; budget {}",
        config.planned(),
        config.model,
        access.label(),
        budget.map_or_else(|| "none".to_owned(), |usd| format!("${usd:.2}")),
    );
    let mut progress = |t: &metrics::Trial| {
        eprintln!(
            "{} {} {} #{}: {} (answer {:?}, expected {}; {} turns, {} infer, ${:.4}, {:.0}s, {})",
            t.kind.name(),
            t.lines,
            t.arm.name(),
            t.trial,
            if t.score.exact { "ok" } else { "wrong" },
            t.score.answer,
            t.expected,
            t.run.turns,
            t.run.infer_calls,
            t.run.cost_usd,
            t.run.wall_ms as f64 / 1000.0,
            t.run.stop,
        );
    };
    let report = runtime
        .block_on(runner::evaluate(&config, llm, &mut progress))
        .map_err(|e| e.to_string())?;
    print!("{}", metrics::table(&report.summaries));
    println!("spent ${:.4}", report.spent_usd);
    if let Some(why) = &report.stopped {
        println!("stopped early: {why}");
    }
    if let Some(path) = &json {
        std::fs::write(
            path,
            serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use hegel::generators as gs;

    use super::*;

    fn parse_budget(arg: &str) -> Result<Option<f64>, String> {
        parse(["--budget-usd".to_owned(), arg.to_owned()].into_iter())
            .map(|opts| opts.budget)
    }

    #[test]
    fn budget_usd_rejects_non_positive_and_non_finite_values() {
        for bad in ["-1", "-0.0", "0", "0.0", "NaN", "inf", "-inf", "infinity"]
        {
            assert!(parse_budget(bad).is_err(), "expected error for {bad:?}");
        }
        assert_eq!(parse_budget("2.5").unwrap(), Some(2.5));
    }

    #[hegel::test(test_cases = 200)]
    fn budget_usd_accepts_iff_finite_and_positive(tc: hegel::TestCase) {
        let usd =
            tc.draw(gs::floats::<f64>().allow_nan(true).allow_infinity(true));
        let parsed = parse_budget(&usd.to_string());
        if usd.is_finite() && usd > 0.0 {
            let got =
                parsed.expect("finite positive budget must parse").unwrap();
            assert!(got.is_finite() && got > 0.0);
        } else {
            assert!(
                parsed.is_err(),
                "non-positive or non-finite {usd} must be rejected"
            );
        }
    }
}
