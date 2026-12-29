local function failures(response)
	local failed = {}
	for _, check in response.checks do
		if check.failed then
			table.insert(failed, check)
		end
	end
	return failed
end

return {
	poll = { tool = "mcp__build_ci__checks", args = { state = "open" } },
	every = "15m",
	items = failures,
	key = "id",
}
