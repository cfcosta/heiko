-- What stands on one page lines up: buttons without a frame with the words
-- around them, and the line of a session with every step on it.
local t = require("heiko").test
local ui = require("ui")

local PANEL = 244

local function text_at(app, said)
	for _, el in ipairs(app:elements()) do
		if el.kind == "text" and el.text == said and el.x >= PANEL then return el end
	end
	error("no text " .. said)
end

-- Where `said` starts, as a heading or as other text.
local function heading_x(app, said)
	for _, el in ipairs(app:elements()) do
		if el.kind == "heading" and el.text == said and el.x >= PANEL then return el.x end
	end
	return text_at(app, said).x
end

t.screen("the rows of a page start where its title does", function(app)
	app:desktop()
	for _, page in ipairs({
		{ screen = "active", title = "Active work", rows = { "Working 3", "Idle 9" } },
		{ screen = "mcp", title = "MCP servers", rows = { "linear", "git", "browser" } },
		{ screen = "agents", title = "Agents", rows = { "Agent" } },
		{ screen = "phones", title = "Phones", rows = { "Listen on", "Paired phones" } },
		{ screen = "outputs-page", title = "Outputs", rows = { "reports/latency.md · 3.9 KB · Run rerank-latency · v2" } },
	}) do
		app:open(page.screen)
		ui.assert_default_root(app)
		local start = heading_x(app, page.title)
		for _, said in ipairs(page.rows) do
			local gap = heading_x(app, said) - start
			t.equal(math.abs(gap) <= 4, true, string.format("%s: %q is %g px from the title", page.screen, said, gap))
		end
	end
end)

t.screen("the columns of the team stand under their headings", function(app)
	app:desktop()
	app:open("agents")
	local cell = text_at(app, "Nothing yet")
	t.equal(math.abs(cell.x - text_at(app, "Last").x) <= 1, true, "the last line stands under Last")
end)

t.screen("the pairing stays narrow in a wide window", function(app)
	app:resize(1920, 900)
	for _, screen in ipairs({ "pair", "pair-address" }) do
		app:open(screen)
		ui.assert_default_root(app)
		for _, el in ipairs(app:elements()) do
			-- The brand stands at the top left, as it does over the sidebar.
			if (el.kind == "button" or el.kind == "text") and el.text ~= "heiko" then
				local inside = el.x >= 1920 / 2 - 321 and el.x + el.w <= 1920 / 2 + 321
				t.equal(inside, true, screen .. ": " .. tostring(el.text) .. " stays in the column")
			end
		end
	end
end)

t.screen("the page that connects a model keeps its column in a wide window", function(app)
	app:resize(1920, 900)
	app:open("setup")
	local tiles = {}
	for _, el in ipairs(app:elements()) do
		if (el.kind == "button" or el.kind == "text") and el.text ~= "heiko" then
			local inside = el.x >= 1920 / 2 - 553 and el.x + el.w <= 1920 / 2 + 553
			t.equal(inside, true, tostring(el.text) .. " stays in the column")
		end
		if el.kind == "button" and string.find(el.text or "", ", %d+ models?$") then tiles[math.floor(el.x)] = true end
	end
	local columns = 0
	for _ in tiles do columns += 1 end
	t.equal(columns, 5, "the providers stand in five columns")
end)

t.screen("the line of a session runs along every step", function(app)
	app:desktop()
	for _, screen in ipairs({ "codemode", "background-commands" }) do
		app:open(screen)
		ui.assert_default_root(app)
		local rows = {}
		for _, el in ipairs(app:elements()) do
			if string.find(el.id or "", "^client%-tool%-") then rows[el.id] = el end
		end
		t.equal(next(rows) ~= nil, true, screen .. " has steps on its line")
		for id, row in rows do
			local line = nil
			for _, el in ipairs(app:elements()) do
				if el.w == 1 and string.find(el.id or "", id .. "/", 1, true) then line = el end
			end
			assert(line, screen .. ": " .. id .. " has the line")
			t.equal(math.abs(line.h - row.h) <= 1, true, screen .. ": the line is as tall as " .. id)
		end
	end
end)

t.screen("the line of a side chat runs past the records a step changed", function(app)
	app:resize(1440, 900)
	app:open("app")
	ui.assert_default_root(app)
	local chips = 0
	for _, chip in ipairs(app:elements()) do
		if chip.kind == "button" and string.find(chip.id or "", "^changed%-") then
			chips += 1
			local covered = false
			for _, line in ipairs(app:elements()) do
				if line.w == 1 and line.x < chip.x and line.x > chip.x - 24 and line.y <= chip.y and line.y + line.h >= chip.y + chip.h then
					covered = true
				end
			end
			t.equal(covered, true, tostring(chip.text) .. " stands beside the line")
		end
	end
	t.equal(chips, 2, "both steps lead to a record")
end)
