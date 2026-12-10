-- What an import shows (ADR 0044; heiko-memory's `ui::banner` and `ui::setup`):
-- the ways into an import, inline progress on the notes page, the banner on a
-- project whose repository other agents know, and the Memories step of
-- first-run setup. Each draws from `imports`, what `import.imports` says.
--
-- Their buttons and ticks carry out the plugin's actions: `act`, with
-- `{ act }` for the import (`import.act`); `import`, which starts one; and
-- `setup_choose` / `setup_start`, for the setup step.
local heiko = require("heiko")
local import = require("import")
local ui = heiko.ui

local M = {}

-- What the way into an import says.
M.IMPORT = "Import from Claude Code, Codex or Antigravity…"
-- What the project menu calls it: a menu is narrower than a page.
M.IMPORT_MENU = "Import from other agents…"

-- The same in the notes page's bar and setup step: one word.
M.IMPORT_SHORT = "Import"

local plural = heiko.count.plural

-- Whether either tool is on this computer.
function M.any_found(imports)
	return #(imports.found or {}) > 0
end

local function act(what)
	return { act = what }
end

-- A thing to tick, as a switch that shows `on` and carries out `action`
-- with `args`: `label` with `detail` under it.
local function tick(label, detail, on, action, args)
	return ui.switch(label, detail, on, action, args)
end

-- Starts an import of every listed repository (or `request.only`).
local function start(label, kind, request)
	return ui.button(label, "import", { request = request or {} }, kind)
end

local function running(imports)
	local p = imports and imports.progress
	return p ~= nil and p ~= json.null
end

-- The notes page's button, when either tool is on this computer and no import
-- is already running.
function M.import_button(imports)
	if not M.any_found(imports) or running(imports) then
		return nil
	end
	return start(M.IMPORT_SHORT, "plain")
end

-- A project menu's entry, when either tool is on this computer.
function M.menu(imports)
	if not M.any_found(imports) then
		return nil
	end
	return ui.button(M.IMPORT_MENU, "import", { request = {} }, "ghost", "note")
end

-- Inline progress shown at the top of the notes page while an import runs.
function M.progress(imports)
	local p = imports and imports.progress
	if p == nil or p == json.null then
		return nil
	end
	local lit = math.max(0, math.min(20, math.floor((tonumber(p.fraction) or 0) * 20 + 0.5)))
	return ui.stack({
		ui.row({
			ui.bars(lit, { total = 20 }),
			ui.toned(p.line or "", "neutral"),
			ui.button("Stop", "act", act("stop"), "plain"),
		}),
		ui.rule(),
	})
end

-- What the tools kept for the repository, in words.
local function kept(banner)
	local parts, tools = {}, {}
	for _, saved in ipairs(banner.saved) do
		local tool, n = saved[1], saved[2]
		local count
		if tool == "codex" then
			count = plural(n, "task summary", "task summaries")
		elseif tool == "antigravity" then
			count = plural(n, "artifact", "artifacts")
		else
			count = plural(n, "note", "notes")
		end
		table.insert(parts, count)
		table.insert(tools, import.label(tool))
	end
	if #tools == 1 then
		return tools[1] .. " kept " .. parts[1] .. " for " .. banner.folder .. "."
	elseif #tools == 2 then
		return tools[1] .. " kept " .. parts[1] .. " for " .. banner.folder .. ", and " .. tools[2] .. " " .. parts[2] .. "."
	elseif #tools > 2 then
		local rest = {}
		for i = 2, #tools - 1 do
			table.insert(rest, tools[i] .. " " .. parts[i])
		end
		return tools[1]
			.. " kept "
			.. parts[1]
			.. " for "
			.. banner.folder
			.. ", "
			.. table.concat(rest, ", ")
			.. ", and "
			.. tools[#tools]
			.. " "
			.. parts[#tools]
			.. "."
	end
	return "Other agents worked in " .. banner.folder .. "."
end

-- The banner on `repo`'s notes, when its tools know it, have unread items,
-- and no import is currently running.
function M.banner(repo, imports)
	if running(imports) then
		return nil
	end
	local banner = (imports.banners or {})[repo]
	if banner == nil then
		return nil
	end
	local buttons = {
		start(M.IMPORT_SHORT, "primary", { only = banner.places }),
		ui.button("Not now", "act", act({ act = "not_now", repo = repo }), "plain"),
	}
	return ui.stack({
		ui.heading("Other agents know this repository"),
		ui.text(kept(banner)),
		ui.row(buttons),
		ui.rule(),
	})
end

-- The setup step --------------------------------------------------------------

-- What the person chose so far, as the setup step keeps it: every part,
-- and not the folders heiko does not have.
function M.choice(kept_)
	local parts = {}
	for _, key in ipairs({ "claude_saved", "claude_chats", "codex_saved", "codex_chats", "antigravity_saved", "antigravity_chats" }) do
		parts[key] = not (kept_ and kept_.parts and kept_.parts[key] == false)
	end
	return { parts = parts, others = (kept_ and kept_.others) == true }
end

local PART_PREFIX = {
	claude_code = "claude_",
	codex = "codex_",
	antigravity = "antigravity_",
}

local function parts_key(tool, material)
	return (PART_PREFIX[tool] or (tool .. "_")) .. (material == "saved" and "saved" or "chats")
end

local function with(choice, change)
	local next = { parts = table.clone(choice.parts), others = choice.others }
	change(next)
	return next
end

-- `value`, nil for JSON's null.
local function given(value)
	if value == json.null then
		return nil
	end
	return value
end

-- A place as `import.matches` reads it: its folder and remote, or nil.
local function place_of(place)
	return { folder = given(place.folder), remote = given(place.remote) }
end

-- The repository's short name: `hello` of `octocat/hello`.
local function short(name)
	return string.match(name, "([^/]*)$") or name
end

-- One tool: what it has, what to read of it, and where it goes.
local function card(found, picked, choice)
	local tool = found.tool
	local folders = 0
	for _, folder in ipairs(found.folders) do
		if folder.saved > 0 then
			folders += 1
		end
	end
	local saved, saved_detail, chats, chats_detail
	if tool == "claude_code" then
		saved = "Its memory · " .. plural(found.saved, "note", "notes")
		saved_detail = "Notes it saved in " .. plural(folders, "folder", "folders") .. ". Copied as they are, without the model."
		chats = "Its chats · " .. plural(found.chats, "conversation", "conversations")
		chats_detail = "Your model reads them and writes down what was decided, fixed or preferred."
	elseif tool == "antigravity" then
		saved = "Its artifacts · " .. plural(found.saved, "artifact", "artifacts")
		saved_detail = "Plans, audits and walkthroughs Antigravity wrote. Your model splits them into notes."
		chats = "Its chats · " .. plural(found.chats, "conversation", "conversations")
		chats_detail = "Read in full by your model. It keeps going after setup."
	else
		saved = "Its memories · " .. plural(found.saved, "summary", "summaries")
		saved_detail = "What Codex kept from past tasks, grouped by folder. Your model splits them into notes."
		chats = "Its chats · " .. plural(found.chats, "session", "sessions")
		chats_detail = "Read in full by your model. It keeps going after setup."
	end
	local function what(material, label, detail)
		local key = parts_key(tool, material)
		local on = choice.parts[key] ~= false
		local next = with(choice, function(next)
			next.parts[key] = not on
		end)
		return tick(label, detail, on, "setup_choose", { choice = next })
	end
	local one, many = "note", "notes"
	if tool == "codex" then
		one, many = "summary", "summaries"
	elseif tool == "antigravity" then
		one, many = "artifact", "artifacts"
	end
	local rows = {}
	local claimed = {}
	for _, repo in ipairs(picked) do
		local count, label = 0, nil
		for n, folder in ipairs(found.folders) do
			if import.matches(place_of(folder.place), repo.folder, repo.remote) then
				claimed[n] = true
				count += folder.saved
				label = label or folder.label
			end
		end
		if label then
			table.insert(rows, { label, short(repo.name) .. " · " .. plural(count, one, many) })
		end
	end
	if found.about_you > 0 then
		table.insert(rows, { "about you, in any folder", "About you · " .. plural(found.about_you, one, many) })
	end
	local left = 0
	for n in ipairs(found.folders) do
		if not claimed[n] then
			left += 1
		end
	end
	if left > 0 then
		table.insert(rows, {
			plural(left, "other folder", "other folders"),
			choice.others and "kept for when you add them" or "left out",
		})
	end
	local table_rows = {}
	for _, r in ipairs(rows) do
		table.insert(table_rows, { ui.mono(r[1]), ui.text("→"), ui.text(r[2]) })
	end
	local path_label = "~/.claude"
	if tool == "codex" then
		path_label = "~/.codex"
	elseif tool == "antigravity" then
		path_label = "~/.gemini/antigravity"
	end
	return ui.card({
		ui.heading(import.label(tool)),
		ui.mono(path_label),
		what("saved", saved, saved_detail),
		what("chat", chats, chats_detail),
		ui.table({}, table_rows, { widths = { 4, 0.5, 4 } }),
	})
end

-- Whether any part of `choice` is read.
local function any(choice)
	for _, on in pairs(choice.parts) do
		if on then
			return true
		end
	end
	return false
end

-- The step's tree: a card for each tool found, whether to include folders
-- heiko does not have yet, and the button that starts the import.
function M.setup_tree(found, picked, choice)
	local children = {}
	for _, each in ipairs(found) do
		table.insert(children, card(each, picked, choice))
	end
	table.insert(
		children,
		tick(
			"Include other folders",
			nil,
			choice.others,
			"setup_choose",
			{ choice = with(choice, function(next)
				next.others = not choice.others
			end) }
		)
	)
	local request = nil
	if any(choice) then
		local only = {}
		for _, repo in ipairs(picked) do
			table.insert(only, { folder = repo.folder, remote = repo.remote })
		end
		request = { parts = choice.parts, only = only, others = choice.others }
	end
	table.insert(
		children,
		ui.row({
			ui.button(
				M.IMPORT_SHORT,
				"setup_start",
				{ request = request },
				request and "primary" or "plain"
			),
		})
	)
	return ui.stack(children)
end

-- The step, when either tool is on this computer: `{ step, at, title,
-- heading, detail, body }`.
function M.setup(imports, picked, choice)
	if not M.any_found(imports) then
		return nil
	end
	local names = {}
	for _, found in ipairs(imports.found) do
		table.insert(names, import.label(found.tool))
	end
	local on = #names == 1 and (names[1] .. " is") or (heiko.text.list(names) .. " are")
	return {
		step = "memories",
		at = "after_repositories",
		title = "Memories",
		heading = "Bring what your other agents learned",
		detail = on
			.. " on this computer. heiko can import what they remember into its own notes, for the repositories you picked and about you.",
		body = M.setup_tree(imports.found, picked, choice),
	}
end

return M
