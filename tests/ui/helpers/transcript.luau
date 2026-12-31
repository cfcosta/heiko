-- Shared transcript checks for `tests/ui/*.luau` (`require("transcript")`).
local t = require("heiko").test

local transcript = {}

-- The row of `call` on the line of a session: the word of its mark
-- ("done", "working" or "failing") and the elements in the row. Nil when
-- the session has no such row.
function transcript.step(app, call)
	local elements = app:elements()
	local row = nil
	for _, el in ipairs(elements) do
		if el.id == "client-tool-" .. call then row = el end
	end
	if row == nil then return nil end
	local step = { row = row, mark = nil, inside = {} }
	for _, el in ipairs(elements) do
		if el ~= row and el.y >= row.y - 1 and el.y + el.h <= row.y + row.h + 1 and el.x >= row.x - 1 and el.x < row.x + row.w then
			if el.kind == "mark" then step.mark = el else table.insert(step.inside, el) end
		end
	end
	return step
end

-- The text `said` in the row of a step, or nil.
function transcript.said(step, said)
	for _, el in ipairs(step.inside) do
		if el.kind == "text" and el.text == said then return el end
	end
	return nil
end

-- Holds for a run whose calls bg1, bg2 and bg3 are background commands:
-- the first exited 0 after 12 s, the second exited 1 after 2 m 05 s and
-- the third still runs as process 7. Each receipt sits on its mark's
-- line, after the mark and inside a window `width` wide.
function transcript.background_rows_hold(app, width)
	app:assert_layout_clean()
	local want = {
		bg1 = { said = "exit 0 · 12 s", mark = "done" },
		bg2 = { said = "exit 1 · 2 m 05 s", mark = "failing" },
		bg3 = { said = "process 7", mark = "working" },
	}
	for call, row in pairs(want) do
		local step = assert(transcript.step(app, call), call .. " has its row")
		local mark = assert(step.mark, call .. " has its mark")
		t.equal(mark.text, row.mark, call .. "'s mark")
		local receipt = assert(transcript.said(step, row.said), call .. " says " .. row.said)
		t.equal(receipt.w > 0 and receipt.h > 0, true, call .. "'s receipt shows")
		t.equal(receipt.x >= 0 and receipt.x + receipt.w <= width + 1, true, call .. "'s receipt is on screen")
		t.equal(receipt.x >= mark.x + mark.w, true, call .. "'s receipt comes after its mark")
		local between = (receipt.y + receipt.h / 2) - (mark.y + mark.h / 2)
		t.equal(math.abs(between) < 12, true, call .. "'s receipt is on its mark's line")
	end
end

return transcript
