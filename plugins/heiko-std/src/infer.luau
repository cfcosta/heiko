-- `heiko.infer`: the model asked, awaited, with a refusal as a value.
-- Only a hook may call it, in a plugin whose `uses` has `infer`.

return function(heiko)

-- The model's answer to `request`, as `{ ok, value, error, reason }`:
-- `value` when `ok`, else `error`, and the `reason` it was refused for
-- when it was. With `tools` in the request, `value` is `{ text, calls }`
-- once the rounds are done.
function heiko.infer(request)
	if request.tools ~= nil then
		local ok, text, calls = pcall(heiko.await, heiko.cmd.infer(request))
		if not ok then
			return { ok = false, error = tostring(text) }
		end
		return { ok = true, value = { text = text, calls = calls } }
	end
	-- `heiko.all` keeps why an answer was refused; `heiko.await` only its
	-- error.
	local answer = heiko.all({ heiko.cmd.infer(request) })[1]
	if not answer.ok then
		return { ok = false, error = answer.error }
	end
	local envelope = (answer.values or {})[1]
	if type(envelope) ~= "table" then
		return { ok = false, error = "the model gave no answer" }
	end
	return envelope
end

-- Batches a list of single-shot `requests` in parallel via `heiko.all`,
-- returning an array of `{ ok, value, error, reason }` envelopes in the same
-- order. Does not support `tools` requests (call `heiko.infer` directly).
function heiko.infer_all(requests)
	local cmds = array({})
	for i, req in ipairs(requests or {}) do
		if type(req) == "table" and req.tools ~= nil then
			error("heiko.infer_all: request " .. tostring(i) .. " uses `tools`; call `heiko.infer` directly", 2)
		end
		table.insert(cmds, heiko.cmd.infer(req))
	end
	if #cmds == 0 then
		return array({})
	end
	local answers = heiko.all(cmds)
	local out = array({})
	for i, answer in ipairs(answers) do
		if not answer.ok then
			out[i] = { ok = false, error = answer.error }
		else
			local envelope = (answer.values or {})[1]
			if type(envelope) ~= "table" then
				out[i] = { ok = false, error = "the model gave no answer" }
			else
				out[i] = envelope
			end
		end
	end
	return out
end

local TIER_FOR_FAMILY = { luna = "fast", sol = "balanced", astra = "deep" }
local FAMILY_FOR_TIER = { fast = "luna", balanced = "sol", deep = "astra" }

-- The first entry in `models` (`{ id, family, tier, ... }` each) matching
-- `wanted` by `id`, `family`, or `tier` (mapping `luna`<->`fast`,
-- `sol`<->`balanced`, and `astra`<->`deep`), or nil when none match.
function heiko.find_model(models, wanted)
	if type(models) ~= "table" or type(wanted) ~= "string" or wanted == "" then
		return nil
	end
	local tier = TIER_FOR_FAMILY[wanted]
	local family = FAMILY_FOR_TIER[wanted]
	for _, model in ipairs(models) do
		if type(model) == "table" then
			if model.id == wanted or model.family == wanted or model.tier == wanted then
				return model
			end
			if (tier ~= nil and model.tier == tier) or (family ~= nil and model.family == family) then
				return model
			end
		end
	end
	return nil
end

end
