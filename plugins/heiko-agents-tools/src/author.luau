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

return {
    object=object,
    empty=object({},array({})),
    files={type="object",additionalProperties={type="string"}},
    version={type="string",description="The exact version returned by the host."},
    commands=commands,
}
