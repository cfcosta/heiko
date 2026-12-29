--!strict
-- The named agent's editable brief has one source. Its host mount is
-- absent from personal runs, the shared notes page and background jobs.
local heiko = require("@heiko")
local safety = require("./safety")
local files = heiko.cmd.files
local M = {}

local function path(): string?
	local root = heiko.await(files.roots())["agent-memory"]
	return if root then root .. "/context.md" else nil
end

local function read(file: string): string
	return safety.sanitize(heiko.await(files.read(file)))
end

function M.load(): (string?, string?)
	local file = path()
	if not file then return nil, nil end
	local ok, text = pcall(read, file)
	if not ok then return nil, "Could not read memory/context.md. Check the file and its 4096-byte limit." end
	return if text ~= "" then text else nil, nil
end

function M.call(args: { [string]: any }, _env: any): (string, { [string]: any })
	local file = assert(path(), "Only a named agent has workspace context.")
	if args.text == nil and args.previous == nil then
		local current = read(file)
		return if current == "" then "No workspace context yet." else current, { text = current }
	end
	if type(args.text) ~= "string" or type(args.previous) ~= "string" then
		error("Supply previous and text together to replace workspace context.", 0)
	end
	if args.previous ~= heiko.await(files.read(file)) then
		error("Workspace context changed or contains redacted text. Check memory/context.md before replacing it.", 0)
	end
	local why = safety.refusal(args.text)
	if why then error(why, 0) end
	local text, redacted = safety.redact(args.text)
	if #text > 4096 then error("Use up to 4096 UTF-8 bytes for workspace context.", 0) end
	heiko.await(files.write(file, text))
	return if text == "" then "Cleared workspace context." else "Saved workspace context.", { text = text, redacted = redacted }
end

return M
