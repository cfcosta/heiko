-- heiko-agents-file: adds the workspace's `AGENTS.md` to a run's instructions
-- as it starts (ADR 0020, ADR 0070).
--
-- Read at each start, not each turn: instructions stay fixed for a run's
-- session (the prompt-cache / WebSocket delta rule), and a chat that edits
-- `AGENTS.md` sees its own version the next time it starts. A missing or
-- unreadable file adds nothing.
local heiko = require("heiko")
local cmd = heiko.cmd
local format = require("format")

-- Read 4 extra bytes past the 32 KiB cap so any valid 1–4 byte UTF-8
-- character starting at or before byte 32,768 finishes cleanly before
-- `format.cut_utf8` trims on an exact character boundary.
local READ_LIMIT = format.LIMIT + 4

return heiko.plugin({
	uses = { files = { "workspace" } },

	start = function()
		local ok, text = pcall(heiko.await, cmd.files.read(format.FILE, {
			limit = READ_LIMIT,
			lossy = true,
		}))
		if not ok or type(text) ~= "string" then
			return nil
		end
		local instructions = format.section(text)
		if instructions == nil then
			return nil
		end
		return heiko.start({ instructions = instructions })
	end,
})
