# Cargo's one-binary layout can compile an integration test file zero
# times if its module declaration disappears. Check selection, too.
# Name cross-layer contracts explicitly so another test in the module
# cannot conceal their removal or exclusion from the default profile.
.["rust-suites"] as $suites |
[
  ["heiko-ai", "^call::tests::replay_and_charges_follow_the_trace$"],
  ["heiko-ai", "^call::tests::acknowledgement_output_and_loss_each_block_replay_on_both_routes$"],
  ["heiko-ai", "^retry::attempt::"],
  ["heiko-ai", "^retry::quota::"],
  ["heiko-ai", "^http::tests::"],
  ["heiko-ai", "^ws::io::connection::tests::"],
  ["heiko-ai", "^ws::io::driver::queue::tests::"],
  ["heiko-ai", "^ws::io::driver::request::tests::successful_continuations_agree_with_a_full_conversion$"],
  ["heiko-ai", "^ws::io::driver::request::tests::batching_preserves_order_and_terminal_usage_at_the_queue_bound$"],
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
  ["heiko-ai::tests", "^chatgpt_fallback::identical_responses_failures_have_the_same_delivery_and_retry_rights$"],
  ["heiko-ai::tests", "^http_stream::the_first_terminal_owns_the_entire_http_attempt$"],
  ["heiko-ai::tests", "^http_stream::a_started_sse_turn_can_never_dispatch_another_request$"],
  ["heiko-ai::tests", "^http_stream::faults::"],
  ["heiko-ai::tests", "^http_stream::churn::"],
  ["heiko-ai::tests", "^http_stream::deadline::"],
  ["heiko-ai::tests", "^sse_and_oauth::the_same_usage_survives_every_terminal_path$"],
  ["heiko-ai::tests", "^sse_and_oauth::framing::"],
  ["heiko-ai::tests", "^google_interactions::indexed_arguments_cannot_move_to_another_google_step$"],
  ["heiko-ai::tests", "^openrouter::"],
  ["heiko-agent", "^runner::history::tests::"],
  ["heiko-agent", "^runner::respond::tests::a_ready_stream_yields_to_cancellation$"],
  ["heiko-agent", "^runner::respond::tests::a_queued_steer_can_interrupt_a_ready_stream$"],
  ["heiko-agent::tests", "^plugin::side_ask_tests::side_asks_follow_the_attempt_model$"],
  ["heiko-agent::tests", "^plugin::side_ask_tests::a_broken_terminal_still_bills_the_side_request_and_main_turn_once$"],
  ["heiko-agent::tests", "^plugin::side_ask_tests::cancellation_in_the_poll_that_opens_a_session_prevents_dispatch$"],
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
