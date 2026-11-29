-- Event coalescing window, retry backoff, status derivation, and daily token
-- cap gating for autonomous agents (ADR 0037, ADR 0070).

local M = {}

M.RETRY_SECS = 30

local function opt(v: any): any
	if v == nil or v == json.null then
		return nil
	end
	return v
end

-- Effective token cap on `day`: base `daily_cap` plus today's extra allowance
-- when `extra_day == day`.
function M.cap_on(daily_cap: number, extra_today: number, extra_day: string?, day: string): number
	local ed = opt(extra_day)
	if ed ~= nil and ed == day then
		return daily_cap + extra_today
	end
	return daily_cap
end

-- Decides whether queued events may start a turn right now and computes the
-- agent's current status and daily cap.
function M.decide(input: { [string]: any }): { [string]: any }
	local now = math.floor(tonumber(input.now) or 0)
	local day = tostring(input.day or "")
	local paused = input.paused == true
	local running = input.running == true
	local raw_retry = opt(input.retry_at)
	local raw_oldest = opt(input.queue_oldest)
	local retry_at = if raw_retry ~= nil then math.floor(tonumber(raw_retry) or 0) else nil
	local queue_oldest = if raw_oldest ~= nil then math.floor(tonumber(raw_oldest) or 0) else nil
	local queue_len = math.floor(tonumber(input.queue_len) or 0)
	local used_today = math.floor(tonumber(input.used_today) or 0)
	local daily_cap = math.floor(tonumber(input.daily_cap) or 0)
	local extra_today = math.floor(tonumber(input.extra_today) or 0)
	local extra_day = opt(input.extra_day)
	local window_secs = math.floor(tonumber(input.window_secs) or 0)

	local cap_today = M.cap_on(daily_cap, extra_today, extra_day, day)
	local status = "waiting"
	if paused then
		status = "paused"
	elseif running then
		status = "working"
	elseif used_today >= cap_today then
		status = "at_cap"
	end

	local waited = queue_oldest ~= nil and now >= (queue_oldest + window_secs)
	local retry_ok = retry_at == nil or now >= retry_at
	local deliver = queue_len > 0
		and waited
		and retry_ok
		and not paused
		and not running
		and used_today < cap_today

	return {
		deliver = deliver,
		status = status,
		cap_today = cap_today,
		retry_secs = M.RETRY_SECS,
	}
end

return M
