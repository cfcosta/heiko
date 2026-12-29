local author = require("author")
local object = author.object
local command = author.commands(require("heiko").cmd.agents.program)
local files, version = author.files, author.version
local installed = {type="boolean"}
local names = {type="array",items={type="string"}}
local result = object({installed=installed,version=version},{"installed","version"})

local example = {
    ["src/agent.luau"] = [==[
local heiko = require("heiko")
return heiko.agent {
    triggers = {
        inbox = { message = true },
        morning = { at = "08:30", days = {"Mon","Tue","Wed","Thu","Fri"} },
    },
}
]==],
    ["tests/triggers.luau"] = [==[
local t=require("heiko").test
t.case("hear teammates and start on weekday mornings",function()
    local triggers=t.agent({}):describe().triggers
    t.equal(triggers[1].kind.kind,"message")
    t.equal(triggers[2].name,"morning")
end)
]==],
}
local guide = [==[
Read your current program with program_read. Keep the behavior you want, edit src/agent.luau and any sibling modules or tests, then run program_test on the complete files map. Use program_publish with files and the version you read as base (omit only if no version exists). If the version changed, read the current source and reconcile. A publish tests again. program_revert swaps the last two versions. Reverting the first install removes its triggers.

The host supplies your identity and manifest. Use only src/<module>.luau and tests/<suite>.luau. A program describes what wakes you in future sessions. Keep one message trigger to receive teammates' messages. Timers, local commands and granted MCP resources and tool polls are available. Use schedule with action="notify" for reminders that need no model turn. No grants are changed by publishing. Load the heiko-agents skill for trigger definitions and examples, and app_guide to build interactive pages.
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
        object({files=files},{"files"}),object({triggers=names,tests={type="array",items={type="object"}}},{"tests","triggers"})),
    publish=command("publish","Test and install your own Luau program. Pass the last program_read version as base.",
        object({base=version,files=files},{"files"}),result),
    revert=command("revert","Revert your last program change, including a first installation.",
        object({version=version},{"version"}),result),
}
