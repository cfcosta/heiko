//! Model and pricing table checks.
//!
//! Example tests, allowed by `testing.md`'s "Model and pricing table"
//! row: the table is a hand-maintained, finite data set, not a
//! computation with a property to state.

use std::collections::HashSet;

use heiko_ai::model::{self, Model};

/// Every model has a positive context window and output limit, an
/// output limit that fits inside the context window, and non-negative
/// prices.
#[test]
fn every_model_has_sane_limits_and_prices() {
    for m in model::models() {
        assert!(m.context_window > 0, "{}: context_window is 0", m.id);
        assert!(m.max_output > 0, "{}: max_output is 0", m.id);
        assert!(
            m.max_output <= m.context_window,
            "{}: max_output {} exceeds context_window {}",
            m.id,
            m.max_output,
            m.context_window
        );
        for (label, price) in [
            ("input", m.pricing.input),
            ("output", m.pricing.output),
            ("cache_read", m.pricing.cache_read),
            ("cache_write", m.pricing.cache_write),
        ] {
            assert!(
                price >= 0.0,
                "{}: {label} price {price} is negative",
                m.id
            );
        }
        if let Some(tier) = &m.pricing.long_context {
            for (label, price) in [
                ("tier input", tier.input),
                ("tier output", tier.output),
                ("tier cache_read", tier.cache_read),
                ("tier cache_write", tier.cache_write),
            ] {
                assert!(
                    price >= 0.0,
                    "{}: {label} price {price} is negative",
                    m.id
                );
            }
        }
    }
}

/// Ids are unique and the table is sorted by id, so a diff of the
/// vendored data is reviewable and `find` can assume no duplicates.
#[test]
fn ids_are_unique_and_sorted() {
    let ids: Vec<&str> =
        model::models().iter().map(|m| m.id.as_str()).collect();
    let unique: HashSet<&str> = ids.iter().copied().collect();
    assert_eq!(unique.len(), ids.len(), "duplicate model id in {ids:?}");

    let mut sorted = ids.clone();
    sorted.sort();
    assert_eq!(ids, sorted, "models() is not sorted by id");
}

/// `withOpenAiLongContextPricing` (generate-models.ts:413-425): every
/// model's long-context tier multiplies its base rate by x2 input, x1.5
/// output, x2 cache read, x2 cache write, active above 272,000 input
/// tokens. Checked over the whole table, which is finite.
#[test]
fn every_long_context_tier_applies_pis_multipliers() {
    let tiered: Vec<&Model> = model::models()
        .iter()
        .filter(|m| m.pricing.long_context.is_some())
        .collect();
    assert!(
        tiered.iter().any(|m| m.id == "gpt-5.5"),
        "gpt-5.5 has a long-context tier"
    );
    for m in tiered {
        let base = &m.pricing;
        let tier = base.long_context.unwrap();
        assert_eq!(tier.input_tokens_above, 272_000, "{}", m.id);
        // Prices are rounded to a millionth of a dollar, as pi rounds them.
        for (label, got, want) in [
            ("input", tier.input, base.input * 2.0),
            ("output", tier.output, base.output * 1.5),
            ("cache_read", tier.cache_read, base.cache_read * 2.0),
            ("cache_write", tier.cache_write, base.cache_write * 2.0),
        ] {
            assert!(
                (got - want).abs() <= 5e-7,
                "{} {label}: {got} vs {want}",
                m.id
            );
        }
    }
}

/// The vendored file parses, and every model it lists with
/// `tool_call: true` (other than the one excluded id) made it into
/// [`model::models`]. A future refresh that silently drops a model, or
/// stops reporting `tool_call`, fails this test instead of shrinking the
/// catalog unnoticed.
#[test]
fn every_tool_call_model_in_vendored_data_is_in_the_table() {
    let vendored: serde_json::Value =
        serde_json::from_str(include_str!("../data/models-dev-openai.json"))
            .expect("vendored models.dev snapshot is valid JSON");
    let models = vendored["models"].as_object().expect("models is an object");
    assert!(!models.is_empty(), "vendored snapshot has no models");

    let overrides: serde_json::Value =
        serde_json::from_str(include_str!("../data/openai-overrides.json"))
            .expect("overrides file is valid JSON");
    let excluded: HashSet<&str> = overrides["excludedIds"]["ids"]
        .as_array()
        .expect("excludedIds.ids is an array")
        .iter()
        .map(|v| v.as_str().expect("id is a string"))
        .collect();

    let expected_ids: HashSet<&str> = models
        .iter()
        .filter(|(_, v)| v["tool_call"].as_bool() == Some(true))
        .map(|(id, _)| id.as_str())
        .filter(|id| !excluded.contains(id))
        .collect();

    let actual_ids: HashSet<&str> =
        model::models().iter().map(|m| m.id.as_str()).collect();

    assert_eq!(
        actual_ids, expected_ids,
        "models() disagrees with the vendored data filtered the same way"
    );
}

#[test]
fn each_model_takes_its_own_efforts() {
    for model in model::models() {
        assert_eq!(model.reasoning, !model.efforts.is_empty(), "{}", model.id);
        assert!(
            model.efforts.windows(2).all(|pair| pair[0] < pair[1]),
            "{} lists its efforts lowest first",
            model.id
        );
    }
}

/// The effort table is ordered and reads back: each effort's name parses
/// to itself, on the wire too, [`ReasoningEffort::ALL`] runs lowest first
/// in the order efforts compare, and every model's efforts, as well as a
/// model the table does not know, are a strictly increasing part of it.
/// Exhaustive: the efforts and the models are finite.
#[test]
fn the_effort_table_is_ordered_and_reads_back() {
    use heiko_ai::responses::request::ReasoningEffort;
    for effort in ReasoningEffort::ALL {
        assert_eq!(ReasoningEffort::parse(effort.as_str()), Some(effort));
        assert_eq!(
            serde_json::to_value(effort).unwrap(),
            effort.as_str(),
            "{effort:?} is spelled one way"
        );
    }
    assert_eq!(ReasoningEffort::parse("extra"), None);
    assert!(
        ReasoningEffort::ALL
            .windows(2)
            .all(|pair| pair[0] < pair[1]),
        "ALL is lowest first"
    );
    let ids = model::models().iter().map(|m| m.id.as_str());
    for id in ids.chain(["no-such-model"]) {
        let efforts = model::efforts(id);
        assert!(
            efforts.windows(2).all(|pair| pair[0] < pair[1]),
            "{id} lists its efforts lowest first, once each"
        );
        assert!(
            efforts.iter().all(|e| ReasoningEffort::ALL.contains(e)),
            "{id} takes only known efforts"
        );
    }
    assert!(!model::efforts("no-such-model").is_empty());
}
