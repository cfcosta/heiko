local author = require("author")
local object = author.object
local command = author.commands(require("heiko").cmd.agents.program)
local files, version = author.files, author.version
local installed = {type="boolean"}
local names = {type="array",items={type="string"}}
local result = object({installed=installed,version=version},{"installed","version"})

local example = {
    ["agent.luau"] = [==[
local heiko = require("heiko")
return heiko.agent {
    triggers = {
        inbox = { message = true },
        morning = require("morning-briefing"),
        reminder = require("follow-up-reminder"),
    },
}
]==],
    ["programs/morning-briefing.luau"] = [==[
return { at = "08:30", days = {"Mon","Tue","Wed","Thu","Fri"} }
]==],
    ["programs/follow-up-reminder.luau"] = [==[
return { command = "followup", hint = "<customer>" }
]==],
    ["tests/triggers.luau"] = [==[
local t=require("heiko").test
t.case("accept messages, morning briefings and follow-up requests",function()
    local triggers=t.agent({}):describe().triggers
    t.equal(triggers[1].kind.kind,"message")
    t.equal(triggers[2].name,"morning")
    t.equal(triggers[3].name,"reminder")
end)
]==],
}
local guide = [==[
Every module must return a function or a table. Your editable workspace contains agent.luau, memory/, skills/, programs/ and apps/. Successful publication writes your files and activates the tested revision. workspace_read({}) returns your program draft, workspace_read({app="notes"}) returns an app draft. To continue later, edit draft.change.files and call workspace_save(draft). The live version keeps running. Read again before reconciling a conflict. Test and publish draft.change to activate it.
Read your current program with program_read. Keep the behavior you want, edit agent.luau and the relevant programs or tests, then run program_test on the complete files map. Use program_publish with files and the version you read as base (omit only if no version exists). If the version changed, read the current source and reconcile. A publish tests again. program_revert swaps the last two versions. Reverting the first install removes its triggers.

The host supplies your identity. Keep agent.luau at the workspace root. Put triggers in programs/<slug>.luau and tests in tests/<suite>.luau. Load programs/morning-briefing.luau with require("morning-briefing"). The example adds a weekday briefing and a /followup command. A program describes what wakes you in future sessions. Keep one message trigger to receive teammates' messages. Timers, local commands and granted MCP resources and tool polls are available. Use schedule with action="notify" for reminders that need no model turn. No grants are changed by publishing. Load the heiko-agents skill for trigger definitions and examples, and app_guide to build interactive pages.
]==]

return {
    guide={
        description="Learn to program your own persistent triggers. Includes example files and a test.",
        parameters=author.empty,
        output_schema=object({guide={type="string"},example=files},{"guide","example"}),
        call=function() return {guide=guide,example=example} end,
    },
    read=command("read","Read your installed program, its version and granted server names.",author.empty,
        object({installed=installed,version=version,files=files,servers=names},{"installed","files","servers"})),
    test=command("test","Compile and run a complete program and its tests without installing it.",
        object({base=version,files=files},{"files"}),object({triggers=names,tests={type="array",items={type="object"}}},{"tests","triggers"})),
    publish=command("publish","Test and install your own Luau program. Pass the last program_read version as base.",
        object({base=version,files=files},{"files"}),result),
    revert=command("revert","Revert your last program change, including a first installation.",
        object({version=version},{"version"}),result),
}
