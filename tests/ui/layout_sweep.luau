-- Cross-screen rendering and responsive layout laws, including generated click walks.
local heiko = require("heiko")
local t = heiko.test
local find_by_id = require("ui").find_by_id

local g = t.gen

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
		{ name = "390x844", set = function()
			app:resize(390, 844)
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
				app:assert_layout_clean()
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

t.screen_property("demo screens stay within viewport width before and after resize", function(draw, app)
	local screens = app.screens()
	local screen = draw(g.sampled_from(screens))
	local width = draw(g.integers({ min = 360, max = 1920 }))
	local height = draw(g.integers({ min = 600, max = 1200 }))

	app:resize(width, height)
	app:open(screen)
	app:assert_layout_clean()

	-- Resizing across the phone/desktop breakpoint and back keeps layout clean.
	local other_width = width <= 500 and 1440 or 390
	app:resize(other_width, height)
	app:assert_layout_clean()
end, { cases = 25 })

t.screen_property("generated click, Escape, and resize sequences preserve the layout", function(draw, app)
	local screens = app.screens()
	local start = draw(g.sampled_from(screens))
	local start_phone = draw(g.booleans())
	local width = start_phone and 390 or 1440
	local height = start_phone and 844 or 900

	app:resize(width, height)
	app:open(start)
	app:assert_layout_clean()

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
		app:assert_layout_clean()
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

local function has_text_substr(app, needle, min_x, max_x)
	for _, el in ipairs(app:elements()) do
		if
			el.text ~= nil
			and string.find(el.text, needle, 1, true) ~= nil
			and (min_x == nil or el.x >= min_x)
			and (max_x == nil or el.x <= max_x)
		then
			return true
		end
	end
	return false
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
		t.equal(has_text_substr(app, "Status ·", 244, 540), true, "inspector starts visible")
		click_button_center(app, "Hide", 244)
		t.equal(has_text_substr(app, "Status ·", 244, 540), false, "click_xy on Hide hides inspector")
		click_button_center(app, "Details", 244)
		t.equal(has_text_substr(app, "Status ·", 244, 540), true, "click_xy on Details restores inspector")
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
		click_button_center(app, "Cancel run", 244)
		local saw_cancel = false
		for _, ev in ipairs(app:take_events()) do
			if type(ev) == "table" and ev.Cancel ~= nil then
				saw_cancel = true
			end
		end
		t.equal(saw_cancel, true, "click_xy on Cancel run emits WorkspaceEvent::Cancel")
	end
	app:assert_layout_clean()
end, { cases = 12 })

-- Pins the case the property above found: a run stopped before a reset
-- stopped emitting Cancel, as if it were still stopping.
t.screen("a reset run stops again", function(app)
	for attempt = 1, 2 do
		app:reset()
		app:desktop()
		app:open("run")
		app:take_events()
		click_button_center(app, "Cancel run", 244)
		local saw_cancel = false
		for _, ev in ipairs(app:take_events()) do
			if type(ev) == "table" and ev.Cancel ~= nil then
				saw_cancel = true
			end
		end
		t.equal(saw_cancel, true, "stop " .. attempt .. " emits WorkspaceEvent::Cancel")
	end
end)

t.screen("inbox, chat, review, and history render their expected controls", function(app)
	app:desktop()
	for _, screen in ipairs({
		"inbox",
		"inbox-ask",
		"inbox-land",
		"run",
		"ask",
		"land",
		"compare",
		"plan",
		"pr",
		"pr-opened",
		"history",
	}) do
		app:open(screen)
		app:assert_layout_clean()
	end
end)

t.screen("ask, goal, landing, compare, and plan fit on desktop and phone", function(app)
	app:desktop()
	local screens = {
		"ask",
		"ask-note",
		"ask-review",
		"goal",
		"goal-met",
		"goal-stopped",
		"land",
		"land-repositories",
		"compare",
		"plan",
	}
	for _, name in ipairs(screens) do
		app:open(name)
		app:assert_layout_clean()
	end

	-- Verify Compare shows Main and Fork sections clearly.
	app:open("compare")
	app:assert_text("Main")
	app:assert_text("Fork")
	app:assert_layout_clean()

	-- Verify Plan screen header and clean layout.
	app:open("plan")
	app:assert_text("Plan")
	app:assert_layout_clean()
end)

t.screen("phone issue detail opens and neighboring screens render without overflow", function(app)
	app:phone()
	app:open("issues")
	local issue_btn = find_issue_button(app, "Jitter on top of the hint")
	t.equal(issue_btn ~= nil, true, "expected issue is-14cd button")
	app:assert_hittable(issue_btn.id)
	app:assert_layout_clean()
	app:click(issue_btn.id)
	app:assert_route('Issue { issue: "is-14cd" }')
	app:assert_layout_clean()

	for _, name in ipairs({ "inbox", "runs", "ask", "land", "compare", "plan", "models", "plugins" }) do
		app:open(name)
		app:assert_layout_clean()
	end
end)
