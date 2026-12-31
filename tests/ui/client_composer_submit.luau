-- Revision-bound composer Send and Save controls (#339).
local heiko = require("heiko")
local t = heiko.test
local ui = require("ui")
local fixtures = require("fixtures")
local count_kind = ui.count_events
local first_event = ui.first_event
local composer_text = ui.composer_text
local write_composer = ui.write_composer
local click_button = ui.click_button
local require_client_root = ui.assert_default_root

t.screen("client_composer_submit_new_run_existing_run_reject_retry_and_idempotency", function(app)
	app:desktop()
	fixtures.seed_alpha_beta(app)
	app:seed_run({
		id = "run-a",
		title = "Alpha run",
		owner = "personal",
		status = "waiting",
		prompt = "Initial prompt",
	})
	app:open("client-conversations")
	require_client_root(app)
	click_button(app, "New run")
	app:assert_route("NewRun")

	-- Empty draft does not emit NewRun.
	app:take_events()
	app:click("composer-submit")
	t.equal(count_kind(app:take_events(), "NewRun"), 0, "empty draft must not launch")

	-- Submit on NewRun emits one NewRun; immediate second click is idempotent.
	write_composer(app, "Launch task v1")
	app:take_events()
	app:click("composer-submit")
	app:click("composer-submit")
	local events = app:take_events()
	t.equal(count_kind(events, "NewRun"), 1, "double-activate must emit at most one NewRun")
	local launched = assert(first_event(events, "NewRun"), "missing NewRun event")
	t.equal(launched.owner, nil, "a personal request cannot supply an agent identity")
	t.equal(launched.prompt, "Launch task v1")

	-- Reject -> edit -> retry emits the edited revision.
	app:host_update({
		LaunchFailed = {
			request = launched.request,
			error = "Runner busy",
		},
	})
	write_composer(app, "Launch task v2")
	app:take_events()
	app:click("composer-submit")
	local retry_events = app:take_events()
	t.equal(count_kind(retry_events, "NewRun"), 1)
	local retried = assert(first_event(retry_events, "NewRun"))
	t.equal(retried.owner, nil)
	t.equal(retried.prompt, "Launch task v2")

	-- Existing run submit emits Say to exact target run.
	app:open("client-conversations")
	click_button(app, "Alpha run", 244)
	app:assert_route('Run(RunId("run-a"))')
	write_composer(app, "Follow up on run-a")
	app:take_events()
	app:click("composer-submit")
	local say_events = app:take_events()
	t.equal(count_kind(say_events, "Say"), 1)
	local say = assert(first_event(say_events, "Say"))
	t.equal(say.run, "run-a")
	t.equal(say.text, "Follow up on run-a")
	app:assert_layout_clean()
end)

t.screen("client_composer_submit_one_personal_draft_and_stale_save_ack", function(app)
	app:desktop()
	app:open("new-run")

	-- Save in Personal, keep typing newer draft, then deliver stale success.
	write_composer(app, "Original draft")
	app:take_events()
	app:click("composer-save-later")
	local save_events = app:take_events()
	t.equal(#save_events, 1)
	local save = assert(save_events[1].PluginAct, "expected PluginAct save")

	-- Starting personal work from any tracker reopens the same draft.
	click_button(app, "docbert")
	t.equal(app:active_owner(), fixtures.scope("docbert"))
	click_button(app, "Personal")
	click_button(app, "New run")
	t.equal(app:active_owner(), "personal")
	t.equal(composer_text(app), "Original draft")
	write_composer(app, " with newer edit")
	t.equal(composer_text(app), "Original draft with newer edit")

	-- Stale success for the older draft revision MUST NOT clear newer text.
	app:host_update({
		PluginActionFinished = {
			plugin = save.plugin,
			request = save.request,
		},
	})
	t.equal(
		composer_text(app),
		"Original draft with newer edit",
		"stale save success for older draft_version must not clear newer text"
	)

end)

t.screen("client_composer_submit_command_menu_owns_enter_and_phone_layout", function(app)
	app:desktop()
	app:open("client-conversations")
	require_client_root(app)
	click_button(app, "New run")
	app:assert_route("NewRun")

	-- Open slash command menu; Enter must not emit NewRun.
	app:click("composer-input")
	app:type("/cl")
	app:assert_hittable("slash-clear")
	app:take_events()
	app:key("enter")
	local events = app:take_events()
	t.equal(count_kind(events, "NewRun"), 0, "command menu must own Enter")

	-- Phone viewport keeps composer submit clean and usable.
	app:phone()
	app:assert_route("NewRun")
	app:assert_visible("composer-submit")
	app:assert_layout_clean()
end)
