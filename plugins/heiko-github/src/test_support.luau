-- Shared test fixtures and fake GitHub HTTP router for `plugins/heiko-github/tests/`.
-- Pure Luau with no top-level `heiko.test` access so non-test plugin loaders
-- can also load `src/` cleanly.
local heiko = require("heiko")

local M = {}

M.START = "2026-11-10T12:00:00Z"

M.DEVICE = {
	json = {
		device_code = "dev-1",
		user_code = "ABCD-1234",
		verification_uri = "https://github.com/login/device",
		expires_in = 900,
		interval = 5,
	},
}

M.USER = { json = { login = "octo" } }

function M.path(url)
	return string.match(url, "^https?://[^/]+(/.*)$") or url
end

-- A fake GitHub: each request is answered by `routes`, by its method and
-- the path after the host, and recorded in `asked`.
function M.route(routes)
	local asked = {}
	return function(request)
		local path = M.path(request.url)
		local key = request.method .. " " .. path
		table.insert(asked, { method = request.method, path = path, body = request.body, key = key })
		local answer = routes[key]
		if type(answer) == "function" then
			return answer(request, #asked)
		end
		return answer or { status = 404, json = { message = "Not Found" } }
	end, asked
end

function M.repo(name, pushed)
	return {
		full_name = name,
		default_branch = "main",
		pushed_at = pushed,
		clone_url = "https://github.com/" .. name .. ".git",
	}
end

function M.authed(routes)
	local http, asked = M.route(routes)
	return heiko.test.run({ http = http, secrets = { github = true } }), asked
end

function M.run(spec)
	spec.now = spec.now or M.START
	return heiko.test.run(spec)
end

return M
