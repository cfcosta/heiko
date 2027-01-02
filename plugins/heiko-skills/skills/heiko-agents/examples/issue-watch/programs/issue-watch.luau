return {
	every = "10m",
	poll = {
		github = {
			repo = "acme/widgets",
			kind = "issues",
			state = "open",
			labels = { "bug" },
		},
	},
	items = function(snapshot)
		local out = {}
		for _, issue in ipairs(snapshot.issues or {}) do
			table.insert(out, {
				id = tostring(issue.number),
				number = issue.number,
				title = issue.title,
				author = issue.author,
				url = issue.url,
			})
		end
		return out
	end,
	key = "id",
}
