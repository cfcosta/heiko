--!strict
-- The host binds the actor and the operation. Callers supply only the
-- fields of the selected command. Codemode receives structured results.
local heiko = require("@heiko")
local schema = heiko.schema

local function object(properties: { [string]: any }, required: { string }?): { [string]: any }
	return schema.object(properties, required, { closed = true, required = required })
end

local function commands(invoke: (any) -> any)
	return function(op: string, description: string, parameters: any, output: any)
		return {
			description = description,
			parameters = parameters,
			output_schema = assert(output),
			call = function(args: { [string]: any })
				local request = table.clone(args)
				request.op = op
				return heiko.await(invoke(request))
			end,
		}
	end
end

local key = schema.string("A stable key for one piece of work. Use the same key on retries.", {
	pattern = "^[a-zA-Z0-9_.-]{1,96}$",
})

return {
	object = object,
	empty = object({}, array({})),
	files = { type = "object", additionalProperties = schema.string() },
	app = schema.string(nil, { pattern = "^[a-z][a-z0-9-]{0,39}$" }),
	stamp = schema.string("Use the exact revision from workspace_read or workspace_save.", { pattern = "^[0-9a-f]{64}$" }),
	key = key,
	request = object({ sender = schema.string(), key = key }, { "sender", "key" }),
	-- What the sender reads. A reply and a proposal have the same room.
	summary = schema.string("What you did and what you checked, for the sender.", { minLength = 1, maxLength = 4000 }),
	submitted = object({ submitted = schema.boolean() }, { "submitted" }),
	version = schema.string("The exact version returned by the host."),
	commands = commands,
}
