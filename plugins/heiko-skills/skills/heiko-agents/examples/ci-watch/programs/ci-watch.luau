return {
	every = "5m",
	poll = {
		github = {
			repo = "acme/widgets",
			kind = "workflow_runs",
			workflow = "ci.yml",
			branch = "main",
			status = "completed",
		},
	},
	items = function(snapshot)
		local failed = {}
		for _, run in ipairs(snapshot.runs or {}) do
			if run.conclusion == "failure" or run.conclusion == "timed_out" then
				table.insert(failed, {
					id = tostring(run.id),
					name = run.name,
					branch = run.branch,
					sha = run.sha,
					conclusion = run.conclusion,
					url = run.url,
				})
			end
		end
		return failed
	end,
	key = "id",
}
