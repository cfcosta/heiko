local t = require("heiko").test
local ui = require("ui")

local function palette_results(app)
	local results = {}
	local in_palette = false
	for _, el in ipairs(app:elements()) do
		if el.id == "search-palette-dialog" then
			in_palette = true
		elseif in_palette and el.kind == "button" and el.text ~= "Close" then
			table.insert(results, el)
		end
	end
	return results
end

for _, size in ipairs({ { 900, 844 }, { 900, 540 }, { 844, 540 } }) do
	t.screen("#148 keep the active result reachable from " .. size[1] .. " to " .. size[2], function(app)
		if size[1] == 900 then app:desktop() else app:phone() end
		app:open("inbox")
		ui.click_button(app, "Search")
		app:assert_visible("search-palette-dialog")
		local index = 0
		local target
		for _, el in ipairs(palette_results(app)) do
			if el.text == "pdf-ingest" then
				target = el.id
				break
			end
			index += 1
		end
		assert(target ~= nil, "missing pdf-ingest search result")
		t.equal(index > 0, true)
		for _ = 1, index do app:key("down") end
		app:assert_hittable(target)
		app:resize(390, size[2])
		local after
		for _, el in ipairs(palette_results(app)) do
			if el.text == "pdf-ingest" then
				after = el.id
				break
			end
		end
		local ok, err = pcall(function()
			assert(after ~= nil, "missing pdf-ingest after resize")
			app:assert_hittable(after)
		end)
		app:key("enter")
		app:assert_route('Run(RunId("pdf-ingest"))')
		if not ok then error(err) end
	end)
end
