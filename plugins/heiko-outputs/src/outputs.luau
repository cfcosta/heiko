-- A run's outputs (ADR 0084): what the agent hands over to the person, kept
-- as a copy the moment it is handed over, and saved out to the person's
-- Downloads on their word.
local heiko = require("heiko")

local outputs = {}

-- Where the person's saves go: a folder the plugin writes.
outputs.FOLDER = "~/Downloads"

-- The most outputs one run keeps: handing over more refuses.
outputs.MAX = 50

-- Where the workspace's store keeps the run `run`'s outputs, and the one
-- at `path`.
function outputs.prefix(run)
	return "output/" .. run .. "/"
end

function outputs.key(run, path)
	return outputs.prefix(run) .. path
end

-- `raw` as a path in the run's workspace: trimmed, without `./`, and not
-- climbing out of it; or nil and why.
function outputs.path(raw)
	local path = heiko.text.trim(tostring(raw or ""))
	while string.sub(path, 1, 2) == "./" do
		path = string.sub(path, 3)
	end
	if path == "" then
		return nil, "Name the file to hand over: its path in the workspace"
	end
	if string.sub(path, 1, 1) == "/" or string.sub(path, 1, 1) == "~" then
		return nil, "`" .. path .. "` is outside the workspace: give a path in it"
	end
	for part in string.gmatch(path, "[^/]+") do
		if part == ".." then
			return nil, "`" .. path .. "` climbs out of the workspace: give a path in it"
		end
	end
	if string.sub(path, -1) == "/" then
		return nil, "`" .. path .. "` is a folder: hand over its files one by one"
	end
	return path
end

-- The last part of `path`: its file's name.
function outputs.name(path)
	return string.match(path, "([^/]+)$") or path
end

-- `bytes` as a person reads a size: `812 B`, `4.2 KB`, `1.3 MB`.
function outputs.size(bytes)
	bytes = tonumber(bytes) or 0
	if bytes < 1000 then
		return string.format("%d B", bytes)
	elseif bytes < 1000 * 1000 then
		return string.format("%.1f KB", bytes / 1000)
	end
	return string.format("%.1f MB", bytes / (1000 * 1000))
end

-- Newest handed over first; by path when two came at once.
function outputs.sort(list)
	table.sort(list, function(a, b)
		if a.at ~= b.at then
			return a.at > b.at
		end
		return a.path < b.path
	end)
	return list
end

local function unchanged(state)
	return state
end

-- The new copy `e` describes, a version after `before` (none for the
-- first): not saved yet, whatever the one before was.
local function handed(before, e)
	return {
		state = "handed",
		run = e.run,
		path = e.path,
		name = outputs.name(e.path),
		title = e.title,
		note = e.note,
		blob = e.blob,
		size = e.blob.size_bytes,
		at = e.at,
		first = before.first or e.at,
		version = (before.version or 0) + 1,
	}
end

-- One output's lifecycle, by its path in its run. The agent hands a file
-- over (`hand`): a new copy, the next version, waiting to be saved. The
-- person saves it (`save`, with where it went): the copy saved stays the
-- same, so saving again only says where it went last. Handing over again
-- after a save is a new version, not saved yet.
outputs.machine = heiko.machine({
	states = {
		none = {},
		handed = { "run", "path", "name", "title?", "note?", "blob", "size", "at", "first", "version" },
		saved = { "run", "path", "name", "title?", "note?", "blob", "size", "at", "first", "version", "saved" },
	},
	initial = { state = "none" },
	strict = true,
	on = {
		hand = {
			["none|handed|saved"] = handed,
		},
		save = {
			["handed|saved"] = function(before, e)
				local after = table.clone(before)
				after.state = "saved"
				after.saved = e.saved
				return after
			end,
			none = unchanged,
		},
	},
})

-- The record of a file handed over at `at`, after `before` (the one at
-- the same path, if any): a new copy, a version more, not saved yet.
function outputs.record(run, path, blob, title, note, at, before)
	return outputs.machine:step(before or outputs.machine.initial, {
		event = "hand",
		run = run,
		path = path,
		blob = blob,
		title = title,
		note = note,
		at = at,
	})
end

-- `one` saved to `saved`.
function outputs.saved(one, saved)
	return outputs.machine:step(one, { event = "save", saved = saved })
end

-- Where the person saw it saved: the folder's name, then the file's.
function outputs.shown(saved)
	return outputs.FOLDER .. "/" .. outputs.name(tostring(saved))
end

return outputs
