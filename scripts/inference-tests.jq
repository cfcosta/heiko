# Cargo's one-binary layout can compile an integration test file zero
# times if its module declaration disappears. Check selection, too.
.["rust-suites"] as $suites |
[
  ["heiko-ai", "^call::tests::"],
  ["heiko-ai", "^retry::attempt::"],
  ["heiko-ai", "^retry::quota::"],
  ["heiko-ai", "^http::tests::"],
  ["heiko-ai", "^ws::io::connection::tests::"],
  ["heiko-ai", "^ws::io::driver::queue::tests::"],
  ["heiko-ai", "^ws::io::driver::request::tests::"],
  ["heiko-ai", "^refusal::"],
  ["heiko-ai", "^sse::tests::"],
  ["heiko-ai", "^wire_json::tests::"],
  ["heiko-ai", "^wire_json::encode::tests::"],
  ["heiko-ai", "^responses::input::tests::"],
  ["heiko-ai", "^client::fallback::"],
  ["heiko-ai", "^admission::tests::"],
  ["heiko-ai::tests", "^event::"],
  ["heiko-ai::tests", "^retry::"],
  ["heiko-ai::tests", "^responses_input::"],
  ["heiko-ai::tests", "^responses_request::"],
  ["heiko-ai::tests", "^responses_stream::"],
  ["heiko-ai::tests", "^continuation::"],
  ["heiko-ai::tests", "^lane::"],
  ["heiko-ai::tests", "^pool::"],
  ["heiko-ai::tests", "^transport::"],
  ["heiko-ai::tests", "^ws_connection::"],
  ["heiko-ai::tests", "^chatgpt_transport::"],
  ["heiko-ai::tests", "^chatgpt_fallback::"],
  ["heiko-ai::tests", "^http_stream::[^:]+$"],
  ["heiko-ai::tests", "^http_stream::faults::"],
  ["heiko-ai::tests", "^http_stream::churn::"],
  ["heiko-ai::tests", "^http_stream::deadline::"],
  ["heiko-ai::tests", "^sse_and_oauth::[^:]+$"],
  ["heiko-ai::tests", "^sse_and_oauth::framing::"],
  ["heiko-ai::tests", "^google_interactions::"],
  ["heiko-ai::tests", "^openrouter::"],
  ["heiko-agent", "^runner::history::tests::"],
  ["heiko-agent", "^runner::respond::tests::"],
  ["heiko-agent::tests", "^plugin::side_ask_tests::"],
  ["heiko-agent::tests", "^plugin::backoff_rollback_and_rewrite_charge_every_attempt_once$"],
  ["heiko-agent::tests", "^agent_loop::"],
  ["heiko-agent::tests", "^retry::"],
  ["heiko-agent::tests", "^transport::[^:]+$"],
  ["heiko-agent::tests", "^transport::sse::"],
  ["heiko-chatgpt", "."],
  ["heiko-google", "."],
  ["heiko-openrouter", "."],
  ["heiko-testing::scripted", "."]
] |
[
  .[] as [$suite, $pattern] |
  select(
    any(($suites[$suite].testcases // {}) | to_entries[];
      .value.ignored == false and .value.kind == "test" and
      .value["filter-match"].status == "matches" and
      (.key | test($pattern))
    ) | not
  ) |
  "\($suite) \($pattern)"
] |
if length == 0 then "Inference test groups selected"
else error("Missing inference tests in " + join(", "))
end
