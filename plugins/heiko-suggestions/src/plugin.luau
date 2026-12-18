--!strict
-- Suggestions for the next run (ADR 0063): when a run in a project
-- ends, what it was about is kept in the project's store, and a tick
-- asks the plan's smallest model what the person may ask next. The
-- newest is what the empty composer of a new run there says; Tab writes
-- it. Nothing waits on the model: the run ends as it would have.
local heiko = require("@heiko")
local suggest = require("./suggest")
local cmd: any = heiko.cmd
local ui: any = heiko.ui

type Settings = {
	on: boolean?,
	count: number?,
}

type SuggestEnv = {
	settings: Settings,
	models: { any }?,
	run: {
		id: string?,
		kind: string?,
	},
	now: any,
}

type SuggestRequest = {
	run: string?,
	at: number,
	digest: any,
}

type SuggestModel = {
	answered: number?,
}

type RunEndEvent = {
	stop: string?,
}

type StartPlan = {
	input: unknown,
}

type SuggestedParams = {
	project: string?,
}

type DismissArgs = {
	id: unknown,
}

-- The semantic model tier asked, at low effort, as titles are.
local FAMILY = "fast"

-- How many to keep, from the settings.
local function count_of(settings: Settings): number
	local count = tonumber(settings.count) or suggest.COUNT
	return math.clamp(math.floor(count), 1, suggest.MAX_COUNT)
end

-- How long ago `at` was, at `now`, in a word or two.
local function ago(at: number, now: number): string
	local seconds = math.max(0, now - at)
	if seconds < 3600 then
		return `{math.max(1, seconds // 60)} min ago`
	elseif seconds < 86400 then
		return `{seconds // 3600} h ago`
	end
	return `{seconds // 86400} d ago`
end

-- Asks for the suggestions of the request `request` kept in `store`,
-- replacing its pending ones: whether any came.
local function answer(store: any, request: SuggestRequest, env: SuggestEnv): boolean
	store.delete("request")
	local count = count_of(env.settings)
	local list = store.get("suggestions") or {}
	local answered = heiko.infer({
		task = suggest.request(request.digest, suggest.turned_down(list), count),
		context = json.null,
		schema = suggest.schema(count),
		effort = "low",
	})
	if not answered.ok then
		heiko.log(`asking for suggestions: {tostring(answered.error)}`)
		return false
	end
	-- Read again: the person may have taken or dismissed one meanwhile.
	list = store.get("suggestions") or {}
	local merged, added = suggest.merge(
		list,
		(answered.value or {}).suggestions,
		request.run,
		suggest.model_of(env.models, FAMILY),
		heiko.now(env),
		count
	)
	store.put("suggestions", merged)
	store.put("last", request)
	return added > 0
end

return heiko.plugin({
	uses = { infer = true, model = FAMILY, store = true, chats = true, transcript = true },
	settings = {
		schema = {
			type = "object",
			properties = {
				on = {
					type = "boolean",
					title = "Suggest the next run",
					description = "After a run ends, one short request to the plan's smallest model; the empty composer of a new run says the newest. Off, it keeps its own words.",
				},
				count = {
					type = "integer",
					minimum = 1,
					maximum = suggest.MAX_COUNT,
					title = "How many to keep",
				},
			},
		},
		default = { on = true, count = suggest.COUNT },
	},

	-- What the run was about, for the tick to ask from: the model is not
	-- asked here, so the run ends as soon as it would have.
	run_end = function(ended: RunEndEvent, _: any, env: SuggestEnv): nil
		if not env.settings.on or env.run.kind == "sub_agent" or ended.stop == "Cancelled" then
			return nil
		end
		local digest = suggest.digest(heiko.await(cmd.transcript()))
		if digest == nil then
			return nil
		end
		heiko.store.put("request", { run = env.run.id, at = heiko.now(env), digest = digest })
		return nil
	end,

	-- A run that starts with a suggestion's prompt took it.
	start = function(plan: StartPlan): nil
		if type(plan.input) ~= "string" then
			return nil
		end
		local list, taken = suggest.mark(heiko.store.get("suggestions") or {}, plan.input, "taken")
		if taken then
			heiko.store.put("suggestions", list)
		end
		return nil
	end,

	-- Every few seconds, each project's request is asked. One tick at
	-- a time: a slow answer holds the next back, not the person.
	jobs = {
		suggest = {
			every = 5,
			label = "Suggesting the next run",
			run = function(_: any, model: SuggestModel, env: SuggestEnv): ()
				if not env.settings.on then
					return
				end
				for _, project in heiko.store.projects() do
					local store = heiko.store.of(project)
					local request = store.get("request")
					if request ~= nil and answer(store, request, env) then
						-- A changed state draws the interface again, so the
						-- composer says the new one.
						model.answered = (model.answered or 0) + 1
					end
				end
			end,
		},
	},

	-- The composer's suggestion, and the entry's count. A suggestion is
	-- an offer, not something that waits on the person: it is no item in
	-- the inbox (ADR 0075).
	project_data = function(_: any, _: any, env: SuggestEnv): { [string]: any }
		if not env.settings.on then
			return {}
		end
		local list = heiko.store.get("suggestions") or {}
		local pending = suggest.pending(list, heiko.now(env))
		return {
			composer = suggest.hint(list, heiko.now(env)),
			nav = if #pending > 0 then { detail = tostring(#pending) } else nil,
		}
	end,

	project_nav = { label = "Suggestions", page = "suggested", icon = "arrow" },

	pages = {
		-- What is suggested in the project, newest first: a card each,
		-- its title, why, the prompt, the model and when, and what can
		-- be done with it; the page's bar counts them and asks again.
		suggested = function(params: SuggestedParams, _: any, env: SuggestEnv): any
			local now: number = heiko.now(env)
			local pending = suggest.pending(heiko.store.get("suggestions") or {}, now)
			local body: { any } = {
				ui.header("Suggestions", {
					meta = if #pending > 0 then { ui.badge(tostring(#pending)) } else nil,
					actions = { ui.button("Suggest again", "again", {}, "plain") },
				}),
			}
			if #pending == 0 then
				table.insert(body, ui.empty("None yet: they come a few seconds after a run here ends.") :: any)
			end
			for _, s in pending do
				table.insert(
					body,
					ui.card({
						ui.rich(`**{s.title}**`),
						ui.toned(if s.why ~= "" then s.why else "No reason given.", "neutral"),
						ui.markdown(s.prompt),
						ui.row({
							ui.num(`{s.model} · {ago(s.at, now)}`),
							ui.spacer(),
							ui.button("Dismiss", "dismiss", { id = s.id }, "ghost", nil, "small"),
							ui.button("Start", "heiko.start", { project = params.project, text = s.prompt }, "plain", nil, "small"),
							ui.button("Put in composer", "heiko.composer", { text = s.prompt }, "primary", nil, "small"),
						}),
					}) :: any
				)
			end
			return ui.stack(body)
		end,
	},

	actions = {
		-- The person does not want this one: it is not suggested again.
		dismiss = function(args: DismissArgs): nil
			local list, found = suggest.mark(heiko.store.get("suggestions") or {}, tostring(args.id), "dismissed")
			if not found then
				error(`No suggestion {tostring(args.id)} is pending here`, 0)
			end
			heiko.store.put("suggestions", list)
			return nil
		end,
		-- A new set, from the last run kept.
		again = function(_: any, _: any, env: SuggestEnv): nil
			local last: SuggestRequest? = heiko.store.get("last")
			if last == nil then
				error("No run has ended here since suggestions were turned on", 0)
			end
			local request = table.clone(last)
			request.at = heiko.now(env)
			heiko.store.put("request", request)
			return nil
		end,
	},
})
