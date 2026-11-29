-- heiko-pr-draft: composes a pull request draft's branch name, title, body,
-- summary, test count, and defaults for the `heiko.pr-draft` slot (ADR 0070).
local heiko = require("heiko")
local draft = require("draft")

return heiko.plugin({
	fills = { "heiko.pr-draft" },

	pr_draft = function(input)
		return draft.compose(input)
	end,
})
