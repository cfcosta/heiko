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

	start = function(_plan, _state, env)
		local paths = { format.FILE }
		local seen = { [format.FILE] = true }
		local repos = env and env.run and env.run.repos or {}
		for _, repo in ipairs(repos) do
			if type(repo.name) == "string" and repo.name ~= "" then
				local p = repo.name .. "/" .. format.FILE
				if not seen[p] then
					seen[p] = true
					table.insert(paths, p)
				end
			end
		end
		local sections = {}
		for _, path in ipairs(paths) do
			local ok, text = heiko.try(cmd.files.read(path, {
				limit = READ_LIMIT,
				lossy = true,
			}))
			if ok and type(text) == "string" then
				local section = format.section(text)
				if section ~= nil then
					table.insert(sections, section)
				end
			end
		end
		if #sections == 0 then
			return nil
		end
		return heiko.start({ instructions = table.concat(sections, "\n\n") })
	end,
})
