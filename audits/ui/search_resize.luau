local t = require("heiko").test

for _, size in ipairs({ { 900, 844 }, { 900, 540 }, { 844, 540 } }) do
	t.screen("#148 keep the active result reachable from " .. size[1] .. " to " .. size[2], function(app)
		if size[1] == 900 then app:desktop() else app:phone() end
		app:open("inbox")
		app:click("btn-search")
		local index = 0
		local target = "search-run-pdf-ingest"
		for _, el in ipairs(app:elements()) do
			if el.id == target then break end
			if el.kind == "button" and el.id ~= "search-close" and el.id:sub(1, 7) == "search-" then
				index += 1
			end
		end
		t.equal(index > 0, true)
		for _ = 1, index do app:key("down") end
		app:assert_hittable(target)
		app:resize(390, size[2])
		local ok, err = pcall(function() app:assert_hittable(target) end)
		app:key("enter")
		app:assert_route('Run(RunId("pdf-ingest"))')
		if not ok then error(err) end
	end)
end
