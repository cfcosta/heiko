--!strict
local ui = require("heiko").ui

return ui.run_status {
    id = "linked-issue",
    render = function(run)
        if run.issue then
            return ui.status_line("Issue", run.issue)
        end
        return nil
    end,
}
