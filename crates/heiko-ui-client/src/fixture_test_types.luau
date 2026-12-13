
type FixtureOperation = { read __heiko_fixture_operation: "declared" }
type FixtureService = { read [string]: FixtureOperation }
type FixtureRequest = {
    read id: string,
    read package: string,
    read host: string,
    read provider: string,
    read service: string,
    read project: string,
    read command: string,
    read record: string,
    read expected: string,
}
type ScriptedRead = "ready" | "loading" | "stale" | "unavailable" | "denied" | "error"
type FixtureDelivery = {
    order: ("answer_first" | "data_first")?,
    hold_answer: boolean?,
    hold_refresh: boolean?,
    drop_answer: boolean?,
    reject: boolean?,
    delay_ms: number?,
}
type FixturePage = {
    read record: (self: FixturePage, service: FixtureService, id: string) -> { [string]: unknown }?,
    read press: (self: FixturePage, operation: FixtureOperation, id: string, options: { instance: string? }?) -> FixtureRequest,
    read open_editor: (self: FixturePage, editor: string, id: string) -> (),
    read press_editor: (self: FixturePage, editor: string, id: string, control: string) -> FixtureRequest?,
    read deliver: (self: FixturePage, request: FixtureRequest, options: FixtureDelivery?) -> { read id: string, read status: string },
    read state: (self: FixturePage, request: FixtureRequest) -> string,
    read release: (self: FixturePage, request: FixtureRequest, effect: "answer" | "refresh") -> (),
    read advance: (self: FixturePage, milliseconds: number) -> { read time: number },
    read stats: (self: FixturePage) -> { read operations: number, read writes: number, read notifications: number },
    read replace_record: (self: FixturePage, service: FixtureService, row: { [string]: unknown }) -> (),
    read detach: (self: FixturePage) -> (),
}
type FixtureTest = HeikoTest & {
    read service: (alias: string) -> FixtureService,
    read mount: (app: ScreenApp, options: {
        project: string,
        records: { [FixtureService]: { { [string]: unknown } } }?,
        reads: { [FixtureService]: ScriptedRead }?,
        reverse: boolean?,
        commands: { [FixtureService]: { [string]: { [string]: unknown } } }?,
    }) -> FixturePage,
}
type SDK = { read test: FixtureTest, read ui: HeikoUi }
