-- heiko-observability: per-run observability and verification summary in the
-- run inspector. Tracks tool latency and errors, token and cache efficiency,
-- latest verification outcome, and context compactions from existing hooks.
local heiko = require("heiko")
local ui = heiko.ui
local metrics = require("metrics")

local MAX_TOOLS_SHOWN = 8

local function ensure_tools(model)
	model.tools = model.tools or {
		total = 0,
		errors = 0,
		total_ms = 0,
		measured = 0,
		by_name = {},
	}
	return model.tools
end

local function ensure_usage(model)
	model.usage = model.usage or {
		turns = 0,
		input = 0,
		output = 0,
		cache_read = 0,
		cache_write = 0,
		reasoning = 0,
	}
	return model.usage
end

local function add_usage(acc, usage)
	if type(usage) ~= "table" then
		return
	end
	acc.input += tonumber(usage.input) or 0
	acc.output += tonumber(usage.output) or 0
	acc.cache_read += tonumber(usage.cache_read) or 0
	acc.cache_write += tonumber(usage.cache_write) or 0
	acc.reasoning += tonumber(usage.reasoning) or 0
end

local function measure_duration_ms(call, model, env)
	local duration_ms = nil
	if type(call.id) == "string" and call.id ~= "" and type(model.pending) == "table" then
		local started = model.pending[call.id]
		model.pending[call.id] = nil
		if type(started) == "table" and type(started.started_ms) == "number" then
			local now_ms = heiko.now_ms(env)
			duration_ms = math.max(0, now_ms - started.started_ms)
		end
	end
	local structured_ms = type(call.structured) == "table" and tonumber(call.structured.elapsed_ms) or nil
	if structured_ms ~= nil and structured_ms >= 0 then
		if duration_ms == nil or (duration_ms == 0 and structured_ms > 0) then
			duration_ms = structured_ms
		end
	end
	return duration_ms
end

local function verification_view(v)
	if type(v) ~= "table" then
		return ui.alert("neutral", "none", "Verification")
	end
	local label = v.status == "pass" and "pass" or "fail"
	if type(v.passed) == "number" and type(v.total) == "number" then
		label = label .. " (" .. tostring(v.passed) .. "/" .. tostring(v.total) .. ")"
	elseif v.status == "fail" and type(v.exit_code) == "number" then
		label = label .. " (exit " .. tostring(v.exit_code) .. ")"
	end
	local tone = v.status == "pass" and "good" or "bad"
	if type(v.command) == "string" and v.command ~= "" then
		return ui.alert(tone, v.command, "Verification: " .. label)
	end
	return ui.alert(tone, label, "Verification")
end

local function has_data(state)
	if type(state) ~= "table" then
		return false
	end
	if type(state.tools) == "table" and (state.tools.total or 0) > 0 then
		return true
	end
	if type(state.usage) == "table" and ((state.usage.turns or 0) > 0 or metrics.total_tokens(state.usage) > 0) then
		return true
	end
	if type(state.verification) == "table" then
		return true
	end
	if type(state.compactions) == "table" and (state.compactions.count or 0) > 0 then
		return true
	end
	return false
end

return heiko.plugin({
	before_tool = function(call, model, env)
		if type(call) ~= "table" or type(call.id) ~= "string" or call.id == "" then
			return nil
		end
		model.pending = model.pending or {}
		model.pending[call.id] = {
			name = call.name,
			started_ms = heiko.now_ms(env),
		}
		return nil
	end,

	after_tool_result = function(call, model, env)
		if type(call) ~= "table" or type(call.name) ~= "string" or call.name == "" then
			return nil
		end
		local tools = ensure_tools(model)
		local is_error = call.ok == false
		local duration_ms = measure_duration_ms(call, model, env)

		tools.total += 1
		if is_error then
			tools.errors += 1
		end
		if duration_ms ~= nil then
			tools.total_ms += duration_ms
			tools.measured += 1
		end

		local entry = tools.by_name[call.name]
		if entry == nil then
			entry = { calls = 0, errors = 0 }
			tools.by_name[call.name] = entry
		end
		entry.calls += 1
		if is_error then
			entry.errors += 1
		end
		if duration_ms ~= nil then
			entry.total_ms = (entry.total_ms or 0) + duration_ms
			entry.max_ms = math.max(entry.max_ms or 0, duration_ms)
		end

		local verify = metrics.classify_verification(call)
		if verify ~= nil then
			local prev = model.verification
			local runs = (type(prev) == "table" and prev.runs or 0) + 1
			local passed_runs = (type(prev) == "table" and prev.passed_runs or 0)
				+ (verify.status == "pass" and 1 or 0)
			local failed_runs = (type(prev) == "table" and prev.failed_runs or 0)
				+ (verify.status == "fail" and 1 or 0)
			verify.runs = runs
			verify.passed_runs = passed_runs
			verify.failed_runs = failed_runs
			model.verification = verify
		end
		return nil
	end,

	turn_end = function(turn, model)
		if type(turn) ~= "table" then
			return nil
		end
		local acc = ensure_usage(model)
		acc.turns += 1
		add_usage(acc, turn.usage)
		return nil
	end,

	rewritten = function(info, model)
		if type(info) ~= "table" then
			return nil
		end
		model.compactions = model.compactions or {
			count = 0,
			messages_dropped = 0,
		}
		model.compactions.count += 1
		local before = tonumber(info.before) or 0
		local after = tonumber(info.after) or 0
		model.compactions.messages_dropped += math.max(0, before - after)
		if type(info.plugin) == "string" and info.plugin ~= "" then
			model.compactions.last_plugin = info.plugin
		end
		return nil
	end,

	run_end = function(ended, model)
		model.pending = nil
		if type(ended) ~= "table" then
			return nil
		end
		if type(ended.stop) == "string" and ended.stop ~= "" then
			model.stop = ended.stop
		end
		local acc = model.usage
		if (acc == nil or (acc.turns or 0) == 0) and type(ended.usage) == "table" then
			acc = ensure_usage(model)
			acc.turns = tonumber(ended.turns) or 0
			add_usage(acc, ended.usage)
		end
		return nil
	end,

	view = function(state)
		if not has_data(state) then
			return {}
		end

		local meta = nil
		if type(state.usage) == "table" and (state.usage.turns or 0) > 0 then
			meta = heiko.count.plural(state.usage.turns, "turn")
		elseif type(state.tools) == "table" and (state.tools.total or 0) > 0 then
			meta = heiko.count.plural(state.tools.total, "call")
		end

		local children = {
			ui.header("Observability", { meta = meta }),
			verification_view(state.verification),
		}

		-- Summary KPI metrics: tokens, cache hit ratio, compactions.
		local kpis = {}
		local cache_ratio = nil
		if type(state.usage) == "table" and ((state.usage.turns or 0) > 0 or metrics.total_tokens(state.usage) > 0) then
			local total = metrics.total_tokens(state.usage)
			local in_tok = heiko.count.tokens(state.usage.input or 0)
			local out_tok = heiko.count.tokens(state.usage.output or 0)
			table.insert(kpis, ui.metric("Tokens", heiko.count.tokens(total), {
				delta = in_tok .. " in, " .. out_tok .. " out",
			}))
			cache_ratio = metrics.cache_hit_ratio(state.usage)
			local cache_value = cache_ratio ~= nil and (tostring(cache_ratio) .. "%") or "—"
			local cache_delta = nil
			local read_tok = state.usage.cache_read or 0
			local write_tok = state.usage.cache_write or 0
			if read_tok > 0 or write_tok > 0 then
				cache_delta = heiko.count.tokens(read_tok) .. " read, " .. heiko.count.tokens(write_tok) .. " write"
			end
			table.insert(kpis, ui.metric("Cache hit", cache_value, {
				delta = cache_delta,
				tone = cache_ratio ~= nil and (cache_ratio >= 50 and "good" or "neutral") or nil,
			}))
		end

		if type(state.compactions) == "table" and (state.compactions.count or 0) > 0 then
			local comp_delta = nil
			if (state.compactions.messages_dropped or 0) > 0 then
				comp_delta = "-" .. tostring(state.compactions.messages_dropped) .. " msgs"
			end
			table.insert(kpis, ui.metric("Compactions", tostring(state.compactions.count), {
				delta = comp_delta,
			}))
		end

		if #kpis > 0 then
			table.insert(children, ui.rule())
			table.insert(children, ui.row(kpis))
		end
		if cache_ratio ~= nil then
			table.insert(children, ui.progress(cache_ratio, {
				label = "Cache hit",
				tone = cache_ratio >= 50 and "good" or "info",
			}))
		end

		-- Tool calls summary and per-tool breakdown table.
		if type(state.tools) == "table" and (state.tools.total or 0) > 0 then
			table.insert(children, ui.rule())
			local tool_head = {
				ui.text("Tools"),
				ui.spacer(),
				ui.num(heiko.count.plural(state.tools.total, "call")),
			}
			if (state.tools.errors or 0) > 0 then
				table.insert(tool_head, ui.toned(heiko.count.plural(state.tools.errors, "error"), "bad"))
			end
			if (state.tools.measured or 0) > 0 then
				table.insert(tool_head, ui.num(metrics.format_ms(state.tools.total_ms)))
			end
			table.insert(children, ui.row(tool_head))

			local sorted = metrics.sorted_tools(state.tools.by_name)
			local table_rows = {}
			local chart_series = {}
			local limit = math.min(#sorted, MAX_TOOLS_SHOWN)
			for i = 1, limit do
				local item = sorted[i]
				local err_cell = item.errors > 0 and ui.toned(tostring(item.errors), "bad", true)
					or ui.num("0")
				table.insert(table_rows, {
					ui.mono(item.name),
					ui.num(tostring(item.calls)),
					err_cell,
					ui.num(metrics.format_ms(item.total_ms)),
					ui.num(metrics.format_ms(item.max_ms)),
				})
				if type(item.total_ms) == "number" and item.total_ms > 0 then
					table.insert(chart_series, {
						label = item.name,
						value = item.total_ms,
						tone = item.errors > 0 and "bad" or "info",
					})
				end
			end
			if #table_rows > 0 then
				table.insert(
					children,
					ui.table({ "Tool", "Calls", "Err", "Total", "Max" }, table_rows, {
						widths = { 3, 1, 1, 1.5, 1.5 },
					})
				)
			end
			if #chart_series > 0 then
				table.insert(children, ui.chart("horizontal_bar", chart_series, {
					title = "Tool latency",
					unit = "ms",
				}))
			end
		end

		return { inspector = ui.stack(children) }
	end,
})
