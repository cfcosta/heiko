-- How the page says things.
local words = {}

local SMALL = { "one", "two", "three", "four", "five", "six", "seven", "eight", "nine" }

function words.count(n: number): string
	return SMALL[n] or tostring(n)
end

function words.capital(text: string): string
	return string.upper(string.sub(text, 1, 1)) .. string.sub(text, 2)
end

-- The first line of `text`, cut between words to `most` bytes at most.
function words.line(text: any, most: number): string
	local line = string.match(tostring(text or ""), "^%s*([^\r\n]*)") or ""
	if #line <= most then
		return line
	end
	local cut = string.sub(line, 1, most)
	-- Never in the middle of a character.
	while #cut > 0 and utf8.len(cut) == nil do
		cut = string.sub(cut, 1, -2)
	end
	local whole = string.match(cut, "^(.+)%s%S*$") or cut
	return whole .. "…"
end

function words.tokens(n: number): string
	if n >= 1e6 then
		return string.format("%.1fM", n / 1e6)
	elseif n >= 1000 then
		return string.format("%.0fk", n / 1000)
	end
	return tostring(n)
end

function words.greeting(time: string?): string
	local hour = tonumber(string.match(time or "", "^(%d+):"))
	if hour == nil then
		return "Hello."
	elseif hour >= 5 and hour < 12 then
		return "Good morning."
	elseif hour >= 12 and hour < 18 then
		return "Good afternoon."
	end
	return "Good evening."
end

-- The page's first line: what needs the person, what is done, or what is
-- going on.
function words.headline(needs: number, finished: number, working: { string }): string
	local need = if needs == 1 then "one thing needs you" else words.count(needs) .. " things need you"
	if needs > 0 and finished > 0 then
		return words.capital(need) .. ", and " .. words.count(finished) .. " finished in the last day."
	elseif needs > 0 then
		return words.capital(need) .. "."
	elseif finished > 0 then
		return words.capital(words.count(finished)) .. (if finished == 1 then " thing" else " things")
			.. " finished in the last day. Nothing needs you."
	elseif #working == 1 then
		return working[1] .. " is working. Nothing needs you."
	elseif #working > 1 then
		return words.capital(words.count(#working)) .. " agents are working. Nothing needs you."
	end
	return "Nothing needs you."
end

return words
