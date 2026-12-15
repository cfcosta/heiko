//! The options line.
//!
//! | Property | Oracle |
//! | --- | --- |
//! | parse ∘ print is the identity | round trip |
//! | an unknown key fails with pi's message | exact text |

use hegel::{TestCase, generators as gs};
use heiko_codemode_host::options::{self, Options};
use serde_json::json;

#[hegel::composite]
fn options_value(tc: &TestCase) -> (Option<u64>, Option<u64>) {
    let tokens = tc.draw(gs::optional(
        gs::integers::<u64>().max_value(options::MAX_OUTPUT_TOKENS),
    ));
    let timeout = tc.draw(gs::optional(
        gs::integers::<u64>()
            .min_value(1)
            .max_value(options::MAX_TIMEOUT_MS),
    ));
    (tokens, timeout)
}

#[hegel::test]
fn options_line_round_trips(tc: TestCase) {
    let (max_output_tokens, timeout_ms) = tc.draw(options_value());
    let options = Options {
        max_output_tokens,
        timeout_ms,
    };
    // Code that is not blank, so the line has something after it.
    let body: String = tc.draw(gs::text().max_size(40));
    let input = format!("{}\nreturn 1{body}", options.to_line());
    let source = options::parse(&input).expect("a printed line parses");
    assert_eq!(source.options, options);
    assert_eq!(source.code, input);
}

#[hegel::test]
fn options_line_refuses_unknown_keys(tc: TestCase) {
    let key: String = tc.draw(gs::from_regex("[a-z_]{1,12}"));
    tc.assume(key != "max_output_tokens" && key != "timeout_ms");
    let input = format!("-- @options: {}\nreturn 1", json!({ key.clone(): 1 }));
    let error = options::parse(&input).expect_err("unknown keys fail");
    assert_eq!(
        error.0,
        format!(
            "@options only supports `max_output_tokens` and `timeout_ms`; got `{key}`"
        )
    );
}

#[hegel::test(test_cases = 150)]
fn options_line_refuses_out_of_bound_limits(tc: TestCase) {
    let over_tokens = tc
        .draw(gs::integers::<u64>().min_value(options::MAX_OUTPUT_TOKENS + 1));
    let input = format!(
        "-- @options: {{\"max_output_tokens\": {over_tokens}}}\nreturn 1"
    );
    assert!(options::parse(&input).is_err());

    let over_timeout =
        tc.draw(gs::integers::<u64>().min_value(options::MAX_TIMEOUT_MS + 1));
    let input =
        format!("-- @options: {{\"timeout_ms\": {over_timeout}}}\nreturn 1");
    assert!(options::parse(&input).is_err());
}
