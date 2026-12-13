--!strict
local ui = require("heiko").ui

return ui.contributions({
    ui.run_status {
        id = "linked-issue",
        render = function(run)
            if run.issue then
                return ui.status_line("Issue", run.issue)
            end
            return nil
        end,
    },
    ui.replace.composer {
        id = "review",
        wraps = "compact-label",
        render = function(props, base)
            if props.compact then return base end
            return ui.stack({ui.text("Review before sending"), base})
        end,
    },
    ui.replace.composer {
        id = "compact-label",
        render = function(props, base)
            if props.compact then return ui.row({ui.text("Message"), base}) end
            return base
        end,
    },
})
