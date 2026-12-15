export type AgentsOverviewStatus = "working" | "waiting" | "paused" | "at_cap" | "broken"
export type AgentsOverviewWake = {
	read kind: string,
	read label: string,
	read error: boolean,
}
export type AgentsOverviewRow = {
	read id: string,
	read revision: string,
	read name: string,
	read purpose: string,
	read status: AgentsOverviewStatus,
	read status_label: string,
	read caption: string?,
	read sandbox_warning: string?,
	read wakes: { AgentsOverviewWake },
	read last_line: string?,
	read last_at_ms: number?,
	read allowance_percent: string,
	read allowance_lit: number,
	read allowance_total: number,
	read allowance_hot: boolean,
	read project_id: string?,
	read chat_run_id: string?,
	read has_chat: boolean,
	read can_allow_more: boolean,
}
export type AgentsOverview = {
	read revision: string,
	read total: number,
	read waits: number,
	read can_create: boolean,
	read has_needs_you: boolean,
	read rows: { AgentsOverviewRow },
}
export type AgentsOverviewAction =
	| { kind: "open_chat", id: string }
	| { kind: "open_project", id: string }
	| { kind: "new_agent" }
	| { kind: "allow_more", id: string }
