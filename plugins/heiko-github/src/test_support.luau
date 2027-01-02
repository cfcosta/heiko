-- Shared test fixtures for `plugins/heiko-github/tests/`, built on
-- `heiko.github.fake` from `heiko-std`.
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

-- A fake GitHub router backed by `heiko.github.fake`, usable for both OAuth
-- `http` requests (`url`) and `heiko.github` API requests (`path`).
function M.route(routes)
	local fake = heiko.github.fake({ routes = routes })
	local function dispatch(request)
		if request.path == nil and type(request.url) == "string" then
			local normalized = table.clone(request)
			normalized.path = M.path(request.url)
			return fake.handler(normalized)
		end
		return fake.handler(request)
	end
	return dispatch, fake.asked
end

function M.repo(name, pushed)
	return {
		full_name = name,
		default_branch = "main",
		pushed_at = pushed,
	}
end

function M.authed(routes)
	local dispatch, asked = M.route(routes)
	return heiko.test.run({ http = dispatch, github = dispatch, secrets = { github = true } }), asked
end

function M.run(spec)
	spec.now = spec.now or M.START
	if spec.http ~= nil and spec.github == nil then
		spec.github = spec.http
	end
	return heiko.test.run(spec)
end

return M
