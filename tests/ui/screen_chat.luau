-- Run transcript, streaming, steering, and the run inspector.
local fixtures = require("fixtures")
local heiko = require("heiko")
local t = heiko.test
local ui = require("ui")
local has_text_substr = ui.has_text_substr

local function find_button_prefix(app, prefix, min_x)
	return ui.find_element(app, function(el)
		return el.kind == "button"
			and el.text ~= nil
			and string.sub(el.text, 1, #prefix) == prefix
			and (min_x == nil or el.x >= min_x)
	end)
end

local function inspector_text_count(app)
	local count = 0
	for _, el in ipairs(app:elements()) do
		if el.kind == "text" and el.x >= 1100 then
			count = count + 1
		end
	end
	return count
end

t.screen("steering and canceling an active run emits Say and Cancel events", function(app)
	app:desktop()
	app:open("run")
	app:assert_visible("composer-input")
	local stop_btn = assert(ui.find_button(app, "Stop", 244), "missing Stop button")
	app:assert_visible(stop_btn.id)

	app:click("composer-input")
	app:type("Also add a unit test")
	app:take_events()
	app:click("composer-submit")
	local events = app:take_events()
	local said = nil
	for _, ev in ipairs(events) do
		if type(ev) == "table" and ev.Say ~= nil then
			said = ev.Say
		end
	end
	t.equal(said ~= nil, true, "submitting on Run emits WorkspaceEvent::Say")
	t.equal(said.text, "Also add a unit test", "Say carries the typed steering text")

	app:take_events()
	ui.click_button(app, "Stop", 244)
	local cancel_events = app:take_events()
	local canceled = false
	for _, ev in ipairs(cancel_events) do
		if type(ev) == "table" and ev.Cancel ~= nil then
			canceled = true
		end
	end
	t.equal(canceled, true, "clicking Stop emits WorkspaceEvent::Cancel")
end)

t.screen("Inspector Events toggle expands and collapses cleanly", function(app)
	app:desktop()
	app:open("run")
	local toggle = assert(find_button_prefix(app, "Events (", 244), "missing Events toggle")
	app:assert_visible(toggle.id)
	local collapsed_count = inspector_text_count(app)

	-- Open Events drawer and verify events list renders cleanly.
	ui.click(app, toggle.id)
	t.equal(inspector_text_count(app) > collapsed_count, true, "expanding Events renders event rows")
	app:assert_layout_clean()

	-- Collapse Events drawer back closed and verify it is gone.
	toggle = assert(find_button_prefix(app, "Events (", 244), "missing Events toggle")
	ui.click(app, toggle.id)
	t.equal(inspector_text_count(app), collapsed_count, "second click collapses events list")
	app:assert_layout_clean()
end)

t.screen("run transcript renders markdown headings, bold, code, lists, and tables instead of raw syntax", function(app)
	app:fresh()
	app:seed_catalog({
		signed_in = true,
		chatgpt_connected = true,
		pull_requests = true,
		default_model = "gpt-6.2-sol",
		models = {
			{ id = "gpt-6.2-sol", name = "GPT-6.2 Sol", provider = "ChatGPT", context = 272000 },
		},
		owners = fixtures.owners({ { id = "agent-0199b283-f06a-722b-8c75-476700ee1000", name = "ceo" } }),
		repos = { { id = "repo-1", name = "demo-repo" } },
	})
	app:seed_run({
		id = "run-md",
		owner = "agent-0199b283-f06a-722b-8c75-476700ee1000",
		checkout = "repo-1",
		title = "Audit valuations",
		model = "gpt-6.2-sol",
		status = "done",
	})
	app:run_event({
		TextDelta = {
			run = "run-md",
			delta = "## ISSUES: valuations\n\nI audited `core.listing_model` with **zero mismatches**.\n\n1. **First item** in list\n\n| View | Evidence |\n|---|---|\n| `listing_model` | 757 rows |",
		},
	})
	app:desktop()
	app:open("issues")
	ui.click_button(app, "Audit valuations")
	app:assert_layout_clean()

	app:assert_text("ISSUES: valuations")
	app:assert_text("core.listing_model")
	app:assert_text("zero mismatches")
	app:assert_text("Evidence")
	for _, el in ipairs(app:elements()) do
		if el.text ~= nil then
			if string.find(el.text, "## ISSUES", 1, true) ~= nil then
				error("raw markdown heading rendered: " .. el.text)
			end
			if string.find(el.text, "**zero mismatches**", 1, true) ~= nil then
				error("raw markdown bold rendered: " .. el.text)
			end
			if string.find(el.text, "`core.listing_model`", 1, true) ~= nil then
				error("raw markdown inline code rendered: " .. el.text)
			end
		end
	end
end)

t.screen("inspector toggles open and closed on desktop run screen", function(app)
	app:desktop()
	app:open("run")

	local close_toggle = assert(ui.find_button(app, "Close details", 1100), "missing Close details toggle")
	app:assert_visible(close_toggle.id)
	t.equal(has_text_substr(app, "Status", 1100), true, "desktop inspector starts open")

	ui.click(app, close_toggle.id)
	t.equal(has_text_substr(app, "Status", 1100), false, "clicking Close details hides inspector")
	app:assert_layout_clean()

	ui.click_button(app, "Details", 244)
	t.equal(has_text_substr(app, "Status", 1100), true, "clicking Details re-opens inspector")
	app:assert_layout_clean()
end)
