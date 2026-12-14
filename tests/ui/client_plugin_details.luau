local t = require("heiko").test
local ui = require("ui")

local function publish(app, overview)
	local empty = json.decode("[]")
	app:host_update({
		Catalog = {
			agent = "coder",
			plugins = { { name = "heiko-luau-plugins", description = "Luau plugins", ui = true } },
			projects = { { id = "work", name = "Work", repos = empty, hidden = false } },
			slots = empty,
			plugin_data = { ["heiko-luau-plugins"] = overview },
			repos = empty,
			open_projects = empty,
			closed_runs = empty,
			store = { path = "", size = "", sample_query = "" },
			pull_requests = false,
			checkout = "Unknown",
			models = {
				options = empty,
				settings = { hidden = empty },
				agents = empty,
				access = { label = "", signed_in = false },
			},
		},
	})
end

local function button(app, label)
	local matches = {}
	for _, element in app:elements() do
		if element.kind == "button" and element.text == label and pcall(function()
			app:assert_hittable(element.id)
		end) then
			table.insert(matches, element.id)
		end
	end
	t.equal(#matches, 1, label)
	return matches[1]
end

local function visible_text(app)
	local lines = {}
	for _, element in app:elements() do
		if element.text and element.text ~= "" then
			table.insert(lines, element.text)
		end
	end
	return table.concat(lines, "\n")
end

t.screen(
	"client_plugin_details_opens_equal_label_package_expands_failing_test_and_approves_candidate",
	function(app)
		local overview = {
			plugins = {
				{
					name = "push-helper",
					description = "Shared package label",
					version = "1.0.0",
					approval_digest = "digest-push-1",
					standing = { state = "active" },
					keeps_earlier = false,
					built_in = false,
					overrides_built_in = false,
					tests = {
						{ file = "tests/push.luau", name = "push · allows safe branch", passed = true },
					},
				},
				{
					name = "push-helper",
					description = "Shared package label",
					version = "2.0.0",
					approval_digest = "digest-push-2",
					standing = { state = "failing" },
					keeps_earlier = true,
					built_in = false,
					overrides_built_in = false,
					tests = {
						{ file = "tests/push.luau", name = "push · allows safe branch", passed = true },
						{
							file = "tests/push.luau",
							name = "push · blocks force push",
							passed = false,
							error = "expected force push to be blocked",
						},
					},
				},
				{
					name = "net-reporter",
					description = "Posts build summaries",
					version = "1.2.0",
					approval_digest = "digest-net-valid",
					standing = { state = "waiting", grown = { "reaching `api.example`" } },
					keeps_earlier = true,
					built_in = false,
					overrides_built_in = false,
					tests = {
						{ file = "tests/net.luau", name = "formats summary", passed = true },
					},
				},
			},
		}

		for _, size in { { 1440, 900 }, { 390, 844 } } do
			app:resize(size[1], size[2])
			app:open("client-inbox")
			app:open("plugins-yours")
			publish(app, overview)
			app:assert_layout_clean()

			app:click(button(app, "Open push-helper 2.0.0"))
			app:assert_layout_clean()
			app:assert_text("1 passed · 1 failed · unverified")

			app:click(button(app, "FAIL · tests/push.luau · push · blocks force push"))
			app:assert_layout_clean()
			app:assert_text("expected force push to be blocked")
			app:click(button(app, "FAIL · tests/push.luau · push · blocks force push"))
			app:assert_layout_clean()

			app:click(button(app, "Your plugins"))
			app:assert_layout_clean()

			app:click(button(app, "Open net-reporter 1.2.0"))
			app:assert_layout_clean()
			app:assert_text("Its new version wants reaching `api.example`.")

			app:take_events()
			app:click(button(app, "Allow"))
			local events = app:take_events()
			t.equal(#events, 1)
			t.equal(events[1].PluginAct.plugin, "heiko-luau-plugins")
			t.equal(events[1].PluginAct.action, {
				act = "allow",
				plugin = "net-reporter",
				digest = "digest-net-valid",
				grown = { "reaching `api.example`" },
			})
		end
	end
)

t.screen(
	"client_plugin_details_rejects_swapped_candidate_unverified_states_and_private_paths",
	function(app)
		local empty = json.decode("[]")
		app:desktop()
		app:open("client-inbox")
		app:open("plugins-yours")
		publish(app, {
			error = "failed reading /Users/alice/private/repo/heiko.toml\nlocal secret = \"sk-live-999\"\nreturn heiko.plugin {}",
			plugins = {
				{
					name = "empty-suite",
					description = "Zero tests",
					version = "0.1.0",
					standing = { state = "active" },
					keeps_earlier = false,
					tests = empty,
				},
				{
					name = "broken-leaky",
					description = "Diagnostic privacy check",
					version = "0.2.0",
					standing = {
						state = "broken",
						error = "[string \"local leaked_token = 'xyz'\"]:4: cannot open /home/bob/.ssh/id_ed25519",
					},
					keeps_earlier = false,
					tests = {
						{
							file = "/Users/alice/projects/secret/tests/bad.luau",
							name = "fails cleanly",
							passed = false,
							error = "read ~/private/token.txt failed\nlocal leaked_body = 42",
						},
					},
				},
			},
		})

		app:assert_layout_clean()
		app:assert_text("No tests · unverified")

		app:click(button(app, "Open empty-suite 0.1.0"))
		app:assert_layout_clean()
		app:assert_text("No tests · unverified")
		assert(string.find(visible_text(app), "· verified", 1, true) == nil)

		app:click(button(app, "Your plugins"))
		app:click(button(app, "Open broken-leaky 0.2.0"))
		app:click(button(app, "FAIL · bad.luau · fails cleanly"))
		app:assert_layout_clean()

		local text = visible_text(app)
		for _, forbidden in {
			"/Users/alice",
			"/home/bob",
			"~/private",
			"sk-live-999",
			"leaked_token",
			"leaked_body",
			"return heiko.plugin",
		} do
			assert(string.find(text, forbidden, 1, true) == nil, "leaked: " .. forbidden)
		end
	end
)
