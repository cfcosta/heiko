-- `heiko.http`: HTTP requests, awaited, with a failure as a value. Only a
-- hook may call these, in a plugin whose `uses.network` names the host.

return function(heiko)
local http = {}
heiko.http = http

-- Sends `request` (`{ method?, url, headers?, body?, timeout?, keep? }`):
-- returns `(response, nil)` on success, or `(nil, error_message)` on failure.
function http.request(request)
	local ok, response = heiko.try(heiko.cmd.http.request(request))
	if not ok then
		return nil, response
	end
	return response, nil
end

end
