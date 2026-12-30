-- Signing in: a device code polled at GitHub's interval until the person
-- approves, the token kept as the `github` secret past the plugin; a typed
-- token checked once, a refused one forgotten; an expired one forgotten;
-- and what the setup step and the Models screen draw of it.
local heiko = require("heiko")
local t = heiko.test
local h = require("test_support")

local START = h.START
local DEVICE = h.DEVICE
local USER = h.USER
local fake = h.route
local run = h.run
local find = t.ui.find

local function labels(tree)
	local out = {}
	for _, button in ipairs(find(tree, "button")) do
		table.insert(out, button.label)
	end
	return out
end

t.case("a device sign-in polls until approved, the token past the plugin", function()
	local polls = 0
	local http, asked = fake({
		["POST /login/device/code"] = DEVICE,
		["POST /login/oauth/access_token"] = function(request)
			polls += 1
			t.equal(request.keep, { secret = "github", from = "access_token" })
			if polls == 1 then
				return { json = { error = "authorization_pending" } }
			elseif polls == 2 then
				return { json = { error = "slow_down" } }
			end
			return { json = { access_token = "gho_token", expires_in = 28800 } }
		end,
		["GET /user"] = USER,
	})
	local r = run({ http = http })
	r:app_action("sign_in", {})
	local app = r:app()
	t.equal(app.sign_in.state, "waiting")
	t.equal(app.sign_in.code, { code = "ABCD-1234", url = "github.com/login/device", expires = "15 minutes" })
	-- Not due yet: no poll.
	r:job("sign_in")
	t.equal(polls, 0)
	r:at("2026-11-10T12:00:05Z"):job("sign_in")
	t.equal(polls, 1)
	-- Pending: the next in five seconds; slow down: ten more.
	r:at("2026-11-10T12:00:10Z"):job("sign_in")
	t.equal(polls, 2)
	r:at("2026-11-10T12:00:15Z"):job("sign_in")
	t.equal(polls, 2)
	r:at("2026-11-10T12:00:19Z"):job("sign_in")
	t.equal(polls, 2)
	r:at("2026-11-10T12:00:20Z"):job("sign_in")
	t.equal(polls, 3)
	t.equal(r.secrets.github, true)
	t.equal(r:app().sign_in, { state = "signed_in", user = "octo" })
	t.equal(asked[#asked].key, "GET /user")
	-- The token lasts eight hours: then it is forgotten.
	r:at("2026-11-10T20:00:20Z"):job("sign_in")
	t.equal(r.secrets.github, nil)
	t.equal(r:app().sign_in, { state = "signed_out" })
end)

t.case("a code that expires, or a refusal on GitHub, says why", function()
	local http = fake({
		["POST /login/device/code"] = DEVICE,
		["POST /login/oauth/access_token"] = { json = { error = "access_denied" } },
	})
	local r = run({ http = http })
	r:app_action("sign_in", {})
	r:at("2026-11-10T12:00:05Z"):job("sign_in")
	t.equal(r:app().sign_in, { state = "failed", error = "The sign-in was cancelled on GitHub." })
	r = run({ http = fake({
		["POST /login/device/code"] = DEVICE,
		["POST /login/oauth/access_token"] = { json = { error = "authorization_pending" } },
	}) })
	r:app_action("sign_in", {})
	r:at("2026-11-10T12:15:00Z"):job("sign_in")
	t.equal(r:app().sign_in, { state = "failed", error = "The code expired. Ask for a new one." })
end)

t.case("a disabled device flow is explained", function()
	local http = fake({ ["POST /login/device/code"] = { json = { error = "device_flow_disabled" } } })
	local r = run({ http = http })
	r:app_action("sign_in", {})
	t.equal(
		r:app().sign_in.error,
		"heiko's GitHub App does not allow signing in with a code yet: turn on Device Flow in the app's settings, or use a personal access token."
	)
end)

t.case("a typed token is checked once, and signing out forgets it", function()
	local http, asked = fake({ ["GET /user"] = USER })
	local r = run({ http = http, secrets = { github = true } })
	t.equal(r:app().sign_in, { state = "checking" })
	r:job("sign_in")
	t.equal(r:app().sign_in, { state = "signed_in", user = "octo" })
	r:job("sign_in")
	t.equal(#asked, 1)
	r:app_action("sign_out", {})
	t.equal(r.secrets.github, nil)
	t.equal(r:app().sign_in, { state = "signed_out" })
end)

t.case("a refused token says why and is forgotten", function()
	local http = fake({ ["GET /user"] = { status = 401, json = { message = "Bad credentials" } } })
	local r = run({ http = http, secrets = { github = true } })
	r:job("sign_in")
	t.equal(r.secrets.github, nil)
	t.equal(r:app().sign_in, { state = "failed", error = "GitHub did not accept the token." })
end)

-- The person types another token after one was refused: it is checked
-- at the next tick, where the failure stood and no token was checked again.
t.case("a token typed after a refused one is checked", function()
	local http, asked = fake({
		["GET /user"] = function(_, n)
			if n == 1 then
				return { status = 401, json = { message = "Bad credentials" } }
			end
			return USER
		end,
	})
	local r = run({ http = http, secrets = { github = true } })
	r:job("sign_in")
	t.equal(r:app().sign_in.state, "failed")
	-- Typed in the form: the secret is set past the plugin.
	r.secrets.github = true
	t.equal(r:app().sign_in, { state = "checking" })
	r:job("sign_in")
	t.equal(#asked, 2)
	t.equal(r:app().sign_in, { state = "signed_in", user = "octo" })
end)

t.case("the step comes before the repositories and starts a sign-in", function()
	local r = run({ http = fake({}) })
	local step = r:setup(r:app())
	t.equal(step.at, "forge")
	t.equal(step.heading, "Sign in with GitHub")
	t.equal(labels(step.body), { "Sign in with GitHub", "Use a personal access token" })
	t.equal(find(step.body, "button")[1].action, "sign_in")
	-- The token form: its input is a secret's, sent past the plugin.
	r:app_action("token_form", { open = true })
	local keys = find(r:setup(r:app()).body, "secret")
	t.equal(keys[1].name, "github")
	t.equal(keys[1].submit, nil)
end)

t.case("the code opens GitHub, and signed in the step goes on and the section signs out", function()
	local r = run({ http = fake({ ["POST /login/device/code"] = DEVICE, ["GET /user"] = USER }) })
	local copied = { text = "ABCD-1234", url = "https://github.com/login/device" }
	r:app_action("sign_in", {})
	t.equal(r.interfaces[#r.interfaces], { action = "copy", args = copied })
	local step = r:setup(r:app())
	t.equal(step.heading, "Enter this code on GitHub")
	t.equal(find(step.body, "figure"), {})
	t.equal(t.ui.has_text(step.body, "ABCD-1234"), true)
	t.equal(#find(step.body, "alert"), 1)
	t.equal(#find(step.body, "timeline"), 1)
	t.equal(#find(step.body, "details"), 1)
	t.equal(labels(step.body), { "Copy code and open GitHub again", "Use a personal access token" })
	local again = find(step.body, "button")[1]
	t.equal(again.action, "heiko.copy")
	t.equal(again.args, copied)
	local signed = run({ http = fake({ ["GET /user"] = USER }), secrets = { github = true } })
	signed:job("sign_in")
	step = signed:setup(signed:app())
	t.equal(step.heading, "Signed in to GitHub")
	t.equal(find(step.body, "button")[1].action, "heiko.setup_done")
	local section = signed:models(signed:app())
	t.equal(find(section, "icon"), {})
	t.equal(labels(section), { "Sign out" })
	t.equal(find(section, "text")[1].text, "Signed in as @octo · clones repositories")
end)

t.case("signing out while a token check is in flight never restores account", function()
	local r
	local http = fake({
		["GET /user"] = function()
			r:app_action("sign_out", {})
			return USER
		end,
	})
	r = run({ http = http, secrets = { github = true } })
	r:job("sign_in")
	t.equal(r.secrets.github, nil)
	t.equal(r.app_store.account, nil)
	t.equal(r:app().sign_in, { state = "signed_out" })
end)

t.hooks("signing out during concurrent token checks leaves no stale account", {
	run = {
		now = START,
		secrets = { github = true },
		http = function(request, draw)
			local path = h.path(request.url)
			if path == "/user" then
				if draw(t.gen.booleans({ p = 0.7 })) then
					return USER
				end
				return { status = 401, json = { message = "Bad credentials" } }
			end
			return { status = 404, json = {} }
		end,
	},
	hooks = {
		tick = {
			weight = 3,
			run = function(r)
				r:job("sign_in")
			end,
		},
		sign_out = {
			weight = 2,
			run = function(r)
				r:app_action("sign_out", {})
			end,
		},
		type_token = {
			weight = 1,
			run = function(r)
				r.secrets.github = true
			end,
		},
	},
	invariant = function(world)
		local r = world.run
		if not r.secrets.github then
			t.equal(r.app_store.account, nil, "no account without a token")
		end
	end,
})
