-- The folders that are no skill, in the inbox (ADR 0075): one item of
-- the app, in every workspace, while any such folder is there; none once
-- each is fixed or removed, and none for folders that are skills.
local heiko = require("heiko")
local t = heiko.test
local g = t.gen

local function skill(name, description)
	return "---\nname: " .. name .. "\ndescription: " .. description .. "\n---\n\nDo it.\n"
end

-- What a folder may hold: a skill, or one of the ways it is none.
local KINDS = {
	good = function(name)
		return skill(name, "Does " .. name)
	end,
	no_description = function(name)
		return "---\nname: " .. name .. "\n---\n"
	end,
	plain = function()
		return "no frontmatter"
	end,
	bad_name = function()
		return skill("Bad Name", "x")
	end,
}

-- The app, with the person's folders `folders`: `{ [name] = kind }`.
local function app_of(folders)
	local files = {}
	for name, kind in pairs(folders) do
		files["/s/" .. name .. "/SKILL.md"] = KINDS[kind](name)
	end
	local r = t.run({ files = files, roots = { skills = "/s" } })
	return r:app(), r
end

t.property("the folders that are no skill are one item, and skills none", function(draw)
	local folders = draw(g.dicts(g.from_regex("[a-z]{1,6}", { fullmatch = true }), g.sampled_from({ "good", "no_description", "plain", "bad_name" }), { max = 6 }))
	local good, bad = 0, 0
	for _, kind in pairs(folders) do
		if kind == "good" then
			good += 1
		else
			bad += 1
		end
	end
	local app = app_of(folders)
	-- The row counts the skills and carries no mark.
	t.equal(app.nav, { detail = heiko.count.plural(good, "skill") })
	if bad == 0 then
		t.equal(app.inbox, nil, "every folder is a skill: nothing waits")
		return
	end
	t.equal(#app.inbox, 1)
	local item = app.inbox[1]
	t.equal({ item.id, item.icon, item.title }, { "not-skills", "skill", "Skills" })
	t.equal(item.line, bad == 1 and "1 folder is not a skill" or (bad .. " folders are not skills"))
	t.equal(item.actions, nil, "it is answered in the folder, not on a card")
	local reveals = t.ui.find(item.detail, "button")
	t.equal(#reveals, bad, "a way to each folder")
	for _, button in ipairs(reveals) do
		t.equal(button.action, "heiko.reveal")
		local name = string.match(button.args.path, "^/s/([^/]+)$")
		t.equal(folders[name] ~= nil and folders[name] ~= "good", true, "the folder of one that is none")
	end
	-- Each fixed or removed, the item is gone; its id stayed meanwhile.
	for name, kind in pairs(folders) do
		if kind ~= "good" then
			folders[name] = draw(g.booleans()) and "good" or nil
			local now = app_of(folders).inbox
			bad -= 1
			if bad == 0 then
				t.equal(now, nil)
			else
				t.equal(now[1].id, "not-skills")
			end
		end
	end
end, { cases = 100 })

t.case("a folder that is no skill says why, with the way to it", function()
	local app = app_of({ notes = "plain" })
	t.equal(app.inbox, {
		{
			id = "not-skills",
			icon = "skill",
			title = "Skills",
			line = "1 folder is not a skill",
			detail = heiko.ui.table({}, {
				{
					heiko.ui.mono("notes"),
					heiko.ui.stack({ heiko.ui.text("SKILL.md does not start with frontmatter (---)"), heiko.ui.mono("/s/notes") }),
					heiko.ui.button("Open folder", "heiko.reveal", { path = "/s/notes" }, "plain", nil, "small"),
				},
			}, { widths = { 2, 7, 1.5 } }),
		},
	})
end)

local SIZES = { "desktop", "phone" }

t.screen("the item's detail lays out cleanly on the desktop and a phone", function(app)
	local item = app_of({ a = "plain", ["a-folder-with-a-long-name-for-a-phone"] = "no_description", c = "bad_name" }).inbox[1]
	for _, size in ipairs(SIZES) do
		app[size](app)
		app:render_tree(item.detail)
		app:assert_layout_clean()
	end
end)
