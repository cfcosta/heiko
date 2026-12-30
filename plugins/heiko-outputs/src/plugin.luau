-- heiko-outputs: a run's deliverables, found in one place and saved on
-- the person's word (ADR 0084).
--
-- The agent hands a file over with `output`: the plugin keeps a copy of
-- it then, as a blob in the run's owner, so it outlives the run's
-- workspace and is what the person saw. The run's inspector lists what
-- it handed over, and the workspace's Outputs page lists every run's; Save
-- writes the copy to the person's Downloads, beside a file of the same
-- name rather than over it.
local heiko = require("heiko")
local ui = heiko.ui
local outputs = require("outputs")

-- What the run `run` handed over, newest first, from `store`.
local function listed(store, run)
	local list = {}
	for _, item in ipairs(store.list(run and outputs.prefix(run) or "output/")) do
		table.insert(list, item.value)
	end
	return outputs.sort(list)
end

-- One output: its title and size, the file it is and how many times it
-- was handed over, the agent's note, and Save, or where it was saved.
-- On the workspace's page, `opens` adds a way to its run.
local function row(one, opens)
	local head = { ui.text(one.title or one.name), ui.spacer(), ui.num(outputs.size(one.size)) }
	local meta = { { "File", ui.mono(one.path) } }
	if one.version > 1 then
		table.insert(meta, { "Version", "v" .. one.version })
	end
	local children = { ui.row(head), ui.details(meta) }
	if one.note ~= nil then
		table.insert(children, ui.prose(one.note))
	end
	local actions = {}
	local args = { run = one.run, path = one.path, version = one.version }
	if one.saved ~= nil then
		table.insert(children, ui.alert("good", "Saved to " .. outputs.shown(one.saved)))
		table.insert(actions, ui.button("Save again", "save", args, "ghost", nil, "small"))
	else
		table.insert(actions, ui.button("Save to Downloads", "save", args, "primary", nil, "small"))
	end
	if opens then
		table.insert(actions, ui.button("Open run", "open_run", { run = one.run }, "ghost", nil, "small"))
	end
	table.insert(children, ui.row(actions))
	return ui.stack(children)
end

-- A list of outputs under its header, a rule between each.
local function section(title, list, opens)
	local rows = { ui.header(title, { meta = #list }) }
	if opens and #list > 0 then
		local saved_count = 0
		for _, one in ipairs(list) do
			if one.saved ~= nil then
				saved_count += 1
			end
		end
		table.insert(rows, ui.row({
			ui.metric("Outputs", #list),
			ui.metric("Saved", saved_count),
		}))
	end
	for index, one in ipairs(list) do
		if index > 1 then
			table.insert(rows, ui.rule())
		end
		table.insert(rows, row(one, opens))
	end
	return rows
end

local function hand_over(args, model, env)
	local path, why = outputs.path(args.path)
	if path == nil then
		error(why, 0)
	end
	local run = env.run.id
	local key = outputs.key(run, path)
	local before = heiko.store.get(key)
	if before == nil and #listed(heiko.store, run) >= outputs.MAX then
		error("This run handed over " .. outputs.MAX .. " outputs, the most it may", 0)
	end
	local blob = heiko.await(heiko.cmd.blobs.put_file(path))
	local title = heiko.values.opt(args.title)
	title = title ~= nil and heiko.text.trim(tostring(title)) or nil
	local note = heiko.values.opt(args.note)
	note = note ~= nil and heiko.text.trim(tostring(note)) or nil
	local one = outputs.record(
		run,
		path,
		blob,
		title ~= "" and title or nil,
		note ~= "" and note or nil,
		env.now.unix,
		before
	)
	heiko.store.put(key, one)
	model.outputs = array(listed(heiko.store, run))
	return heiko.reply(
		"Handed over `"
			.. one.name
			.. "` ("
			.. outputs.size(one.size)
			.. (one.version > 1 and (", version " .. one.version) or "")
			.. "). The person finds it under Outputs and saves it from there; hand it over again after you change it.",
		{ name = one.name, path = path, size = one.size, version = one.version }
	)
end

return heiko.plugin({
	uses = { store = true, files = { "workspace", { outputs.FOLDER, write = true } } },

	tools = {
		output = {
			kind = "people",
			description = "Hand a file over to the person as an output of this run: a report, an export, an image, anything they asked you to make. "
				.. "A copy is kept as it is now, and the person finds it under the run's Outputs and saves it from there. "
				.. "Hand it over again after you change it. Use version control for code changes.",
			parameters = {
				type = "object",
				properties = {
					path = { type = "string", description = "The file's path in the workspace." },
					title = { type = "string", description = "What it is, in a few words: `Latency report`." },
					note = { type = "string", description = "Anything the person should know when they open it." },
				},
				required = { "path" },
				additionalProperties = false,
			},
			call = hand_over,
			subject = "path",
			step = function(input)
				local made = input.result
				local receipt = { ui.receipt.measure(outputs.size(made.size)) }
				if made.version > 1 then
					table.insert(receipt, 1, ui.receipt.stamp("v" .. made.version, "neutral"))
				end
				return { subject = made.path, receipt = receipt }
			end,
		},
	},

	-- Each turn: what the run handed over, as the store has it now.
	start = function(_, model, env)
		local list = listed(heiko.store, env.run.id)
		if #list == 0 and model.outputs == nil then
			return nil
		end
		model.outputs = array(list)
		return nil
	end,

	actions = {
		-- The owner supplies the store. Only the version on the button
		-- can be saved, even if another handover has since arrived.
		save = function(args, model, env)
			local key = outputs.key(args.run, args.path)
			local one = heiko.store.get(key)
			if one == nil or one.run ~= args.run or one.path ~= args.path then
				error("This output is no longer kept.", 0)
			end
			if one.version ~= args.version then
				error("The output changed. Review the new version before saving.", 0)
			end
			local saved = heiko.await(heiko.cmd.blobs.save(one.blob, outputs.FOLDER .. "/" .. one.name))
			local after = outputs.saved(one, saved)
			if not heiko.store.commit({ expect = { [key] = one }, put = { [key] = after } }) then
				error("The copy was saved to " .. outputs.shown(saved) .. " but the output changed. Check Downloads.", 0)
			end
			if env.run ~= nil and env.run.id == one.run then
				model.outputs = array(listed(heiko.store, one.run))
			end
		end,
		open_run = function(args)
			heiko.give(heiko.cmd.interface("open_run", { run = tostring(args.run) }))
			return nil
		end,
	},

	owner_data = function()
		local list = listed(heiko.store, nil)
		return {
			nav = #list > 0 and { detail = tostring(#list) } or nil,
			outputs = array(list),
		}
	end,

	owner_nav = { label = "Outputs", page = "outputs", icon = "file" },

	pages = {
		-- Every run's outputs in the workspace, newest first.
		outputs = function()
			local list = listed(heiko.store, nil)
			if #list == 0 then
				return ui.stack({
					ui.empty("No run has handed over an output yet. Ask a run for a report, an export or an image, and it shows here."),
				})
			end
			return ui.stack(section("Handed over", list, true))
		end,
	},

	-- The run's outputs, in its inspector.
	view = function(state)
		local list = state.outputs or {}
		if #list == 0 then
			return {}
		end
		return { inspector = ui.stack(section("Outputs", list, false)) }
	end,
})
