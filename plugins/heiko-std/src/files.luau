-- `heiko.files`: the plugin's declared folders, awaited (ADR 0056, ADR 0058).
-- Every call awaits its command (including writes, so failures surface and
-- subsequent reads observe what was written). Only a hook may call these, in
-- a plugin whose `uses.files` names the folder.

return function(heiko)
local files = {}
heiko.files = files

for _, name in ipairs({
	"read",
	"list",
	"image",
	"frontmatter",
	"roots",
	"remote",
	"repositories",
	"repository",
	"write",
	"remove",
	"rename",
	"mkdir",
}) do
	local make = heiko.cmd.files[name]
	files[name] = function(...)
		return heiko.await(make(...))
	end
end

local function extract_host(host_port)
	if host_port == "" then
		return nil, true
	end
	if string.sub(host_port, 1, 1) == "[" then
		local close = string.find(host_port, "]", 2, true)
		if close == nil then
			return nil, false
		end
		local inner = string.sub(host_port, 2, close - 1)
		if inner == "" or not string.find(inner, ":", 1, true) then
			return nil, false
		end
		local tail = string.sub(host_port, close + 1)
		if tail ~= "" then
			local port = string.match(tail, "^:(%d*)$")
			if port == nil then
				return nil, false
			end
			if port ~= "" then
				local n = tonumber(port)
				if n == nil or n < 1 or n > 65535 then
					return nil, false
				end
			end
		end
		return "[" .. string.lower(inner) .. "]", true
	end
	local _, colons = string.gsub(host_port, ":", "")
	if colons > 1 then
		return "[" .. string.lower(host_port) .. "]", true
	end
	local host, port = string.match(host_port, "^([^:]*):(.*)$")
	if host ~= nil then
		if port ~= "" then
			if not string.match(port, "^%d+$") then
				return nil, false
			end
			local n = tonumber(port)
			if n == nil or n < 1 or n > 65535 then
				return nil, false
			end
		end
		return string.lower(host), true
	end
	return string.lower(host_port), true
end

-- Normalizes a Git remote URL or local path to a canonical string matching the
-- host's `remote::normalize`: lowercased host (preserving `[ipv6]` brackets),
-- then path without scheme, user, port, `.git`, or trailing `/`; local paths
-- keep a leading `/`; returns nil when empty or unparseable.
function files.normalize_remote(url)
	if type(url) ~= "string" then
		return nil
	end
	url = heiko.text.trim(url)
	if url == "" then
		return nil
	end
	local host, path
	local helper, helper_rest = string.match(url, "^([A-Za-z0-9][A-Za-z0-9+.-]*)::(.*)$")
	local scheme_at = helper == nil and string.find(url, "://", 1, true) or nil
	if helper ~= nil then
		path = helper_rest
	elseif scheme_at ~= nil then
		local raw_scheme = string.sub(url, 1, scheme_at - 1)
		local scheme = string.lower(raw_scheme)
		local rest = string.sub(url, scheme_at + 3)
		if scheme == "file" then
			local slash = string.find(rest, "/", 1, true)
			if slash == nil then
				return nil
			end
			host = slash > 1 and string.lower(string.sub(rest, 1, slash - 1)) or nil
			path = string.sub(rest, slash + 1)
		else
			if not string.match(raw_scheme, "^[A-Za-z][A-Za-z0-9+.-]*$") or string.find(url, "%s") then
				return nil
			end
			local path_at = (scheme == "http" or scheme == "https") and string.find(rest, "[/?#]")
				or string.find(rest, "/", 1, true)
			local authority = path_at and string.sub(rest, 1, path_at - 1) or rest
			path = path_at and string.sub(rest, path_at) or ""
			if (scheme == "git" or scheme == "ssh") and path == "" then
				return nil
			end
			local host_port = string.match(authority, "([^@]*)$")
			local ok
			host, ok = extract_host(host_port)
			if not ok then
				return nil
			end
			if
				(host == nil or host == "")
				and (
					scheme == "http"
					or scheme == "https"
					or scheme == "git"
					or scheme == "ssh"
					or scheme == "ftp"
					or scheme == "ftps"
				)
			then
				return nil
			end
			if (scheme == "ssh" or scheme == "git") and string.sub(path, 1, 2) == "/~" then
				path = string.sub(path, 2)
			end
		end
	elseif string.sub(url, 1, 1) ~= "/" then
		local authority, rest
		if string.sub(url, 1, 1) == "[" then
			authority, rest = string.match(url, "^(%[[^%]/]+%]):(.*)$")
		else
			authority, rest = string.match(url, "^([^/@:]+@%[[^%]/]+%]):(.*)$")
		end
		if authority == nil then
			local colon = string.find(url, ":", 1, true)
			if colon ~= nil and not string.find(string.sub(url, 1, colon - 1), "/", 1, true) then
				authority = string.sub(url, 1, colon - 1)
				rest = string.sub(url, colon + 1)
			end
		end
		if authority ~= nil then
			if rest == "" or string.find(authority, "%s") then
				return nil
			end
			local host_part = string.match(authority, "([^@]*)$")
			local ok
			host, ok = extract_host(host_part)
			if not ok or host == nil or host == "" then
				return nil
			end
			path = string.sub(rest, 1, 2) == "/~" and string.sub(rest, 2) or rest
		else
			path = url
		end
	else
		path = url
	end
	path = string.gsub(path, "^/+", "")
	path = string.gsub(path, "/+$", "")
	if string.sub(path, -4) == ".git" then
		path = string.sub(path, 1, -5)
	end
	path = string.gsub(path, "/+$", "")
	if host ~= nil and host ~= "" then
		return host .. "/" .. path
	end
	return "/" .. path
end

end
