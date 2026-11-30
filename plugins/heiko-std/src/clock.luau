-- `heiko.now`, `heiko.now_ms`, and `heiko.time`: the time a hook runs at
-- and host local-time formatting/parsing, awaited.

return function(heiko)

-- The time of the step, in Unix seconds, from the `env` a hook is
-- given: the host's clock, which a test sets.
function heiko.now(env)
	return env.now.unix
end

-- The time of the step, in milliseconds since 1970, from `env.now`.
function heiko.now_ms(env)
	return env.now.ms or (env.now.unix * 1000)
end

-- Awaited host local-time helpers (`heiko.cmd.time`).
local time = {}
heiko.time = time

-- Formats Unix seconds `at` in the host's local time as `YYYY-MM-DD HH:MM`.
function time.format(at)
	return heiko.await(heiko.cmd.time.format(at))
end

-- Parses local `YYYY-MM-DD HH:MM` text into Unix seconds, or nil.
function time.parse(text)
	return heiko.await(heiko.cmd.time.parse(text))
end

-- Parses a duration (`90m`, `2h`, `3d`) into seconds, or nil.
function time.duration(text)
	return heiko.await(heiko.cmd.time.duration(text))
end

end
