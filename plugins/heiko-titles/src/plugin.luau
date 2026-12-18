--!strict
-- Run titles (ADR 0045, 0050): it fills `heiko.title` with one short
-- request to the plan's newest Luna at low effort, as Codex names its
-- threads, the answer held to one short `title`.
local heiko = require("@heiko")
local titles = require("./titles")

type TitleRun = {
	task: string,
}

type TitleEnv = {
	settings: { on: boolean? },
}

return heiko.plugin({
	fills = { "heiko.title" },
	-- A semantic tier: the plan's fastest model, else the run's own model.
	uses = { infer = true, model = "fast" },
	settings = {
		schema = {
			type = "object",
			properties = {
				on = {
					type = "boolean",
					title = "Title chats with a model",
					description = "One short request as a chat starts, to the plan's smallest model. Off, a chat keeps the first line of its prompt.",
				},
			},
		},
		default = { on = true },
	},
	title = function(run: TitleRun, _: any, env: TitleEnv): string?
		if not env.settings.on then
			return nil
		end
		local answer = heiko.infer({
			task = titles.request(run.task),
			context = json.null,
			schema = titles.SCHEMA,
			effort = "low",
		})
		if not answer.ok or type(answer.value) ~= "table" or type(answer.value.title) ~= "string" then
			return nil
		end
		return titles.clean(answer.value.title)
	end,
})
