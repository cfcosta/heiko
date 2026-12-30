-- `heiko.schema`: concise JSON Schema builders for plugin tools, settings, and outputs.

return function(heiko)
	local schema = {}
	heiko.schema = schema

	local function copy_opts(base, description, opts)
		if type(description) == "string" and description ~= "" then
			base.description = description
		elseif type(description) == "table" and opts == nil then
			opts = description
		end
		if type(opts) == "table" then
			for key, value in opts do
				if key ~= "closed" then
					base[key] = value
				end
			end
		end
		return base
	end

	function schema.string(description, opts)
		return copy_opts({ type = "string" }, description, opts)
	end

	function schema.integer(description, opts)
		return copy_opts({ type = "integer" }, description, opts)
	end

	function schema.number(description, opts)
		return copy_opts({ type = "number" }, description, opts)
	end

	function schema.boolean(description, opts)
		return copy_opts({ type = "boolean" }, description, opts)
	end

	function schema.enum(values, description)
		local out = { type = "string", enum = array(values) }
		if type(description) == "string" and description ~= "" then
			out.description = description
		end
		return out
	end

	function schema.array(items, description, opts)
		return copy_opts({ type = "array", items = items }, description, opts)
	end

	function schema.object(properties, required, opts)
		local out = {
			type = "object",
			properties = properties or {},
		}
		if type(required) == "table" and #required > 0 then
			out.required = array(required)
		end
		if type(opts) == "table" then
			if opts.closed == true then
				out.additionalProperties = false
			end
			for key, value in opts do
				if key ~= "closed" then
					out[key] = value
				end
			end
		end
		return out
	end

	function schema.empty()
		return {
			type = "object",
			properties = {},
			additionalProperties = false,
		}
	end
end
