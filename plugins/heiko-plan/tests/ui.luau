-- heiko-plan on the screen, rendered by Rune: the plan's states in the
-- demo's run lay out cleanly at a desktop's size and a phone's, the
-- banner offers what the state allows, and Approve carries its version.
local heiko = require("heiko")
local t = heiko.test

local SIZES = { "desktop", "phone" }
local SCREENS = { "plan-first", "plan-first-drafting", "plan-first-editing", "plan-first-edited", "plan-first-approved" }

t.screen("a plan's states lay out cleanly on the desktop and a phone", function(app)
	for _, size in ipairs(SIZES) do
		for _, screen in ipairs(SCREENS) do
			app:open(screen)
			app[size](app)
			app:assert_layout_clean()
		end
	end
end)

t.screen("a waiting plan shows its version and Approve", function(app)
	app:open("plan-first")
	app:desktop()
	app:assert_text("Plan v1 waits for your approval")
	app:assert_text("Approve v1")
	app:assert_text("as seconds or an HTTP date")
end)

t.screen("the person's version waits for its own approval", function(app)
	app:open("plan-first-edited")
	app:desktop()
	app:assert_text("Plan v2 waits for your approval")
	app:assert_text("Approve v2")
	app:assert_text("by you")
end)

t.screen("an approved plan drops Approve", function(app)
	app:open("plan-first-approved")
	app:desktop()
	app:assert_text("Plan v2 approved")
	local found = false
	for _, el in ipairs(app:elements()) do
		if string.find(el.text or "", "Approve v", 1, true) then
			found = true
		end
	end
	t.equal(found, false, "no Approve once approved")
end)

t.screen("the editor opens on the plan's text", function(app)
	app:open("plan-first-editing")
	app:desktop()
	app:assert_text("Save as a new version")
	app:assert_text("Take the smaller of it")
end)
