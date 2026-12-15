--!strict

local heiko = require("heiko")
local ui = heiko.ui
local kit = require("ui-kit")

local labels: { [heiko.McpServerStatus]: string } = {
	off = "Disabled",
	idle = "Not started",
	connecting = "Connecting",
	connected = "Connected",
	disconnected = "Disconnected",
	failed = "Failed",
	needs_sign_in = "Needs sign-in",
	needs_approval = "Pending approval",
}

local function server_piece(server: heiko.McpServer): heiko.Piece
	local content: { heiko.Piece } = {
		kit.heading(server.name),
		ui.badge(labels[server.status], server.status == "failed"),
	}
	if server.inherited then
		table.insert(content, ui.badge("Inherited"))
	elseif server.source == "repository" then
		table.insert(content, ui.badge("Repository"))
	end
	if server.tools > 0 then
		table.insert(content, ui.text(tostring(server.tools) .. (if server.tools == 1 then " tool" else " tools")))
	end
	return ui.row(content)
end

local function render(summary: heiko.McpSummary, viewport: heiko.VirtualViewport?, management: heiko.Piece?): heiko.Piece
	local body: { heiko.Piece } = {
		kit.heading("MCP servers"),
		ui.text(if summary.scope.kind == "global" then "Global servers" else "Project servers"),
	}
	if summary.phase == "loading" then
		table.insert(body, ui.text("Loading MCP servers…"))
	elseif summary.phase == "denied" then
		table.insert(body, ui.text("Access to these MCP servers was denied."))
	elseif summary.phase == "too_many_servers" then
		table.insert(body, ui.text("There are too many MCP servers to show here."))
	else
		if summary.phase == "cached" then
			table.insert(body, ui.badge("Offline · showing last known status"))
		end
		table.insert(body, kit.virtual_list({
			key = "mcp",
			count = #summary.servers,
			revision = summary.revision,
			row_height = 64,
			start = 0,
			rows = summary.servers,
			viewport = viewport,
			empty = ui.text("No MCP servers configured"),
			locate = function(id: string)
				for index, row in summary.servers do
					if row.id == id then
						return index - 1
					end
				end
				return nil
			end,
			render_row = function(entry: heiko.McpServer)
				return { id = entry.id, content = server_piece(entry) }
			end,
		}))
	end
	if management then
		table.insert(body, management)
	end
	return ui.stack(body)
end

return table.freeze({ render = render })
