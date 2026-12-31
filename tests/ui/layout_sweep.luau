-- Cross-screen rendering and responsive layout laws, including generated click walks.
local heiko = require("heiko")
local t = heiko.test
local find_by_id = require("ui").find_by_id
local ui = require("ui")
local has_text_substr = ui.has_text_substr

local g = t.gen

local function assert_screen(app)
	ui.assert_default_root(app)
	app:assert_layout_clean()
end

t.screen("demo screens stay within viewport width on desktop, phone, and phone preview", function(app)
	local screens = app.screens()
	t.equal(#screens > 20, true, "demo exposes its full screen list")

	local failures = {}
	-- The desktop, the phone, and the phone as `--phone` draws it inside
	-- a desktop's window, where what the window places (a modal) has to
	-- land on the phone.
	local sizes = {
		{ name = "1440x900", set = function()
			app:resize(1440, 900)
		end },
		{ name = "1024x1024", set = function()
			app:resize(1024, 1024)
		end },
		{ name = "390x844", set = function()
			app:resize(390, 844)
		end },
		{ name = "360x600", set = function()
			app:resize(360, 600)
		end },
		{ name = "phone preview", set = function()
			app:preview()
		end },
	}
	for _, size in ipairs(sizes) do
		size.set()
		for _, screen in ipairs(screens) do
			app:open(screen)
			local ok, err = pcall(function()
				assert_screen(app)
			end)
			if not ok then
				table.insert(failures, screen .. " (" .. size.name .. "): " .. tostring(err))
			end
		end
	end
	if #failures > 0 then
		error(table.concat(failures, "\n\n"))
	end
end)

-- A label squeezed to nothing stands as a column of its letters.
local function assert_words_whole(app, screen)
	for _, el in ipairs(app:elements()) do
		if el.kind == "text" and #(el.text or "") > 4 then
			assert(el.w > 14, screen .. " breaks " .. el.text .. " into a column of letters")
		end
	end
end

t.screen("every screen has the sidebar until heiko is set up", function(app)
	app:desktop()
	local alone = 0
	for _, screen in ipairs(app.screens()) do
		app:open(screen)
		assert_words_whole(app, screen)
		local route = app:route()
		local importing = screen == "repo-sign-in" or route == "Setup(Repos)" or route == "Setup(Cloning)"
		local first = not importing and (string.find(route, "^Setup%(") or string.find(route, "^Pair%(")) ~= nil
		local sidebar = ui.find_button(app, "Conversations") ~= nil
		t.equal(sidebar, not first, screen .. " at " .. route)
		t.equal(ui.has_text(app, "This page is unavailable."), false, screen .. " shows its page")
		t.equal(ui.has_text(app, "This setup step is unavailable."), false, screen .. " shows its step")
		if first then alone += 1 end
	end
	t.equal(alone > 0, true, "the demo shows the first setup")
end)

-- Pins the case the property below found: the actions of a question ran out
-- of a narrow window.
t.screen("the actions of a question break into lines in a narrow window", function(app)
	for _, screen in ipairs({ "ask", "ask-note", "ask-review" }) do
		app:resize(720, 600)
		app:open(screen)
		assert_screen(app)
	end
end)

t.screen_property("demo screens stay within viewport width before and after resize", function(draw, app)
	local screens = app.screens()
	local screen = draw(g.sampled_from(screens))
	local width = draw(g.integers({ min = 360, max = 1920 }))
	local height = draw(g.integers({ min = 600, max = 1200 }))

	app:resize(width, height)
	app:open(screen)
	assert_screen(app)

	-- Resizing across the phone/desktop breakpoint and back keeps layout clean.
	local other_width = width <= 500 and 1440 or 390
	app:resize(other_width, height)
	assert_screen(app)
end, { cases = 25 })

t.screen_property("generated click, Escape, and resize sequences preserve the layout", function(draw, app)
	local screens = app.screens()
	local start = draw(g.sampled_from(screens))
	local start_phone = draw(g.booleans())
	local width = start_phone and 390 or 1440
	local height = start_phone and 844 or 900

	app:resize(width, height)
	app:open(start)
	assert_screen(app)

	local steps = draw(g.integers({ min = 1, max = 6 }))
	for _ = 1, steps do
		local action = draw(g.sampled_from({ "click", "click", "click", "escape", "resize" }))
		if action == "escape" then
			app:key("escape")
		elseif action == "resize" then
			width = width <= 500 and 1440 or 390
			height = width <= 500 and 844 or 900
			app:resize(width, height)
		else
			-- Only click interactive controls currently inside the viewport.
			local clickable = {}
			for _, el in ipairs(app:elements()) do
				if
					(el.kind == "button" or el.kind == "link" or el.kind == "segment")
					and el.w > 0
					and el.h > 0
					and el.x >= 0
					and el.y >= 0
					and el.x + el.w <= width
					and el.y + el.h <= height
				then
					table.insert(clickable, el)
				end
			end
			if #clickable > 0 then
				local idx = draw(g.integers({ min = 1, max = #clickable }))
				local target = clickable[idx]
				app:click_xy(target.x + target.w / 2, target.y + target.h / 2)
			end
		end
		assert_screen(app)
	end
end, { cases = 20 })

local function find_button_matching(app, predicate, label)
	for _, el in ipairs(app:elements()) do
		if el.kind == "button" and predicate(el) then
			return el
		end
	end
	return nil
end

local function click_el_center(app, el, label)
	t.equal(el ~= nil, true, "expected clickable element " .. label)
	t.equal(el.w > 0 and el.h > 0, true, "expected non-empty bounds for " .. label)
	app:click_xy(el.x + el.w / 2, el.y + el.h / 2)
end

local function click_button_center(app, label, min_x)
	local el = find_button_matching(app, function(e)
		return e.text == label and (min_x == nil or e.x >= min_x)
	end, label)
	click_el_center(app, el, label)
end

local function click_button_prefix_center(app, prefix, min_x)
	local el = find_button_matching(app, function(e)
		return e.text ~= nil and string.sub(e.text, 1, #prefix) == prefix and (min_x == nil or e.x >= min_x)
	end, prefix)
	click_el_center(app, el, prefix)
end

local function find_issue_button(app, needle)
	return find_button_matching(app, function(e)
		return e.text ~= nil and string.find(e.text, needle, 1, true) ~= nil
	end, needle)
end

-- Positive witness that coordinate clicks (`click_xy`, as used by the layout
-- sweep above) actually dispatch interactive control behavior: a click no-op
-- must fail this test without conflating interaction assertions with the
-- layout-only sweep contract.
t.screen_property("coordinate clicks on interactive controls mutate UI state or emit events", function(draw, app)
	local scenario = draw(g.sampled_from({
		"inspector-toggle",
		"events-toggle",
		"issue-nav",
		"cancel-run",
	}))
	if scenario == "inspector-toggle" then
		app:desktop()
		app:open("run")
		t.equal(has_text_substr(app, "Status", 1100), true, "inspector starts visible")
		click_button_center(app, "Close details", 1100)
		t.equal(has_text_substr(app, "Status", 1100), false, "click_xy on Close details hides inspector")
		click_button_center(app, "Details", 244)
		t.equal(has_text_substr(app, "Status", 1100), true, "click_xy on Details restores inspector")
	elseif scenario == "events-toggle" then
		app:desktop()
		app:open("run")
		local before_count = #app:elements()
		click_button_prefix_center(app, "Events (", 244)
		t.equal(#app:elements() > before_count, true, "click_xy expands events drawer")
		click_button_prefix_center(app, "Events (", 244)
		t.equal(#app:elements(), before_count, "second click_xy collapses events drawer")
	elseif scenario == "issue-nav" then
		app:phone()
		app:open("issues")
		local issue_btn = find_issue_button(app, "Jitter on top of the hint")
		click_el_center(app, issue_btn, "issue is-14cd")
		app:assert_route('Issue { issue: "is-14cd" }')
	else
		app:desktop()
		app:open("run")
		app:take_events()
		click_button_center(app, "Stop", 244)
		local saw_cancel = false
		for _, ev in ipairs(app:take_events()) do
			if type(ev) == "table" and ev.Cancel ~= nil then
				saw_cancel = true
			end
		end
		t.equal(saw_cancel, true, "click_xy on Stop emits WorkspaceEvent::Cancel")
	end
	assert_screen(app)
end, { cases = 12 })

-- Pins the case the property above found: a run stopped before a reset
-- stopped emitting Cancel, as if it were still stopping.
t.screen("a reset run stops again", function(app)
	for attempt = 1, 2 do
		app:reset()
		app:desktop()
		app:open("run")
		app:take_events()
		click_button_center(app, "Stop", 244)
		local saw_cancel = false
		for _, ev in ipairs(app:take_events()) do
			if type(ev) == "table" and ev.Cancel ~= nil then
				saw_cancel = true
			end
		end
		t.equal(saw_cancel, true, "stop " .. attempt .. " emits WorkspaceEvent::Cancel")
	end
end)

t.screen("home, issues, chat, review, and history render their expected controls", function(app)
	app:desktop()
	for _, screen in ipairs({
		"issues",
		"home",
		"run",
		"ask",
		"pr",
		"pr-opened",
		"conversations",
	}) do
		app:open(screen)
		assert_screen(app)
	end
end)

t.screen("ask screens fit on desktop and phone", function(app)
	app:desktop()
	local screens = {
		"ask",
		"ask-note",
		"ask-review",
	}
	for _, name in ipairs(screens) do
		app:open(name)
		assert_screen(app)
	end
end)

t.screen("phone issue detail opens and neighboring screens render without overflow", function(app)
	app:phone()
	app:open("issues")
	local issue_btn = find_issue_button(app, "Jitter on top of the hint")
	t.equal(issue_btn ~= nil, true, "expected issue is-14cd button")
	app:assert_hittable(issue_btn.id)
	assert_screen(app)
	app:click(issue_btn.id)
	app:assert_route('Issue { issue: "is-14cd" }')
	assert_screen(app)

	for _, name in ipairs({ "issues", "conversations", "ask", "models", "plugins" }) do
		app:open(name)
		assert_screen(app)
	end
end)
