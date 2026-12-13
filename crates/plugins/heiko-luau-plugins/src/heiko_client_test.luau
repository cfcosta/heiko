return function(test, app_calls)
	local fixture_services = {}
	local fixture_aliases = setmetatable({}, { __mode = "k" })
	local fixture_operations = setmetatable({}, { __mode = "k" })
	local captured_requests = setmetatable({}, { __mode = "k" })

	function test.service(alias)
		if type(alias) ~= "string" or alias == "" then
			error("fixture service needs a declared alias", 2)
		end
		if fixture_services[alias] == nil then
			local methods = {}
			local reference = setmetatable({}, {
				__metatable = "fixture service",
				__index = function(_, method)
					if type(method) ~= "string" then
						error("fixture operation needs a name", 2)
					end
					if methods[method] == nil then
						local operation = table.freeze({})
						methods[method] = operation
						fixture_operations[operation] = { service = alias, method = method }
					end
					return methods[method]
				end,
			})
			fixture_services[alias] = reference
			fixture_aliases[reference] = alias
		end
		return fixture_services[alias]
	end

	local function service_alias(reference, field)
		local alias = fixture_aliases[reference]
		if alias == nil then
			error(field .. " needs a test.service reference", 3)
		end
		return alias
	end

	function test.mount(app, options)
		local call = app_calls[app]
		if call == nil then
			error("test.mount needs the current screen app", 2)
		end
		if type(options) ~= "table" or type(options.project) ~= "string" then
			error("fixture.project: expected a project ID", 2)
		end
		local fixture = {
			project = options.project,
			records = {},
			reads = {},
			reverse = options.reverse or false,
			commands = {},
		}
		for ref, rows in pairs(options.records or {}) do
			local alias = service_alias(ref, "fixture.records")
			if type(rows) ~= "table" then
				error("fixture.records." .. alias .. ": expected rows", 2)
			end
			fixture.records[alias] = array(table.clone(rows))
		end
		for ref, state in pairs(options.reads or {}) do
			fixture.reads[service_alias(ref, "fixture.reads")] = state
		end
		for ref, commands in pairs(options.commands or {}) do
			fixture.commands[service_alias(ref, "fixture.commands")] = commands
		end
		local mounted = call("client_mount", { fixture = fixture })
		local page = {}
		function page:record(ref, id)
			if type(id) ~= "string" or id == "" then
				error("page:record needs an exact string record ID", 2)
			end
			return call("client_record", {
				mount = mounted.mount,
				service = service_alias(ref, "page:record"),
				record = id,
			})
		end
		local function capture(value)
			local captured = table.freeze(value)
			captured_requests[captured] = { mount = mounted.mount, id = captured.id }
			return captured
		end
		function page:press(operation, id, options)
			local target = fixture_operations[operation]
			if target == nil or type(id) ~= "string" or id == "" then
				error("page:press needs a declared operation and exact string record ID", 2)
			end
			return capture(call("client_press", {
				mount = mounted.mount,
				service = target.service,
				method = target.method,
				record = id,
				instance = options and options.instance or nil,
			}))
		end
		function page:open_editor(editor, id)
			call("client_editor_open", { mount = mounted.mount, editor = editor, record = id })
		end
		function page:press_editor(editor, id, control)
			local result = call("client_editor_press", {
				mount = mounted.mount, editor = editor, record = id, control = control,
			})
			if result.local_action then
				return nil
			end
			return capture(result)
		end
		local function request_id(request)
			local known = captured_requests[request]
			if known == nil or known.mount ~= mounted.mount then
				error("request belongs to a different fixture or has expired", 3)
			end
			return known.id
		end
		function page:deliver(request, options)
			return call("client_deliver", {
				mount = mounted.mount, request = request_id(request), options = options or {},
			})
		end
		function page:state(request)
			return call("client_state", { mount = mounted.mount, request = request_id(request) })
		end
		function page:release(request, effect)
			return call("client_release", {
				mount = mounted.mount, request = request_id(request), effect = effect,
			})
		end
		function page:advance(milliseconds)
			return call("client_advance", { mount = mounted.mount, milliseconds = milliseconds })
		end
		function page:stats()
			return call("client_stats", { mount = mounted.mount })
		end
		function page:replace_record(ref, row)
			return call("client_replace_record", {
				mount = mounted.mount, service = service_alias(ref, "page:replace_record"), row = row,
			})
		end
		function page:detach()
			return call("client_detach", { mount = mounted.mount })
		end
		return table.freeze(page)
	end
end
