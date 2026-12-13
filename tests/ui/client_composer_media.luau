-- Draft-owned clipboard images and attachments under Point::Composer (#335).
local heiko = require("heiko")
local t = heiko.test
local ui = require("ui")
local click_button = ui.click_button

local function setup_catalog(app)
	app:seed_catalog({
		projects = {
			{ id = "proj-a", name = "Alpha" },
			{ id = "proj-b", name = "Beta" },
		},
	})
end

local function seed_waiting(app, id, title, prompt, project)
	app:seed_run({
		id = id,
		title = title,
		project = project or "proj-a",
		inbox_status = "waiting",
		prompt = prompt,
	})
end

local function say_events(events)
	local out = {}
	for _, ev in ipairs(events) do
		if type(ev) == "table" and ev.Say ~= nil then
			table.insert(out, ev.Say)
		end
	end
	return out
end

t.screen("client_composer_media_draft_ownership_remove_switch_submit_retry", function(app)
	app:desktop()
	setup_catalog(app)
	app:host_update({ History = json.decode("[]") })
	app:open("client-inbox")
	t.equal(app:root().owner.package, "heiko-default-root")

	seed_waiting(app, "run-a", "Alpha question", "Attach first", "proj-a")
	seed_waiting(app, "run-b", "Beta question", "Other draft", "proj-a")

	-- Open run-a and attach two images to its draft.
	click_button(app, "Alpha question", 244)
	click_button(app, "Open the run")
	app:assert_route('Run(RunId("run-a"))')

	local first = app:composer_media("paste_png", { label = "first.png" })
	t.equal(first.ok, true, "first paste attaches to run-a")
	local second = app:composer_media("paste_png", { label = "second.png" })
	t.equal(second.ok, true, "second paste attaches to run-a")
	app:assert_visible("composer-attachments")
	app:assert_visible("composer-attachment-" .. first.ids[1])
	app:assert_visible("composer-attachment-" .. second.ids[1])

	-- Switching to run-b isolates attachments under their owning draft.
	app:open("client-inbox")
	click_button(app, "Beta question", 244)
	click_button(app, "Open the run")
	app:assert_route('Run(RunId("run-b"))')
	assert(ui.find_by_id(app, "composer-attachment-" .. first.ids[1]) == nil, "run-a attachment must not leak into run-b")

	-- Switching back to run-a restores its attachments; explicitly remove the first.
	app:open("client-inbox")
	click_button(app, "Alpha question", 244)
	click_button(app, "Open the run")
	app:assert_route('Run(RunId("run-a"))')
	app:assert_visible("composer-attachment-" .. first.ids[1])
	app:click("composer-attachment-remove-" .. first.ids[1])
	assert(ui.find_by_id(app, "composer-attachment-" .. first.ids[1]) == nil, "removed attachment must disappear")
	app:assert_visible("composer-attachment-" .. second.ids[1])

	-- Submit run-a with text + remaining attachment -> emits Say with 1 image.
	app:take_events()
	app:click("composer-input")
	app:type("Inspect second image")
	app:click("composer-submit")
	local sent = say_events(app:take_events())
	t.equal(#sent, 1, "submitting emits one Say event")
	t.equal(sent[1].text, "Inspect second image")
	t.equal(#sent[1].images, 1, "Say carries only the remaining attachment")
	app:assert_layout_clean()
end)

t.screen("client_composer_media_stale_and_oversized_paste_rejected", function(app)
	app:desktop()
	setup_catalog(app)
	app:host_update({ History = json.decode("[]") })
	app:open("client-inbox")
	seed_waiting(app, "run-a", "Alpha question", "First", "proj-a")
	seed_waiting(app, "run-b", "Beta question", "Second", "proj-a")

	-- Capture paste target on run-a, then switch to run-b before completing paste.
	click_button(app, "Alpha question", 244)
	click_button(app, "Open the run")
	app:assert_route('Run(RunId("run-a"))')
	local stale_target = app:composer_media("capture_target")

	app:open("client-inbox")
	click_button(app, "Beta question", 244)
	click_button(app, "Open the run")
	app:assert_route('Run(RunId("run-b"))')
	local stale_result = app:composer_media("complete_paste", { target = stale_target })
	t.equal(stale_result.ok, false, "stale paste after run switch must be rejected")
	t.equal(stale_result.reason, "stale_target")
	assert(ui.find_by_id(app, "composer-attachments") == nil, "rejected stale paste must not attach")

	-- Stale paste after editor replacement is rejected.
	local before_replace = app:composer_media("capture_target")
	app:composer_media("bump_editor_epoch")
	local replaced_result = app:composer_media("complete_paste", { target = before_replace })
	t.equal(replaced_result.ok, false, "stale paste after editor replacement must be rejected")
	t.equal(replaced_result.reason, "stale_target")

	-- Oversized paste exceeding MAX_IMAGE_BYTES is rejected.
	local oversized = app:composer_media("paste_oversized")
	t.equal(oversized.ok, false, "oversized paste must be rejected")
	t.equal(oversized.reason, "oversized")
	assert(ui.find_by_id(app, "composer-attachments") == nil, "oversized paste must not attach")

	-- Unsupported device rejects paste without mutating the draft.
	app:composer_media("set_supported", { supported = false })
	local unsupported = app:composer_media("paste_png", { label = "blocked.png" })
	t.equal(unsupported.ok, false, "unsupported device must reject paste")
	t.equal(unsupported.reason, "unsupported_device")
	app:assert_layout_clean()
end)
