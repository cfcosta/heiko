-- Readers for what other coding agents kept on this computer (ADR 0044):
-- Claude Code's memory notes and chats, Codex's memories, task summaries
-- and sessions, and Antigravity's artifacts and transcripts.
--
-- Each reader takes `files` (`host.files`) and the person's home, never
-- the process's: the app gives the real one, tests a folder of their own.
-- Readers only read. A scan lists what there is, cheaply: paths, sizes,
-- the folder each was about. Reading an item gives a note as the tool
-- saved it (`{ note = … }`), or text for the person's model (`{ text,
-- offset }`). What a tool wrote is data: it is shown to the model fenced
-- as such, and every note made of it goes through the checks every note
-- does.
--
-- The formats change without notice, so the readers take only what they
-- need and skip what they cannot read: a file that does not read is
-- named, not fatal.
--
-- An item: `{ tool, material, path, key, place, about_you, fingerprint,
-- size, session, date, section }`, `tool` "claude_code", "codex" or
-- "antigravity", `material` "saved" or "chat", `place` `{ folder, remote }`
-- or nil, its `key` in the checkpoint the path, with `#` and the section
-- for a part of a file.

local heiko = require("heiko")

local read = {}

read.CLAUDE = "claude_code"
read.CODEX = "codex"
read.ANTIGRAVITY = "antigravity"
read.SAVED = "saved"
read.CHAT = "chat"

-- The index Claude Code keeps beside its notes: not a note.
read.INDEX = "MEMORY.md"

-- Codex's record of the Claude Code chats it imported.
read.IMPORTS = "external_agent_session_imports.json"

-- How much of a tool call's arguments, and of its result, a chat shows
-- the model.
local CALL_CHARS = 300
local RESULT_CHARS = 400

-- How many of a chat's first lines are looked at for where and when it
-- ran.
local HEAD_LINES = 64

-- The most one read takes of a file: what `host.files.read` gives.
read.MAX_BYTES = 8 * 1024 * 1024

-- What a head's first read takes; it reads more while it lacks lines.
local HEAD_BYTES = 64 * 1024

-- Text ---------------------------------------------------------------

-- `text` without white space at its start.
local trim_start = heiko.text.trim_start

-- Whether `text` starts with `prefix`.
local starts = heiko.text.starts_with

-- Whether `text` ends with `suffix`.
local ends = heiko.text.ends_with

-- The lines of `text` as Rust's `str::lines` gives them: split at `\n`,
-- a `\r` before it dropped, no empty line after a last `\n`.
read.lines = heiko.text.lines

-- The components of a path, as Rust's `Path::components` gives them for
-- the plain paths a tool writes: `/` first for an absolute one.
local function components(path)
	local out = {}
	if starts(path, "/") then
		table.insert(out, "/")
	end
	for part in string.gmatch(path, "[^/]+") do
		if part ~= "." or #out == 0 then
			table.insert(out, part)
		end
	end
	return out
end

-- Whether path `a` sorts before path `b`, component by component.
function read.path_less(a, b)
	local x, y = components(a), components(b)
	for i = 1, math.min(#x, #y) do
		if x[i] ~= y[i] then
			return x[i] < y[i]
		end
	end
	return #x < #y
end

-- Whether the path `path` is `base` or inside it, component by component.
function read.path_under(path, base)
	local x, y = components(path), components(base)
	if #y > #x then
		return false
	end
	for i = 1, #y do
		if x[i] ~= y[i] then
			return false
		end
	end
	return true
end

-- `dir` and `name` joined.
local function join(dir, name)
	if ends(dir, "/") then
		return dir .. name
	end
	return dir .. "/" .. name
end
read.join = join

-- The last part of `path`.
local function file_name(path)
	return string.match(path, "([^/]+)/*$") or path
end

-- A file name's extension, as Rust's `Path::extension` reads it: after
-- the last `.`, unless that dot starts the name.
local function extension(name)
	local dot = string.match(name, "^.*()%.")
	if dot == nil or dot == 1 then
		return nil
	end
	return string.sub(name, dot + 1)
end

-- A file name without its extension, as Rust's `Path::file_stem` gives it.
local function stem(name)
	local dot = string.match(name, "^.*()%.")
	if dot == nil or dot == 1 then
		return name
	end
	return string.sub(name, 1, dot - 1)
end

-- `path` as the person writes it: under `~` when it is in `home`.
function read.show(home, path)
	if home ~= nil and read.path_under(path, home) then
		local rest = string.sub(path, #home + 1)
		rest = string.gsub(rest, "^/+", "")
		return "~/" .. rest
	end
	return path
end

-- `text` cut to `max` characters, marked when it was.
function read.cut(text, max)
	local head, more = heiko.text.prefix(text, max)
	if more then
		return head .. "… (cut)"
	end
	return text
end

-- The day of an ISO 8601 time: `2026-10-04` of `2026-10-04T12:00:00Z`.
function read.day(time)
	if type(time) ~= "string" then
		return nil
	end
	local day = string.sub(time, 1, 10)
	if string.match(day, "^%d%d%d%d%-%d%d%-%d%d$") == nil then
		return nil
	end
	return day
end

-- FNV-1a, 64 bits, over `text`'s bytes, as 16 hex digits: stable across
-- runs and builds. The hash is two 32-bit halves, as Luau's numbers hold
-- 53 bits.
function read.fnv(text)
	local hi, lo = 0xcbf29ce4, 0x84222325
	for i = 1, #text do
		lo = bit32.bxor(lo, string.byte(text, i))
		-- × 0x100000001b3: × 0x1b3, and the low half shifted 40 bits up.
		local low = lo * 0x1b3
		local carry = low // 0x100000000
		local high = hi * 0x1b3 + carry + (lo * 0x100) % 0x100000000
		lo = low % 0x100000000
		hi = high % 0x100000000
	end
	return string.format("%08x%08x", hi, lo)
end

-- A hash of a section's text, for its fingerprint.
function read.of_text(text)
	return "h" .. read.fnv(text)
end

-- A file's size and modification time, as a listing gives them.
local function of_file(entry)
	return string.format("%d:%d", entry.size, entry.modified or 0)
end

-- Cuts `text` into chunks of at most `max` bytes (or one character, when
-- `max` is less), between entries (a blank line before a `[`) where it
-- can, else between lines, else anywhere on a character boundary.
-- Joined, they are `text`.
function read.chunks(text, max)
	max = math.max(max, 1)
	local out = {}
	local rest = text
	while #rest > max do
		local window = (heiko.text.cut_bytes(rest, max))
		local cut = #window
		local entry = nil
		local from = 1
		while true do
			local found = string.find(window, "\n\n[", from, true)
			if found == nil then
				break
			end
			entry = found
			from = found + 1
		end
		local line = string.match(window, "^.*()\n")
		if entry ~= nil and entry > 1 then
			cut = entry - 1 + 2
		elseif line ~= nil and line > 1 then
			cut = line
		end
		if cut == 0 then
			local second = utf8.offset(rest, 2)
			cut = second and second - 1 or 1
		end
		table.insert(out, string.sub(rest, 1, cut))
		rest = string.sub(rest, cut + 1)
	end
	if rest ~= "" then
		table.insert(out, rest)
	end
	return out
end

-- JSON ----------------------------------------------------------------

-- A decoded line, or nil when it is not JSON.
local function decode(line)
	local ok, value = pcall(json.decode, line)
	if not ok then
		return nil
	end
	return value
end

-- `value` when it is a string.
local function str(value)
	if type(value) == "string" then
		return value
	end
	return nil
end

-- A table's field, nil for anything not a table.
local function field(value, key)
	if type(value) ~= "table" then
		return nil
	end
	local found = value[key]
	if found == json.null then
		return nil
	end
	return found
end

-- Files ---------------------------------------------------------------

-- What `dir` holds, `{ name, dir, size, modified }` each, by name; none
-- when it does not list.
local function list(files, dir)
	local ok, found = pcall(files.list, dir)
	if not ok or type(found) ~= "table" then
		return {}
	end
	return found
end

-- A file's text, or nil and why.
local function text_of(files, path)
	local ok, text = pcall(files.read, path)
	if not ok then
		return nil, tostring(text)
	end
	return text
end

-- Lists every directory in `dirs` in order, batching when `files.list_many`
-- is available so large home folders stay well within the hook step limit.
local function list_many(files, dirs)
	if #dirs == 0 then
		return {}
	end
	if files.list_many ~= nil then
		return files.list_many(dirs)
	end
	local out = {}
	for i, dir in ipairs(dirs) do
		out[i] = list(files, dir)
	end
	return out
end

-- Reads every `{ path, options }` in `specs` in order, batching when
-- `files.read_many` is available.
local function read_many(files, specs)
	if #specs == 0 then
		return {}
	end
	if files.read_many ~= nil then
		return files.read_many(specs)
	end
	local out = {}
	for i, spec in ipairs(specs) do
		local ok, text = pcall(files.read, spec.path, spec.options)
		if ok then
			out[i] = { ok = true, text = text }
		else
			out[i] = { ok = false, error = tostring(text) }
		end
	end
	return out
end

-- Resolves the Git remote of each path in `paths` in order, batching when
-- `files.remote_many` is available.
local function remote_many(files, paths)
	if #paths == 0 then
		return {}
	end
	if files.remote_many ~= nil then
		return files.remote_many(paths)
	end
	local out = {}
	for i, path in ipairs(paths) do
		local ok, found = pcall(files.remote, path)
		if ok then
			out[i] = { ok = true, url = type(found) == "table" and found.url or nil }
		else
			out[i] = { ok = false, error = tostring(found) }
		end
	end
	return out
end

local function parent_dir(path)
	if path == "/" then
		return nil
	end
	local parent = string.match(path, "^(.*)/[^/]*$")
	if parent == nil then
		return nil
	end
	return parent == "" and "/" or parent
end

-- Resolves remotes for every folder in `folders` in batched `remote_many`
-- rounds (walking up parent directories when a folder no longer exists) and
-- populates `known[folder] = { remote = url or false }`.
local function preload_remotes(files, known, folders)
	local pending = {}
	local seen_orig = {}
	for _, folder in ipairs(folders) do
		if type(folder) == "string" and known[folder] == nil and not seen_orig[folder] then
			seen_orig[folder] = true
			table.insert(pending, { orig = folder, cur = folder })
		end
	end
	if #pending == 0 then
		return
	end
	local path_result = {}
	while #pending > 0 do
		local to_query = {}
		local seen_cur = {}
		for _, item in ipairs(pending) do
			if path_result[item.cur] == nil and not seen_cur[item.cur] then
				seen_cur[item.cur] = true
				table.insert(to_query, item.cur)
			end
		end
		if #to_query > 0 then
			local answers = remote_many(files, to_query)
			for i, path in ipairs(to_query) do
				path_result[path] = answers[i] or { ok = false }
			end
		end
		local next_pending = {}
		for _, item in ipairs(pending) do
			local res = path_result[item.cur]
			if res ~= nil and res.ok then
				known[item.orig] = { remote = res.url or false }
			else
				local parent = parent_dir(item.cur)
				if parent == nil then
					known[item.orig] = { remote = false }
				else
					table.insert(next_pending, { orig = item.orig, cur = parent })
				end
			end
		end
		pending = next_pending
	end
end

-- The files in `entries` ending in `.ext`, `{ path, entry }` each, sorted.
local function filter_files(dir, entries, ext)
	local found = {}
	for _, entry in ipairs(entries) do
		if not entry.dir and extension(entry.name) == ext then
			table.insert(found, { path = join(dir, entry.name), entry = entry })
		end
	end
	table.sort(found, function(a, b)
		return read.path_less(a.path, b.path)
	end)
	return found
end

-- The files in `dir` ending in `.ext`, `{ path, entry }` each, sorted.
local function files_in(files, dir, ext)
	return filter_files(dir, list(files, dir), ext)
end

-- Each folder's place, its remote read once.
function read.remotes(files)
	local known = {}
	return function(folder)
		if known[folder] == nil then
			known[folder] = { remote = read.remote(files, folder) or false }
		end
		return { folder = folder, remote = known[folder].remote or nil }
	end
end

-- The remote of the repository holding `folder`, as its config writes it:
-- of the nearest folder above it that is there when it is gone: the path
-- is walked up.
function read.remote(files, folder)
	local path = folder
	while true do
		local ok, found = pcall(files.remote, path)
		if ok then
			return found and found.url or nil
		end
		if path == "/" then
			return nil
		end
		local parent = string.match(path, "^(.*)/[^/]*$")
		if parent == nil then
			return nil
		end
		path = parent == "" and "/" or parent
	end
end

-- The whole lines of the file at `path` from `offset`, and the offset
-- after them: what a chat read again later starts at. A file that shrank
-- below `offset` (its `size` now) was written again: it is read whole. At
-- most one read's bytes are taken; the rest waits for the next.
function read.lines_from(files, path, offset, size)
	if offset > size then
		offset = 0
	end
	local text = files.read(path, { offset = offset, limit = read.MAX_BYTES, lossy = true })
	local whole = string.match(text, "^.*()\n") or 0
	if whole > 0 and string.find(text, "\u{FFFD}", 1, true) then
		-- Bytes that were not UTF-8 read as more bytes than they were:
		-- how far the lines go is counted on the bytes themselves.
		local raw = read.base64(files.read(path, { offset = offset, limit = read.MAX_BYTES, bytes = true }))
		local last = string.match(raw, "^.*()\n") or 0
		text = files.read(path, { offset = offset, limit = last, lossy = true })
		return text, offset + last
	end
	return string.sub(text, 1, whole), offset + whole
end

-- The bytes base64 `text` holds.
read.base64 = base64.decode

-- Batched `first_lines` for many `{ path, size }` items: reads the initial
-- `HEAD_BYTES` slice of every item in parallel, escalating in batched rounds
-- only for files that still need more lines (unless `done(lines)` says we
-- already have enough) and batching any non-UTF-8 byte re-reads at the end.
local function first_lines_many(files, items, count, done)
	if #items == 0 then
		return {}
	end
	local out = {}
	local pending = {}
	for i = 1, #items do
		pending[i] = i
	end
	local need_bytes = {}
	local limit = HEAD_BYTES
	while #pending > 0 do
		local cap = math.min(limit, read.MAX_BYTES)
		local specs = {}
		for j, idx in ipairs(pending) do
			specs[j] = { path = items[idx].path, options = { limit = cap, lossy = true } }
		end
		local results = read_many(files, specs)
		local next_pending = {}
		for j, idx in ipairs(pending) do
			local item = items[idx]
			local res = results[j]
			if res == nil or not res.ok then
				out[idx] = {}
			else
				local text = res.text
				local all = cap >= item.size or cap >= read.MAX_BYTES
				local lines = read.lines(text)
				if not all and string.sub(text, -1) ~= "\n" then
					-- The last line may go on past what was read.
					table.remove(lines)
				end
				local enough = #lines >= count or all or (done ~= nil and done(lines))
				if enough then
					if string.find(text, "\u{FFFD}", 1, true) then
						table.insert(need_bytes, { idx = idx, path = item.path, cap = cap, lines = lines })
					else
						local slice = {}
						for k = 1, math.min(count, #lines) do
							slice[k] = lines[k]
						end
						out[idx] = slice
					end
				else
					table.insert(next_pending, idx)
				end
			end
		end
		pending = next_pending
		if cap >= read.MAX_BYTES then
			break
		end
		limit *= 4
	end
	if #need_bytes > 0 then
		local byte_specs = {}
		for j, nb in ipairs(need_bytes) do
			byte_specs[j] = { path = nb.path, options = { limit = nb.cap, bytes = true } }
		end
		local byte_results = read_many(files, byte_specs)
		for j, nb in ipairs(need_bytes) do
			local res = byte_results[j]
			local raw = (res ~= nil and res.ok) and read.lines(read.base64(res.text)) or {}
			local slice = {}
			for k = 1, math.min(count, #nb.lines) do
				if raw[k] == nil or utf8.len(raw[k]) == nil then
					break
				end
				slice[k] = nb.lines[k]
			end
			out[nb.idx] = slice
		end
	end
	return out
end

-- Claude Code -----------------------------------------------------------

-- The name Claude Code gives the folder of `path`'s chats: every character
-- but an ASCII letter or digit written `-`.
function read.encode(path)
	local out = {}
	for _, c in utf8.codes(path) do
		local ascii = c < 128 and string.match(string.char(c), "%w") ~= nil
		table.insert(out, ascii and string.char(c) or "-")
	end
	return table.concat(out)
end

-- Decodes every encoded Claude Code project name in `names` in order,
-- sharing directory listings across names and batching frontier reads via
-- `list_many` while preserving the exact longest-first DFS backtracking order.
local function decode_many(files, names)
	if #names == 0 then
		return {}
	end
	if files.decode_many ~= nil then
		return files.decode_many(names)
	end
	local dir_cache = {}
	local tasks = {}
	for i, name in ipairs(names) do
		tasks[i] = {
			stack = { { dir = "/", rest = name } },
			done = false,
			result = nil,
		}
	end
	while true do
		local needed = {}
		local seen = {}
		local any_active = false
		for _, task in ipairs(tasks) do
			if not task.done then
				while #task.stack > 0 do
					local frame = task.stack[#task.stack]
					if frame.rest == "" then
						task.result = frame.dir
						task.done = true
						break
					end
					-- Every component starts with what `/` became.
					if string.sub(frame.rest, 1, 1) ~= "-" then
						table.remove(task.stack)
					else
						local entries = dir_cache[frame.dir]
						if entries == nil then
							if not seen[frame.dir] then
								seen[frame.dir] = true
								table.insert(needed, frame.dir)
							end
							any_active = true
							break
						end
						table.remove(task.stack)
						local rest = string.sub(frame.rest, 2)
						local fits = {}
						for _, entry in ipairs(entries) do
							local encoded = read.encode(entry.name)
							if starts(rest, encoded) then
								local after = string.sub(rest, #encoded + 1)
								if after == "" or string.sub(after, 1, 1) == "-" then
									table.insert(fits, { name = entry.name, len = #encoded, dir = entry.dir })
								end
							end
						end
						-- The longest first: `heiko-agent` before `heiko`.
						table.sort(fits, function(a, b)
							if a.len ~= b.len then
								return a.len > b.len
							end
							return a.name < b.name
						end)
						-- Push in reverse so `fits[1]` sits on top of the stack.
						for j = #fits, 1, -1 do
							local fit = fits[j]
							if fit.dir then
								table.insert(task.stack, {
									dir = join(frame.dir, fit.name),
									rest = string.sub(rest, fit.len + 1),
								})
							end
						end
					end
				end
				if not task.done and #task.stack == 0 then
					task.done = true
				end
			end
		end
		if not any_active or #needed == 0 then
			break
		end
		local listed = list_many(files, needed)
		for i, dir in ipairs(needed) do
			dir_cache[dir] = listed[i] or {}
		end
	end
	local out = {}
	for i, task in ipairs(tasks) do
		out[i] = task.result
	end
	return out
end

-- The existing folder whose `encode` is `name`, found by walking from `/`
-- along folders whose names fit; nil when none does.
function read.decode(files, name)
	return decode_many(files, { name })[1]
end

-- A non-empty string representation of a YAML scalar value, or nil.
local function yaml_text(value)
	if value == nil or value == json.null or type(value) == "table" then
		return nil
	end
	local s = heiko.text.trim(tostring(value))
	return s ~= "" and s or nil
end

-- A memory note file: its front matter between `---` lines, then its
-- body. `path` names it when it has no `name`. Gives `{ kind, title,
-- description, body, about_you }`, or nil and why.
function read.parse_note(text, path)
	text = string.gsub(text, "\r\n", "\n")
	if not starts(text, "---\n") then
		return nil, "no front matter"
	end
	local rest = string.sub(text, 5)
	local front, body
	local at = string.find(rest, "\n---", 1, true)
	if at ~= nil then
		local after = string.sub(rest, at + 4)
		local newline = string.find(after, "\n", 1, true)
		body = newline and string.sub(after, newline + 1) or ""
		front = string.sub(rest, 1, at - 1)
	elseif starts(rest, "---") then
		front, body = "", (string.gsub(rest, "^%-+", ""))
	else
		return nil, "front matter never ends"
	end
	local ok, doc = pcall(yaml.decode, front)
	local fields = (ok and type(doc) == "table") and doc or {}
	local metadata = type(fields.metadata) == "table" and fields.metadata or nil
	local kind = (metadata and yaml_text(metadata.type)) or yaml_text(fields.type) or ""
	local about_you = kind == "user" or kind == "feedback"
	body = heiko.text.trim(body)
	local name = stem(file_name(path))
	name = string.gsub(name, "[-_]", " ")
	local title = heiko.text.one_line(yaml_text(fields.name) or name)
	if title == "" then
		return nil, "no name"
	end
	local raw_desc = yaml_text(fields.description)
	local description = raw_desc and heiko.text.one_line(raw_desc) or ""
	if description == "" then
		description = nil
		for _, line in ipairs(read.lines(body)) do
			if heiko.text.trim(line) ~= "" then
				description = heiko.text.one_line(line)
				break
			end
		end
		description = description or title
	end
	return {
		kind = about_you and "preference" or "fact",
		title = title,
		description = description,
		body = body,
		about_you = about_you,
	}
end

-- What the start of a chat says: where it ran, and when.
local function head_from_lines(lines)
	local found = {}
	for _, line in ipairs(lines) do
		local event = decode(line)
		if type(event) == "table" then
			if found.cwd == nil then
				found.cwd = str(field(event, "cwd"))
			end
			if found.date == nil then
				found.date = read.day(field(event, "timestamp"))
			end
			if found.cwd ~= nil and found.date ~= nil then
				break
			end
		end
	end
	return found
end

-- Every note and chat under `root` (`~/.claude`).
local function scan_claude(files, root, place_of, preload, scan)
	local projects = {}
	for _, entry in ipairs(list(files, join(root, "projects"))) do
		if entry.dir then
			table.insert(projects, { path = join(join(root, "projects"), entry.name), name = entry.name })
		end
	end
	table.sort(projects, function(a, b)
		return read.path_less(a.path, b.path)
	end)
	if #projects == 0 then
		return
	end
	-- Batch-list each project's root and `memory/` folder in one pass.
	local dirs = {}
	for _, project in ipairs(projects) do
		table.insert(dirs, project.path)
		table.insert(dirs, join(project.path, "memory"))
	end
	local listed = list_many(files, dirs)
	local all_chats = {}
	local all_notes = {}
	for i, project in ipairs(projects) do
		project.chats = filter_files(project.path, listed[2 * i - 1] or {}, "jsonl")
		for _, chat in ipairs(project.chats) do
			table.insert(all_chats, { path = chat.path, size = chat.entry.size, chat = chat })
		end
		project.notes = {}
		for _, note in ipairs(filter_files(join(project.path, "memory"), listed[2 * i] or {}, "md")) do
			if file_name(note.path) ~= read.INDEX then
				table.insert(project.notes, note)
				table.insert(all_notes, { path = note.path, note = note })
			end
		end
	end
	local chat_lines = first_lines_many(files, all_chats, HEAD_LINES, function(lines)
		local found = head_from_lines(lines)
		return found.cwd ~= nil and found.date ~= nil
	end)
	for i, item in ipairs(all_chats) do
		item.chat.head = head_from_lines(chat_lines[i] or {})
	end
	local note_specs = {}
	for i, item in ipairs(all_notes) do
		note_specs[i] = { path = item.path }
	end
	local note_reads = read_many(files, note_specs)
	for i, item in ipairs(all_notes) do
		local res = note_reads[i]
		item.note.text = (res ~= nil and res.ok) and res.text or nil
	end
	local to_decode_idx = {}
	local to_decode_names = {}
	for i, project in ipairs(projects) do
		local folder = nil
		for _, chat in ipairs(project.chats) do
			if chat.head.cwd ~= nil then
				folder = chat.head.cwd
				break
			end
		end
		project.folder = folder
		if folder == nil then
			table.insert(to_decode_idx, i)
			table.insert(to_decode_names, project.name)
		end
	end
	if #to_decode_names > 0 then
		local decoded = decode_many(files, to_decode_names)
		for j, idx in ipairs(to_decode_idx) do
			projects[idx].folder = decoded[j]
		end
	end
	local folders = {}
	for _, project in ipairs(projects) do
		if project.folder ~= nil then
			table.insert(folders, project.folder)
		end
	end
	preload(folders)
	for _, project in ipairs(projects) do
		local chats = project.chats
		local folder = project.folder
		local place = folder and place_of(folder) or nil
		for _, note in ipairs(project.notes) do
			local parsed = note.text and read.parse_note(note.text, note.path)
			if parsed == nil then
				table.insert(scan.failed, note.path)
			else
				table.insert(scan.items, {
					tool = read.CLAUDE,
					material = read.SAVED,
					key = note.path,
					path = note.path,
					place = place,
					about_you = parsed.about_you,
					fingerprint = of_file(note.entry),
					size = note.entry.size,
				})
			end
		end
		for _, chat in ipairs(chats) do
			table.insert(scan.items, {
				tool = read.CLAUDE,
				material = read.CHAT,
				key = chat.path,
				path = chat.path,
				session = stem(file_name(chat.path)),
				place = place,
				about_you = false,
				fingerprint = of_file(chat.entry),
				size = chat.entry.size,
				date = chat.head.date,
			})
		end
	end
end

-- `text` without `<system-reminder>` blocks.
local function without_reminders(text)
	local OPEN, CLOSE = "<system-reminder>", "</system-reminder>"
	local out = {}
	local rest = text
	while true do
		local at = string.find(rest, OPEN, 1, true)
		if at == nil then
			break
		end
		table.insert(out, string.sub(rest, 1, at - 1))
		local close = string.find(rest, CLOSE, at, true)
		if close == nil then
			rest = ""
		else
			rest = string.sub(rest, close + #CLOSE)
		end
	end
	table.insert(out, rest)
	return table.concat(out)
end

-- What `who` said, without the reminders tools add to it.
local function said_by(out, who, said)
	said = heiko.text.trim(without_reminders(said))
	if said ~= "" then
		table.insert(out, "[" .. who .. "]\n" .. said .. "\n\n")
	end
end

-- A chat's events from `offset` on, as text for the model: what the
-- person and the agent said, the calls it made and the start of what they
-- returned. Only whole lines are read; the offset given back is after the
-- last.
local function read_claude_chat(files, item, offset)
	local lines, after = read.lines_from(files, item.path, offset, item.size)
	local out = {}
	local events = 0
	for _, line in ipairs(read.lines(lines)) do
		local event = decode(line)
		if event ~= nil then
			events += 1
			local skip = field(event, "isSidechain") == true or field(event, "isMeta") == true
			local content = field(field(event, "message"), "content")
			local kind = field(event, "type")
			if not skip and kind == "user" then
				if type(content) == "string" then
					said_by(out, "user", content)
				elseif heiko.values.is_array(content) then
					for _, block in ipairs(content) do
						local what = field(block, "type")
						if what == "text" then
							said_by(out, "user", str(field(block, "text")) or "")
						elseif what == "tool_result" then
							local result = field(block, "content")
							local text = ""
							if type(result) == "string" then
								text = result
							elseif heiko.values.is_array(result) then
								local parts = {}
								for _, part in ipairs(result) do
									local said = str(field(part, "text"))
									if said ~= nil then
										table.insert(parts, said)
									end
								end
								text = table.concat(parts, "\n")
							end
							table.insert(out, "[result]\n" .. read.cut(heiko.text.trim(text), RESULT_CHARS) .. "\n\n")
						end
					end
				end
			elseif not skip and kind == "assistant" and heiko.values.is_array(content) then
				for _, block in ipairs(content) do
					local what = field(block, "type")
					if what == "text" then
						said_by(out, "assistant", str(field(block, "text")) or "")
					elseif what == "tool_use" then
						local name = str(field(block, "name")) or "tool"
						local input = field(block, "input")
						local args = input ~= nil and json.encode(input) or "null"
						table.insert(out, "[call " .. name .. "] " .. read.cut(args, CALL_CHARS) .. "\n\n")
					end
				end
			end
		end
	end
	if events == 0 and heiko.text.trim(lines) ~= "" then
		return nil, "not a Claude Code chat"
	end
	return { text = table.concat(out), offset = after }
end

-- Codex -----------------------------------------------------------------

-- The sections of `text` under lines starting with `marker`: what follows
-- the marker on its line, and the section, that line included.
local function sections(text, marker)
	local out = {}
	for _, line in ipairs(read.lines(text)) do
		if starts(line, marker) then
			table.insert(out, { heading = heiko.text.trim(string.sub(line, #marker + 1)), parts = {} })
		end
		local last = out[#out]
		if last ~= nil then
			table.insert(last.parts, line .. "\n")
		end
	end
	for _, section in ipairs(out) do
		section.text = table.concat(section.parts)
		section.parts = nil
	end
	return out
end

-- The `key: value` lines at the start of `text`, up to the first line that
-- is not one.
local function header(text)
	local found = {}
	for _, line in ipairs(read.lines(text)) do
		local colon = string.find(line, ":", 1, true)
		if colon == nil then
			break
		end
		local key = heiko.text.trim(string.sub(line, 1, colon - 1))
		if key == "" or string.match(key, "^[a-z_]+$") == nil then
			break
		end
		found[key] = heiko.text.trim(string.sub(line, colon + 1))
	end
	return found
end

-- The ids of the sessions Codex made of Claude Code's chats.
local function imported(files, root)
	local found = {}
	local text = text_of(files, join(root, read.IMPORTS))
	local imports = text and decode(text)
	local records = field(imports, "records")
	if heiko.values.is_array(records) then
		for _, record in ipairs(records) do
			local id = str(field(record, "imported_thread_id"))
			if id ~= nil then
				found[id] = true
			end
		end
	end
	return found
end

-- Every `.jsonl` under `dir`, its listing entry with it, traversed
-- level-by-level so directory listings are batched.
local function jsonl_under(files, dir, out)
	local pending = { dir }
	while #pending > 0 do
		local results = list_many(files, pending)
		local next_dirs = {}
		for i, parent in ipairs(pending) do
			for _, entry in ipairs(results[i] or {}) do
				local path = join(parent, entry.name)
				if entry.dir then
					table.insert(next_dirs, path)
				elseif extension(entry.name) == "jsonl" then
					table.insert(out, { path = path, entry = entry })
				end
			end
		end
		pending = next_dirs
	end
end

-- What a session's first line says, or nil.
local function parse_session_meta(first)
	local event = first and decode(first)
	if type(event) ~= "table" or field(event, "type") ~= "session_meta" then
		return nil
	end
	local meta = field(event, "payload")
	local source = field(meta, "source")
	return {
		id = str(field(meta, "id")),
		cwd = str(field(meta, "cwd")),
		date = read.day(str(field(meta, "timestamp")) or str(field(event, "timestamp"))),
		subagent = field(meta, "thread_source") == "subagent" or (type(source) == "table" and source.subagent ~= nil),
	}
end

-- The file's listing entry, or nil when it is not there.
local function entry_of(files, path)
	local dir, name = string.match(path, "^(.*)/([^/]+)$")
	if dir == nil then
		return nil
	end
	for _, entry in ipairs(list(files, dir == "" and "/" or dir)) do
		if entry.name == name and not entry.dir then
			return entry
		end
	end
	return nil
end

-- The items of the memory folder.
local function memories(files, dir, place_of, preload, scan)
	local index = join(dir, "MEMORY.md")
	local listed = {}
	local text = text_of(files, index)
	if text ~= nil then
		local parsed = sections(text, "# Task Group:")
		local index_cwds = {}
		local index_folders = {}
		for n, section in ipairs(parsed) do
			local heading = section.heading
			local dash = string.find(heading, " — ", 1, true)
			local cwd = heiko.text.trim(dash and string.sub(heading, 1, dash - 1) or heading)
			index_cwds[n] = cwd
			if starts(cwd, "/") then
				table.insert(index_folders, cwd)
			end
		end
		preload(index_folders)
		for n, section in ipairs(parsed) do
			for word in string.gmatch(heiko.text.one_line(section.text), "%S+") do
				local at = string.find(word, "rollout_summaries/", 1, true)
				if at ~= nil then
					local name = string.sub(word, at + #"rollout_summaries/")
					name = string.gsub(name, "[,);]+$", "")
					listed[name] = true
				end
			end
			local cwd = index_cwds[n]
			table.insert(scan.items, {
				tool = read.CODEX,
				material = read.SAVED,
				key = index .. "#" .. (n - 1),
				path = index,
				place = starts(cwd, "/") and place_of(cwd) or nil,
				about_you = false,
				fingerprint = read.of_text(section.text),
				size = #section.text,
				section = section.text,
			})
		end
	end
	local summary = join(dir, "memory_summary.md")
	local entry = entry_of(files, summary)
	if entry ~= nil then
		table.insert(scan.items, {
			tool = read.CODEX,
			material = read.SAVED,
			key = summary,
			path = summary,
			about_you = true,
			fingerprint = of_file(entry),
			size = entry.size,
		})
	end
	local threads = {}
	local rollouts = files_in(files, join(dir, "rollout_summaries"), "md")
	local rollout_specs = {}
	for i, rollout in ipairs(rollouts) do
		rollout_specs[i] = { path = rollout.path }
	end
	local rollout_reads = read_many(files, rollout_specs)
	local rollout_parsed = {}
	local rollout_folders = {}
	for i, rollout in ipairs(rollouts) do
		local res = rollout_reads[i]
		local body = (res ~= nil and res.ok) and res.text or nil
		if body == nil then
			table.insert(scan.failed, rollout.path)
		else
			local found = header(body)
			if found.thread_id ~= nil then
				threads[found.thread_id] = true
			end
			if not listed[file_name(rollout.path)] then
				table.insert(rollout_parsed, { rollout = rollout, found = found })
				if found.cwd ~= nil then
					table.insert(rollout_folders, found.cwd)
				end
			end
		end
	end
	preload(rollout_folders)
	for _, entry_item in ipairs(rollout_parsed) do
		local rollout = entry_item.rollout
		local found = entry_item.found
		table.insert(scan.items, {
			tool = read.CODEX,
			material = read.SAVED,
			key = rollout.path,
			path = rollout.path,
			place = found.cwd and place_of(found.cwd) or nil,
			about_you = false,
			fingerprint = of_file(rollout.entry),
			size = rollout.entry.size,
			session = found.thread_id,
			date = found.updated_at and read.day(found.updated_at) or nil,
		})
	end
	local raw = join(dir, "raw_memories.md")
	text = text_of(files, raw)
	if text ~= nil then
		local raw_parsed = {}
		local raw_folders = {}
		for _, section in ipairs(sections(text, "## Thread")) do
			local thread = string.gsub(heiko.text.trim(section.heading), "^`+", "")
			thread = string.gsub(thread, "`+$", "")
			if not threads[thread] then
				local newline = string.find(section.text, "\n", 1, true)
				local found = header(newline and string.sub(section.text, newline + 1) or "")
				table.insert(raw_parsed, { thread = thread, section = section, found = found })
				if found.cwd ~= nil then
					table.insert(raw_folders, found.cwd)
				end
			end
		end
		preload(raw_folders)
		for _, entry_item in ipairs(raw_parsed) do
			local found = entry_item.found
			local section = entry_item.section
			local thread = entry_item.thread
			table.insert(scan.items, {
				tool = read.CODEX,
				material = read.SAVED,
				key = raw .. "#" .. thread,
				path = raw,
				place = found.cwd and place_of(found.cwd) or nil,
				about_you = false,
				fingerprint = read.of_text(section.text),
				size = #section.text,
				session = thread,
				date = found.updated_at and read.day(found.updated_at) or nil,
				section = section.text,
			})
		end
	end
end

-- Everything under `root` (`~/.codex`).
local function scan_codex(files, root, place_of, preload, scan)
	memories(files, join(root, "memories"), place_of, preload, scan)
	local skip = imported(files, root)
	local sessions = {}
	jsonl_under(files, join(root, "sessions"), sessions)
	table.sort(sessions, function(a, b)
		return read.path_less(a.path, b.path)
	end)
	local session_specs = {}
	for i, session in ipairs(sessions) do
		session_specs[i] = { path = session.path, size = session.entry.size }
	end
	local session_lines = first_lines_many(files, session_specs, 1)
	local kept_sessions = {}
	local session_folders = {}
	for i, session in ipairs(sessions) do
		local meta = parse_session_meta((session_lines[i] or {})[1])
		if meta == nil then
			table.insert(scan.failed, session.path)
		elseif not meta.subagent and not (meta.id and skip[meta.id]) then
			table.insert(kept_sessions, { session = session, meta = meta })
			if meta.cwd ~= nil then
				table.insert(session_folders, meta.cwd)
			end
		end
	end
	preload(session_folders)
	for _, entry_item in ipairs(kept_sessions) do
		local session = entry_item.session
		local meta = entry_item.meta
		table.insert(scan.items, {
			tool = read.CODEX,
			material = read.CHAT,
			key = session.path,
			path = session.path,
			place = meta.cwd and place_of(meta.cwd) or nil,
			about_you = false,
			fingerprint = of_file(session.entry),
			size = session.entry.size,
			session = meta.id,
			date = meta.date,
		})
	end
end

-- Whether a user message is what Codex put in for the person: its
-- environment, the instructions files, permissions.
local function injected(text)
	text = trim_start(text)
	if starts(text, "# AGENTS.md") then
		return true
	end
	if not starts(text, "<") then
		return false
	end
	local name = string.match(string.sub(text, 2), "^([^>]*)")
	return name ~= "" and string.match(name, "^[a-z_]+$") ~= nil
end

-- A session from `offset` on, as text for the model.
local function read_codex_chat(files, item, offset)
	local lines, after = read.lines_from(files, item.path, offset, item.size)
	local out = {}
	local events = 0
	for _, line in ipairs(read.lines(lines)) do
		local event = decode(line)
		if event ~= nil then
			events += 1
			if field(event, "type") == "response_item" then
				local payload = field(event, "payload")
				local kind = field(payload, "type")
				if kind == "message" then
					local role = field(payload, "role")
					local who = (role == "user" or role == "assistant") and role or nil
					local content = field(payload, "content")
					if who ~= nil and heiko.values.is_array(content) then
						for _, part in ipairs(content) do
							local said = str(field(part, "text")) or ""
							if not (who == "user" and injected(said)) then
								said_by(out, who, said)
							end
						end
					end
				elseif kind == "function_call" or kind == "custom_tool_call" then
					local args = kind == "function_call" and field(payload, "arguments") or field(payload, "input")
					local name = str(field(payload, "name")) or "tool"
					table.insert(out, "[call " .. name .. "] " .. read.cut(str(args) or "", CALL_CHARS) .. "\n\n")
				elseif kind == "function_call_output" or kind == "custom_tool_call_output" then
					local output = field(payload, "output")
					local text = str(output)
					if text == nil then
						text = output ~= nil and json.encode(output) or "null"
					end
					table.insert(out, "[result]\n" .. read.cut(heiko.text.trim(text), RESULT_CHARS) .. "\n\n")
				end
			end
		end
	end
	if events == 0 and heiko.text.trim(lines) ~= "" then
		return nil, "not a Codex session"
	end
	return { text = table.concat(out), offset = after }
end

-- Antigravity -----------------------------------------------------------

-- Strips a leading `file://` scheme if present and returns an absolute path,
-- or nil when `raw` is not an absolute filesystem path.
local function normalize_local_path(raw)
	if type(raw) ~= "string" then
		return nil
	end
	local path = heiko.text.trim(raw)
	if starts(path, "file://") then
		path = string.sub(path, #"file://" + 1)
	end
	path = string.gsub(path, "/+$", "")
	if path == "" then
		return "/"
	end
	if not starts(path, "/") then
		return nil
	end
	return path
end

-- Whether `path` points inside Antigravity's own `.gemini` state folder
-- rather than a user workspace.
local function is_gemini_internal(path)
	return string.find(path, "/.gemini/", 1, true) ~= nil or ends(path, "/.gemini")
end

-- Extracts a workspace folder hint from an Antigravity transcript event's
-- text or tool call arguments, ignoring `.gemini` internal paths.
local function antigravity_cwd_from_event(event)
	local direct = normalize_local_path(field(event, "cwd") or field(event, "workspace"))
	if direct ~= nil and not is_gemini_internal(direct) then
		return direct
	end
	local content = str(field(event, "content"))
	if content ~= nil then
		local cmd_cwd = string.match(content, "Command Working Directory:%s*(/[^\r\n]+)")
		if cmd_cwd ~= nil then
			local clean = normalize_local_path(cmd_cwd)
			if clean ~= nil and not is_gemini_internal(clean) then
				return clean
			end
		end
		for uri in string.gmatch(content, "file://(/[^\"'%s<>%)%]]+)") do
			local clean = normalize_local_path(uri)
			if clean ~= nil and not is_gemini_internal(clean) then
				return clean
			end
		end
	end
	if field(event, "type") == "PLANNER_RESPONSE" then
		local calls = field(event, "tool_calls")
		if heiko.values.is_array(calls) then
			for _, tc in ipairs(calls) do
				local args = field(tc, "args")
				if type(args) == "table" then
					for _, key in ipairs({ "Cwd", "cwd", "DirectoryPath", "SearchPath" }) do
						local clean = normalize_local_path(args[key])
						if clean ~= nil and not is_gemini_internal(clean) then
							return clean
						end
					end
					for _, key in ipairs({ "Path", "AbsolutePath", "TargetFile", "path" }) do
						local clean = normalize_local_path(args[key])
						if clean ~= nil and not is_gemini_internal(clean) then
							return parent_dir(clean) or clean
						end
					end
				end
			end
		end
	end
	return nil
end

-- What the start of an Antigravity transcript says: whether it is a subagent
-- conversation, where it ran, when it started, and whether any JSON event
-- parsed at all.
local function antigravity_head_from_lines(lines)
	local found = { events = 0, subagent = false, has_user_input = false }
	local first_is_subagent = false
	for _, line in ipairs(lines) do
		local event = decode(line)
		if type(event) == "table" then
			found.events += 1
			local kind = field(event, "type")
			if found.events == 1 and kind == "SYSTEM_MESSAGE" then
				local content = str(field(event, "content")) or ""
				if
					field(event, "is_subagent") == true
					or (string.find(content, "[Message] timestamp=", 1, true) ~= nil and string.find(content, "sender=", 1, true) ~= nil)
				then
					first_is_subagent = true
				end
			end
			if kind == "USER_INPUT" then
				found.has_user_input = true
			end
			if found.date == nil then
				found.date = read.day(field(event, "created_at")) or read.day(field(event, "timestamp"))
			end
			if found.cwd == nil then
				found.cwd = antigravity_cwd_from_event(event)
			end
		end
	end
	found.subagent = first_is_subagent and not found.has_user_input
	return found
end

-- Parses `history.jsonl` text into a `conversationId -> workspace` table.
local function parse_antigravity_history(text)
	local map = {}
	if type(text) ~= "string" then
		return map
	end
	for _, line in ipairs(read.lines(text)) do
		local entry = decode(line)
		if type(entry) == "table" then
			local id = str(field(entry, "conversationId"))
			local ws = normalize_local_path(field(entry, "workspace"))
			if id ~= nil and ws ~= nil and not is_gemini_internal(ws) then
				map[id] = ws
			end
		end
	end
	return map
end

-- Every artifact and transcript under Antigravity's roots
-- (`~/.gemini/antigravity` and `~/.gemini/antigravity-cli`).
local function scan_antigravity(files, roots, place_of, preload, scan)
	local brain_dirs = {}
	local history_specs = {}
	for i, root in ipairs(roots) do
		brain_dirs[i] = join(root, "brain")
		history_specs[i] = { path = join(root, "history.jsonl") }
	end
	local brain_listings = list_many(files, brain_dirs)
	local history_reads = read_many(files, history_specs)

	local conversations = {}
	local hist_by_root = {}
	for i = 1, #roots do
		local res = history_reads[i]
		hist_by_root[i] = (res ~= nil and res.ok) and parse_antigravity_history(res.text) or {}
		local brain = brain_dirs[i]
		for _, entry in ipairs(brain_listings[i] or {}) do
			if entry.dir then
				table.insert(conversations, {
					root_idx = i,
					id = entry.name,
					path = join(brain, entry.name),
				})
			end
		end
	end
	if #conversations == 0 then
		return
	end
	table.sort(conversations, function(a, b)
		return read.path_less(a.path, b.path)
	end)

	-- Batch-list each conversation's root (for `*.md` artifacts) and its
	-- `.system_generated/logs` folder (for `transcript.jsonl`) in one pass.
	local conv_dirs = {}
	for _, conv in ipairs(conversations) do
		table.insert(conv_dirs, conv.path)
		table.insert(conv_dirs, join(conv.path, ".system_generated/logs"))
	end
	local conv_listed = list_many(files, conv_dirs)

	local with_hist = {}
	local without_hist = {}
	for i, conv in ipairs(conversations) do
		conv.artifacts = filter_files(conv.path, conv_listed[2 * i - 1] or {}, "md")
		conv.hist_cwd = hist_by_root[conv.root_idx][conv.id]
		for _, entry in ipairs(conv_listed[2 * i] or {}) do
			if not entry.dir and entry.name == "transcript.jsonl" then
				conv.transcript = {
					path = join(join(conv.path, ".system_generated/logs"), entry.name),
					entry = entry,
				}
				break
			end
		end
		if conv.transcript ~= nil then
			local item = { path = conv.transcript.path, size = conv.transcript.entry.size, conv = conv }
			if conv.hist_cwd ~= nil then
				table.insert(with_hist, item)
			else
				table.insert(without_hist, item)
			end
		end
	end

	-- Conversations already mapped in `history.jsonl` only need their first
	-- valid line for date and subagent check; unmapped ones scan up to
	-- `HEAD_LINES` for a workspace path hint.
	local with_hist_lines = first_lines_many(files, with_hist, HEAD_LINES, function(lines)
		local head = antigravity_head_from_lines(lines)
		return head.subagent or (head.date ~= nil and head.has_user_input)
	end)
	for i, item in ipairs(with_hist) do
		item.conv.head = antigravity_head_from_lines(with_hist_lines[i] or {})
	end

	local without_hist_lines = first_lines_many(files, without_hist, HEAD_LINES, function(lines)
		local head = antigravity_head_from_lines(lines)
		return head.subagent or (head.date ~= nil and head.cwd ~= nil)
	end)
	for i, item in ipairs(without_hist) do
		item.conv.head = antigravity_head_from_lines(without_hist_lines[i] or {})
	end

	local folders = {}
	for _, conv in ipairs(conversations) do
		local head = conv.head
		if head == nil or not head.subagent then
			conv.folder = conv.hist_cwd or (head and head.cwd) or nil
			if conv.folder ~= nil then
				table.insert(folders, conv.folder)
			end
		end
	end
	preload(folders)

	for _, conv in ipairs(conversations) do
		local head = conv.head
		if head == nil or not head.subagent then
			local place = conv.folder and place_of(conv.folder) or nil
			local date = head and head.date or nil
			for _, artifact in ipairs(conv.artifacts) do
				table.insert(scan.items, {
					tool = read.ANTIGRAVITY,
					material = read.SAVED,
					key = artifact.path,
					path = artifact.path,
					place = place,
					about_you = false,
					fingerprint = of_file(artifact.entry),
					size = artifact.entry.size,
					session = conv.id,
					date = date,
				})
			end
			if conv.transcript ~= nil then
				if head ~= nil and head.events == 0 and conv.transcript.entry.size > 0 then
					table.insert(scan.failed, conv.transcript.path)
				elseif head ~= nil and head.events > 0 then
					table.insert(scan.items, {
						tool = read.ANTIGRAVITY,
						material = read.CHAT,
						key = conv.transcript.path,
						path = conv.transcript.path,
						place = place,
						about_you = false,
						fingerprint = of_file(conv.transcript.entry),
						size = conv.transcript.entry.size,
						session = conv.id,
						date = date,
					})
				end
			end
		end
	end
end

-- An Antigravity transcript from `offset` on, as text for the model.
local function read_antigravity_chat(files, item, offset)
	local lines, after = read.lines_from(files, item.path, offset, item.size)
	local out = {}
	local events = 0
	for _, line in ipairs(read.lines(lines)) do
		local event = decode(line)
		if type(event) == "table" then
			events += 1
			local kind = field(event, "type")
			if kind == "USER_INPUT" then
				said_by(out, "user", str(field(event, "content")) or "")
			elseif kind == "PLANNER_RESPONSE" then
				local content = str(field(event, "content"))
				if content ~= nil then
					said_by(out, "assistant", content)
				end
				local calls = field(event, "tool_calls")
				if heiko.values.is_array(calls) then
					for _, tc in ipairs(calls) do
						local name = str(field(tc, "name")) or "tool"
						local args = field(tc, "args")
						local encoded = args ~= nil and json.encode(args) or "{}"
						table.insert(out, "[call " .. name .. "] " .. read.cut(encoded, CALL_CHARS) .. "\n\n")
					end
				end
			elseif kind == "GENERIC" then
				local content = str(field(event, "content"))
				if content ~= nil then
					local trimmed = heiko.text.trim(content)
					if trimmed ~= "" then
						table.insert(out, "[result]\n" .. read.cut(trimmed, RESULT_CHARS) .. "\n\n")
					end
				end
			end
		end
	end
	if events == 0 and heiko.text.trim(lines) ~= "" then
		return nil, "not an Antigravity transcript"
	end
	return { text = table.concat(out), offset = after }
end

-- Reading -----------------------------------------------------------------

-- `tool`'s folder under `home`: `~/.claude`, `~/.codex`, `~/.gemini/antigravity-cli`.
function read.root(home, tool)
	if tool == read.CLAUDE then
		return join(home, ".claude")
	elseif tool == read.CODEX then
		return join(home, ".codex")
	end
	return join(home, ".gemini/antigravity-cli")
end

-- All Antigravity roots under `home` (desktop IDE and CLI).
function read.antigravity_roots(home)
	return {
		join(home, ".gemini/antigravity"),
		join(home, ".gemini/antigravity-cli"),
	}
end

-- Every item the supported tools have under `home`: `{ items, failed }`,
-- `failed` the paths that did not read.
function read.scan(files, home)
	local scan = { items = {}, failed = {} }
	local known = {}
	local function place_of(folder)
		if known[folder] == nil then
			known[folder] = { remote = read.remote(files, folder) or false }
		end
		return { folder = folder, remote = known[folder].remote or nil }
	end
	local function preload(folders)
		preload_remotes(files, known, folders)
	end
	scan_claude(files, read.root(home, read.CLAUDE), place_of, preload, scan)
	scan_codex(files, read.root(home, read.CODEX), place_of, preload, scan)
	scan_antigravity(files, read.antigravity_roots(home), place_of, preload, scan)
	return scan
end

-- Reads `item`, from `offset` for a chat: `{ note }`, `{ text, offset }`,
-- or nil and why.
function read.item(files, item, offset)
	if item.tool == read.CLAUDE and item.material == read.SAVED then
		local text, why = text_of(files, item.path)
		if text == nil then
			return nil, why
		end
		local note, error = read.parse_note(text, item.path)
		if note == nil then
			return nil, error
		end
		return { note = note }
	elseif item.material == read.CHAT then
		local reader = read_codex_chat
		if item.tool == read.CLAUDE then
			reader = read_claude_chat
		elseif item.tool == read.ANTIGRAVITY then
			reader = read_antigravity_chat
		end
		local ok, found, why = pcall(reader, files, item, offset)
		if not ok then
			return nil, tostring(found)
		end
		return found, why
	end
	local text = item.section
	if text == nil then
		local why
		text, why = text_of(files, item.path)
		if text == nil then
			return nil, why
		end
	end
	return { text = text, offset = #text }
end

return read
