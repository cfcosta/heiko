-- Public replaceable composer field of a session.
local heiko = require("heiko")
local t = heiko.test
local ui = require("ui")
local fixtures = require("fixtures")
local setup_catalog = fixtures.seed_alpha_beta
local seed_waiting = fixtures.seed_waiting
local composer_text = ui.composer_text
local click_button = ui.click_button

local function count_composer_inputs(app)
	local count = 0
	for _, el in ipairs(app:elements()) do
		if el.id == "composer-input" then
			count = count + 1
		end
	end
	return count
end

local function sent(events)
	local out = {}
	for _, ev in ipairs(events) do
		if type(ev) == "table" and ev.Say ~= nil then
			table.insert(out, ev)
		end
	end
	return out
end

t.screen("client_composer_field mounts real editor on desktop and phone", function(app)
	app:desktop()
	setup_catalog(app)
	app:host_update({ History = json.decode("[]") })
	app:open("client-home")
	t.equal(app:root().owner.package, "heiko-default-root")

	seed_waiting(app, "run-a", "Alpha question", "What next?")
	seed_waiting(app, "run-b", "Beta question", "Other?")
	click_button(app, "Conversations")
	click_button(app, "Alpha question", 244)
	app:assert_route('Run(RunId("run-a"))')

	t.equal(count_composer_inputs(app), 1, "existing run mounts exactly one composer-input")
	app:assert_visible("composer-submit")
	app:click("composer-input")
	app:type("héllo 並行")
	t.equal(composer_text(app), "héllo 並行")
	t.equal(#sent(app:take_events()), 0, "typing in run must not auto-submit")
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
	t.equal(#sent(app:take_events()), 0, "typing on phone must not auto-submit")
end)
