-- `heiko.args`: safe, nil-tolerant input parsing for plugin tools and agent apps.

return function(heiko)
	local args = {}
	heiko.args = args

	-- Trim a string value, returning `""` when absent or not a string.
	function args.trim(value)
		if type(value) ~= "string" then
			return ""
		end
		return heiko.text.trim(value)
	end

	-- Require a non-empty trimmed string field on `tbl`.
	function args.need_string(tbl, key, message)
		local value = if type(tbl) == "table" then tbl[key] else nil
		if type(value) ~= "string" then
			error(message or ("`" .. tostring(key) .. "` must be a non-empty string"), 0)
		end
		local trimmed = heiko.text.trim(value)
		if trimmed == "" then
			error(message or ("`" .. tostring(key) .. "` must be a non-empty string"), 0)
		end
		return trimmed
	end

	-- Read an optional trimmed non-empty string field, returning `fallback` when absent or blank.
	function args.opt_string(tbl, key, fallback)
		local value = if type(tbl) == "table" then tbl[key] else nil
		if type(value) ~= "string" then
			return fallback
		end
		local trimmed = heiko.text.trim(value)
		if trimmed == "" then
			return fallback
		end
		return trimmed
	end

	-- Read an optional boolean field, defaulting to `fallback` (or `false`).
	function args.opt_bool(tbl, key, fallback)
		local value = if type(tbl) == "table" then tbl[key] else nil
		if type(value) == "boolean" then
			return value
		end
		return fallback == true
	end

	-- Read an optional integer field with optional `min`, `max`, and `default` bounds.
	function args.opt_int(tbl, key, opts)
		local value = if type(tbl) == "table" then tbl[key] else nil
		if value == nil then
			return if type(opts) == "table" then opts.default else nil
		end
		if type(value) ~= "number" or value ~= math.floor(value) then
			error("`" .. tostring(key) .. "` must be an integer", 0)
		end
		if type(opts) == "table" then
			if opts.min ~= nil and value < opts.min then
				error("`" .. tostring(key) .. "` must be at least " .. tostring(opts.min), 0)
			end
			if opts.max ~= nil and value > opts.max then
				error("`" .. tostring(key) .. "` must be at most " .. tostring(opts.max), 0)
			end
		end
		return value
	end

	-- Parse a list of trimmed non-empty strings.
	function args.string_list(value, label)
		local what = label or "list"
		if value == nil then
			return array({})
		end
		if type(value) ~= "table" then
			error("`" .. tostring(what) .. "` must be an array of strings", 0)
		end
		local out = array({})
		for i, item in ipairs(value) do
			if type(item) ~= "string" then
				error("`" .. tostring(what) .. "` item " .. tostring(i) .. " must be a string", 0)
			end
			local trimmed = heiko.text.trim(item)
			if trimmed ~= "" then
				table.insert(out, trimmed)
			end
		end
		return out
	end
end
