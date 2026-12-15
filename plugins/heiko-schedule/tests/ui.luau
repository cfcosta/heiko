-- heiko-schedule on the screen, rendered by Rune: the chat's follow-ups,
-- the person's form, and a follow-up being moved lay out cleanly at a
-- desktop's size and a phone's, and each offers its ways on.
local heiko = require("heiko")
local t = heiko.test

local SCREENS = { "scheduled", "scheduled-composing", "scheduled-rescheduling" }

t.screen("follow-ups lay out cleanly on the desktop and a phone", function(app)
	for _, size in ipairs({ "desktop", "phone" }) do
		for _, screen in ipairs(SCREENS) do
			app:open(screen)
			app[size](app)
			app:assert_layout_clean()
		end
	end
end)

t.screen("each follow-up can be moved or cancelled", function(app)
	app:open("scheduled")
	app:desktop()
	app:click("Follow-ups")
	app:assert_text("Follow-ups")
	app:assert_text("Reschedule")
	app:assert_text("Cancel")
end)

t.screen("the person's form offers quick times and a typed one", function(app)
	app:open("scheduled-composing")
	app:desktop()
	app:click("Follow-ups")
	app:assert_text("In 1 hour")
	app:assert_text("Tomorrow")
	app:assert_text("Schedule")
end)

t.screen("a follow-up being moved offers where to", function(app)
	app:open("scheduled-rescheduling")
	app:desktop()
	app:click("Follow-ups")
	app:assert_text("Move")
	app:assert_text("by you")
end)
