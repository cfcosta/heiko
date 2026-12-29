return {
	every = "15m",
	poll = { github = { repo = "acme/widgets", kind = "pull", number = 42 } },
	notify = function(pr)
		if pr.state ~= "open" or (pr.checks ~= "failed" and pr.checks ~= "passed") then
			return nil
		end
		return {
			key = pr.head_sha .. "/" .. pr.checks,
			text = "Checks " .. pr.checks .. " for " .. pr.repo .. "#" .. tostring(pr.number) .. ".",
		}
	end,
}
