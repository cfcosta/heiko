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

end
