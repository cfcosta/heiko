-- The host binds the actor and the operation. Callers supply only the
-- fields of the selected command. Codemode receives structured results.
local heiko = require("heiko")
local function object(properties, required)
    return { type="object", properties=properties, required=required, additionalProperties=false }
end

local function commands(invoke)
    return function(op, description, parameters, output)
        return {
            description=description,
            parameters=parameters,
            output_schema=assert(output),
            call=function(args)
                local request=table.clone(args)
                request.op=op
                return heiko.await(invoke(request))
            end,
        }
    end
end

local key = {
    type="string", pattern="^[a-zA-Z0-9_.-]{1,96}$",
    description="A stable key for one piece of work. Use the same key on retries.",
}

return {
    object=object,
    empty=object({},array({})),
    files={type="object",additionalProperties={type="string"}},
    app={type="string",pattern="^[a-z][a-z0-9-]{0,39}$"},
    stamp={type="string",pattern="^[0-9a-f]{64}$",description="Use the exact revision from workspace_read or workspace_save."},
    key=key,
    request=object({sender={type="string"},key=key},{"sender","key"}),
    submitted=object({submitted={type="boolean"}},{"submitted"}),
    version={type="string",description="The exact version returned by the host."},
    commands=commands,
}
