# heiko-suggestions

Each workspace has its own follow-up suggestions (ADR 0063).
At the end of a run the plugin saves the last messages, a summary of
the tool calls and the final answer in the owner's store. A five-second
timer checks for new requests. It asks the model for suggestions after
the run ends and charges the cost to the plugin.

The sidebar shows the pending count. Suggestions stay out of the inbox
(ADR 0075). In an empty composer, Tab accepts the latest prompt as a
draft. On the Suggestions page, choose Put in composer to edit a prompt
and select a checkout before sending. Starting a run with that prompt
marks the suggestion as taken. Dismiss skips it and Suggest again asks
for a new set.

`src/plugin.luau` has the hooks, the tick, the page and its actions;
`src/suggest.luau` cuts the conversation down, writes the request with
its rules, and keeps the list.

`heiko-plugin test plugins/heiko-suggestions` loads the plugin as heiko
does and runs its Luau tests.
