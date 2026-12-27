--!strict
-- Desktop notices (ADR 0045, 0050): it fills `heiko.notify`, showing each
-- of heiko's notices with a notice command, whose click opens the
-- notice's destination. Its setting switches them off.
local heiko = require("@heiko")

type Notice = {
	title: string,
	body: string?,
}

type NotifyEnv = {
	settings: { on: boolean? },
}

return heiko.plugin({
	fills = { "heiko.notify" },
	settings = {
		schema = {
			type = "object",
			properties = {
				on = {
					type = "boolean",
					title = "Notify me while heiko is in the background",
					description = "Show session failures and new agent notices. Click to open the session or agent inbox.",
				},
			},
		},
		default = { on = true },
	},
	notify = function(notice: Notice, _: any, env: NotifyEnv): nil
		if not env.settings.on then
			return nil
		end
		heiko.give(heiko.cmd.notice({ title = notice.title, body = notice.body }))
		return nil
	end,
})
