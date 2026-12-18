-- Shared transcript checks for `tests/ui/*.luau` (`require("transcript")`).
local t = require("heiko").test

local transcript = {}

-- Holds for a run whose calls bg1, bg2 and bg3 are background commands:
-- the first exited 0 after 12 s, the second exited 1 after 2 m 05 s and
-- the third still runs as process 7. Each receipt sits on its mark's
-- line, after the mark and inside a window `width` wide.
function transcript.background_rows_hold(app, width)
	app:assert_layout_clean()
	local marks, receipts = {}, {}
	for _, el in ipairs(app:elements()) do
		if el.kind == "mark" then
			marks[el.id] = el
		elseif el.kind == "receipt" then
			receipts[el.id] = el
		end
	end
	local want = {
		bg1 = { said = "exit 0 · 12 s", mark = "none" },
		bg2 = { said = "exit 1 · 2 m 05 s", mark = "failing" },
		bg3 = { said = "process 7", mark = "working" },
	}
	for call, row in pairs(want) do
		local mark, receipt = marks["mark-" .. call], receipts["receipt-" .. call]
		t.equal(mark ~= nil, true, call .. " has its mark")
		t.equal(receipt ~= nil, true, call .. " has its receipt")
		t.equal(receipt.text, row.said, call .. "'s receipt")
		t.equal(mark.text, row.mark, call .. "'s mark")
		t.equal(string.find(receipt.text, "running", 1, true), nil, call .. " never says running")
		t.equal(receipt.w > 0 and receipt.h > 0, true, call .. "'s receipt shows")
		t.equal(receipt.x >= 0 and receipt.x + receipt.w <= width + 1, true, call .. "'s receipt is on screen")
		t.equal(receipt.x >= mark.x + mark.w, true, call .. "'s receipt comes after its mark")
		local mark_mid = mark.y + mark.h / 2
		local receipt_mid = receipt.y + receipt.h / 2
		t.equal(math.abs(receipt_mid - mark_mid) < 12, true, call .. "'s receipt is on its mark's line")
	end
end

return transcript
