//! Cost-from-usage properties. Oracle: pi's `calculateCost`
//! (`packages/ai/src/models.ts:1187-1203`) and `applyServiceTierPricing`
//! (`packages/ai/src/api/openai-responses.ts:382-393`), which
//! `heiko_ai::cost` ports; see that module's doc comment for the formula.
//!
//! `RELATIVE_EPSILON` bounds the floating-point error from reassociating
//! sums of `rate * tokens` terms in a different order (e.g.
//! `cost(a) + cost(b)` sums per-field products in one order,
//! `cost(a + b)` in another). Doubles carry about 15-17 significant
//! decimal digits, so an epsilon of `1e-9` relative to the larger side
//! leaves ample room for a handful of reordered additions while still
//! catching a real formula bug (which is usually off by a constant
//! factor, not a rounding hair).

use hegel::{
    TestCase,
    generators::{self as gs, Generator as _, PrintableGenerator},
};
use heiko_ai::{
    cost,
    message::Usage,
    model::{self, Model, ServiceTier},
};
use heiko_testing::generators;

const RELATIVE_EPSILON: f64 = 1e-9;

/// A model with no long-context tier, so any combination of token counts
/// stays in the same (only) pricing tier. Used by properties that are
/// not about the tier switch itself.
fn untiered_model() -> &'static Model {
    let m = model::find("gpt-4o").expect("gpt-4o is in the table");
    assert!(
        m.pricing.long_context.is_none(),
        "gpt-4o must stay untiered for this test to be valid"
    );
    m
}

/// A model with a long-context tier, for the tier-switch tests.
fn tiered_model() -> &'static Model {
    let m = model::find("gpt-5.5").expect("gpt-5.5 is in the table");
    assert!(
        m.pricing.long_context.is_some(),
        "gpt-5.5 must have a tier for this test to be valid"
    );
    m
}

fn assert_close(actual: f64, expected: f64, what: &str) {
    let scale = actual.abs().max(expected.abs()).max(1.0);
    let diff = (actual - expected).abs();
    assert!(
        diff <= RELATIVE_EPSILON * scale,
        "{what}: {actual} vs {expected} (diff {diff}, allowed {})",
        RELATIVE_EPSILON * scale
    );
}

/// Any service tier. `ServiceTier` is `heiko-ai`'s own type, so drawn
/// values print through Debug.
fn service_tier() -> impl PrintableGenerator<ServiceTier> {
    gs::sampled_from(vec![
        ServiceTier::Default,
        ServiceTier::Flex,
        ServiceTier::PriorityOrFast,
    ])
    .print_as_debug()
}

/// Any model in the table.
fn any_model() -> impl PrintableGenerator<&'static Model> {
    gs::sampled_from(model::models().iter().collect::<Vec<_>>())
        .print_as_debug()
}

/// A usage for `model`. For a model with a long-context tier, half the
/// time the request's total input sits within three tokens of the
/// threshold, split at random across its three parts: the tier switch is
/// where a pricing bug hides.
fn usage_for(model: &'static Model) -> impl PrintableGenerator<Usage> {
    // Usage is heiko's own type, so its drawn values print through Debug.
    usage_for_unprinted(model).print_as_debug()
}

#[hegel::composite]
fn usage_for_unprinted(tc: &TestCase, model: &'static Model) -> Usage {
    let near = model
        .pricing
        .long_context
        .filter(|_| tc.draw(gs::booleans()))
        .map(|long| long.input_tokens_above);
    let (input, cache_read, cache_write) = match near {
        Some(threshold) => {
            let offset =
                tc.draw(gs::integers::<i64>().min_value(-3).max_value(3));
            let total = threshold.saturating_add_signed(offset);
            let a = tc.draw(gs::integers::<u64>().max_value(total));
            let b = tc.draw(gs::integers::<u64>().max_value(total - a));
            (a, b, total - a - b)
        }
        None => {
            let tokens = || gs::integers::<u64>().max_value(1 << 30);
            (tc.draw(tokens()), tc.draw(tokens()), tc.draw(tokens()))
        }
    };
    let output = tc.draw(gs::integers::<u64>().max_value(1 << 30));
    Usage {
        input,
        output,
        cache_read,
        cache_write,
        reasoning: Some(output),
        total_tokens: input + output + cache_read + cache_write,
        cost: Default::default(),
    }
}

fn add(a: &Usage, b: &Usage) -> Usage {
    Usage {
        input: a.input + b.input,
        output: a.output + b.output,
        cache_read: a.cache_read + b.cache_read,
        cache_write: a.cache_write + b.cache_write,
        reasoning: None,
        total_tokens: a.total_tokens + b.total_tokens,
        cost: Default::default(),
    }
}

/// How many tokens each part of a usage may have so that two usages, and
/// their sum, stay in `model`'s base tier: a sixth of the threshold, as
/// three parts of two usages add up to at most the threshold.
fn within_base_tier(model: &Model) -> u64 {
    model
        .pricing
        .long_context
        .map_or(1 << 30, |long| long.input_tokens_above / 6)
}

/// **Cost is additive:** `cost(a) + cost(b) == cost(a + b)` for two
/// usages of the same model and the same tier (`testing.md`'s `heiko-ai`
/// property inventory), on a model with a long-context tier too. Each
/// part is bounded by [`within_base_tier`], so "same tier" holds by
/// construction rather than by `tc.assume`.
#[hegel::test(test_cases = 500)]
fn cost_is_additive_within_a_tier(tc: TestCase) {
    let model = tc.draw(
        gs::sampled_from(vec![untiered_model(), tiered_model()])
            .print_as_debug(),
    );
    let tier = tc.draw(service_tier());
    let max = within_base_tier(model);
    let a = tc.draw(generators::usage_with_max_tokens(max));
    let b = tc.draw(generators::usage_with_max_tokens(max));

    let cost_a = cost::cost(model, &a, tier);
    let cost_b = cost::cost(model, &b, tier);
    let cost_sum = cost::cost(model, &add(&a, &b), tier);

    assert_close(cost_a.input + cost_b.input, cost_sum.input, "input");
    assert_close(cost_a.output + cost_b.output, cost_sum.output, "output");
    assert_close(
        cost_a.cache_read + cost_b.cache_read,
        cost_sum.cache_read,
        "cache_read",
    );
    assert_close(
        cost_a.cache_write + cost_b.cache_write,
        cost_sum.cache_write,
        "cache_write",
    );
    assert_close(cost_a.total + cost_b.total, cost_sum.total, "total");
}

/// A usage whose input parts are small, up to eight tokens each, so that
/// adding it to a usage just under a model's threshold may tip the sum
/// over it.
#[hegel::composite]
fn small_usage(tc: &TestCase) -> Usage {
    let tokens = || gs::integers::<u64>().max_value(8);
    let (input, cache_read, cache_write, output) =
        (tc.draw(tokens()), tc.draw(tokens()), tc.draw(tokens()), {
            tc.draw(gs::integers::<u64>().max_value(1 << 30))
        });
    Usage {
        input,
        output,
        cache_read,
        cache_write,
        reasoning: None,
        total_tokens: input + output + cache_read + cache_write,
        cost: Default::default(),
    }
}

/// `a ≤ b` field by field, on the four priced token counts.
fn at_most(a: &Usage, b: &Usage) -> bool {
    a.input <= b.input
        && a.output <= b.output
        && a.cache_read <= b.cache_read
        && a.cache_write <= b.cache_write
}

/// `less ≤ more`, give or take the rounding [`RELATIVE_EPSILON`] allows.
fn assert_at_most(less: f64, more: f64, what: &str) {
    let scale = less.abs().max(more.abs()).max(1.0);
    assert!(
        less <= more + RELATIVE_EPSILON * scale,
        "{what}: {less} is more than {more}"
    );
}

/// **Cost is monotone and superadditive over the real model table:** for
/// every model and service tier, more tokens never cost less, and one
/// request costs at least as much as two requests that split its tokens
/// between them, `cost(a + b) ≥ cost(a) + cost(b)`. Across a tier switch
/// this holds only while every long-context rate is at least its base
/// rate, so the property guards edits to the pricing data. Half the
/// usages sit within three tokens of the threshold, and half the second
/// usages are a few tokens, so the sum often tips over the threshold.
#[hegel::test(test_cases = 1000)]
fn cost_is_monotone_and_superadditive_over_the_model_table(tc: TestCase) {
    let model = tc.draw(any_model());
    let tier = tc.draw(service_tier());
    let a = tc.draw(usage_for(model));
    let b = if tc.draw(gs::booleans()) {
        tc.draw(small_usage().print_as_debug())
    } else {
        tc.draw(usage_for(model))
    };
    let sum = add(&a, &b);
    assert!(at_most(&a, &sum) && at_most(&b, &sum));

    let cost_a = cost::cost(model, &a, tier);
    let cost_b = cost::cost(model, &b, tier);
    let cost_sum = cost::cost(model, &sum, tier);

    for (part, whole) in [(&cost_a, &cost_sum), (&cost_b, &cost_sum)] {
        assert_at_most(part.input, whole.input, "monotone input");
        assert_at_most(part.output, whole.output, "monotone output");
        assert_at_most(
            part.cache_read,
            whole.cache_read,
            "monotone cache_read",
        );
        assert_at_most(
            part.cache_write,
            whole.cache_write,
            "monotone cache_write",
        );
        assert_at_most(part.total, whole.total, "monotone total");
    }
    assert_at_most(
        cost_a.total + cost_b.total,
        cost_sum.total,
        "superadditive total",
    );
}

#[test]
fn extreme_cache_counters_cannot_wrap_back_to_the_base_rate() {
    let usage = Usage {
        input: 1,
        cache_read: u64::MAX,
        cache_write: 7,
        output: 1000,
        ..Usage::default()
    };
    let model = tiered_model();
    let tier = model.pricing.long_context.as_ref().unwrap();
    let cost = cost::cost(model, &usage, ServiceTier::Default);
    assert_close(cost.output, tier.output / 1000.0, "long-context output");
    assert_close(cost.input, tier.input / 1_000_000.0, "long-context input");
}

#[test]
fn extreme_usage_preserves_cache_percentages_and_saturates_totals() {
    assert_eq!(Usage::default().cache_read_percent(), None);
    for (read, write, new, pct) in [
        (u64::MAX, 0, 0, 100),
        (u64::MAX, 0, u64::MAX, 50),
        (u64::MAX, u64::MAX, u64::MAX, 33),
        (0, 0, u64::MAX, 0),
    ] {
        let usage = Usage {
            cache_read: read,
            cache_write: write,
            input: new,
            output: 1,
            ..Default::default()
        };
        assert_eq!(usage.cache_read_percent(), Some(pct));
        assert_eq!(usage.input_tokens(), u64::MAX);
        assert_eq!(usage.counted_tokens(), u64::MAX);
    }
}
