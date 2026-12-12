-- Switch away and back before choosing an account. Only the explicit
-- plan-use button may grant consent. The host is simulated throughout.
local t = require("heiko").test
local g = t.gen

local function click(app, id)
	app:assert_hittable(id)
	app:click(id)
end

local function quiet(app)
	t.equal(#app:take_events(), 0)
	t.equal(#app:take_desktop_actions(), 0)
	t.equal(#app:take_clipboard(), 0)
end

local choices = {
	{ "model", "Continue with ChatGPT →", false },
	{ "plan-declined", "Enable ChatGPT plan use", true },
	{ "plan-declined", "Use another account", false },
	{ "not-eligible", "Use another ChatGPT account", false },
	{ "plan-signing-in", "Cancel" },
}

local function roundTrip(app, phone, choice, switches)
	if phone then app:phone() else app:desktop() end
	app:open(choice[1])
	app:take_events()
	for _ = 1, switches do
		click(app, "setup-provider-heiko-openrouter")
		app:assert_route('Setup(Plugin { plugin: "heiko-openrouter", step: "sign-in" })')
		quiet(app)
		phone = not phone
		if phone then app:phone() else app:desktop() end
		click(app, "setup-provider-heiko-chatgpt")
		app:assert_route('Setup(Plugin { plugin: "heiko-chatgpt", step: "sign-in" })')
		app:assert_layout_clean()
		quiet(app)
	end
	click(app, choice[2])
	local events = app:take_events()
	t.equal(#events, 1)
	t.equal(events[1].PluginAct.plugin, "heiko-chatgpt")
	local expected = choice[3] == nil and { ["do"] = "cancel" }
		or { ["do"] = "sign_in", account = json.null, consent = choice[3] }
	t.equal(events[1].PluginAct.action, expected)
	quiet(app)
end

for _, choice in ipairs(choices) do
	t.screen("provider workflow returns to " .. choice[2], function(app)
		roundTrip(app, true, choice, 2)
	end)
end

t.screen_property("provider workflow preserves the selected sign-in intent across tab and layout changes", function(draw, app)
	roundTrip(app, draw(g.booleans()), choices[draw(g.integers({ min = 1, max = #choices }))], draw(g.integers({ min = 1, max = 4 })))
end, { cases = 12 })
