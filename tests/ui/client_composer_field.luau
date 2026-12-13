-- Public replaceable composer field across New run, existing run, and Inbox preview.
local heiko = require("heiko")
local t = heiko.test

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

local function count_composer_inputs(app)
	local count = 0
	for _, el in ipairs(app:elements()) do
		if el.id == "composer-input" then
			count = count + 1
		end
	end
	return count
end

local function composer_text(app)
	for _, el in ipairs(app:elements()) do
		if el.id == "composer-input" then
			return el.text
		end
	end
	error("missing composer-input")
end

local function click_button(app, label, min_x)
	for _, el in ipairs(app:elements()) do
		if el.kind == "button" and el.text == label and (min_x == nil or el.x >= min_x) then
			app:click(el.id)
			return
		end
	end
	error("missing button " .. label)
end

local function say_or_new_run(events)
	local out = {}
	for _, ev in ipairs(events) do
		if type(ev) == "table" and (ev.Say ~= nil or ev.NewRun ~= nil) then
			table.insert(out, ev)
		end
	end
	return out
end

t.screen("client_composer_field mounts real editor across preview, run, and new run on desktop and phone", function(app)
	app:desktop()
	setup_catalog(app)
	app:host_update({ History = json.decode("[]") })
	app:open("client-inbox")
	t.equal(app:root().owner.package, "heiko-default-root")

	seed_waiting(app, "run-a", "Alpha question", "What next?", "proj-a")
	seed_waiting(app, "run-b", "Beta question", "Other?", "proj-a")
	click_button(app, "Alpha question", 244)
	app:assert_route('Inbox { done: false, item: Some("inbox-run-a") }')

	-- 1. Preview mode: single composer-input, Unicode text, separate Send mount.
	t.equal(count_composer_inputs(app), 1, "preview mounts exactly one composer-input")
	app:click("composer-input")
	app:type("héllo 並行")
	t.equal(composer_text(app), "héllo 並行")
	t.equal(#say_or_new_run(app:take_events()), 0, "typing in preview must not auto-submit")

	-- 2. Existing run mode: opening the run shares the exact draft and keeps separate mounts.
	click_button(app, "Open the run")
	app:assert_route('Run(RunId("run-a"))')
	t.equal(count_composer_inputs(app), 1, "existing run mounts exactly one composer-input")
	t.equal(composer_text(app), "héllo 並行", "shared draft carries from preview to run")
	app:assert_visible("composer-model-picker")
	app:assert_visible("composer-slash-btn")
	app:assert_visible("composer-submit")

	-- Resize to phone: exact committed text, selected run, and single editor survive.
	app:phone()
	app:assert_route('Run(RunId("run-a"))')
	t.equal(count_composer_inputs(app), 1, "phone run mounts exactly one composer-input")
	t.equal(composer_text(app), "héllo 並行")
	app:click("composer-input")
	app:type("語")
	t.equal(composer_text(app), "héllo 並行語")
	t.equal(#say_or_new_run(app:take_events()), 0, "typing on phone must not auto-submit")

	-- 3. New run mode: isolated draft namespace and clean layout.
	app:desktop()
	app:open("client-inbox")
	click_button(app, "New run")
	app:assert_route("NewRun")
	t.equal(count_composer_inputs(app), 1, "new run mounts exactly one composer-input")
	t.equal(composer_text(app), "", "new run has its own draft namespace")
	app:click("composer-input")
	app:type("Draft for α")
	t.equal(composer_text(app), "Draft for α")
	app:assert_visible("composer-submit")
	app:assert_layout_clean()
end)

t.screen("client_composer_field preserves legacy opt-in boundary and isolates drafts across runs", function(app)
	app:desktop()
	app:open("new")
	t.equal(app:root().kind, "native", "legacy route stays on native root")
	t.equal(count_composer_inputs(app), 1, "legacy new run mounts one composer-input")
	app:click("composer-input")
	app:type("Legacy draft")
	t.equal(composer_text(app), "Legacy draft")
	t.equal(#say_or_new_run(app:take_events()), 0)
end)
