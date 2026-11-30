-- Text as Rust's `char` and `str` read it, delegated to the host's
-- `unicode` pure primitives and `heiko.text`.
local heiko = require("heiko")

local M = {}

local UNDERSCORE = 95

-- Whether `code` is part of a word: a letter, a digit or `_`.
function M.in_word(code)
	return code == UNDERSCORE or unicode.is_alnum(code)
end

-- The words of `text`, in order, lowercased: runs of letters, digits
-- and `_`. `retry_after` is one word, `retry-after` two.
M.words = unicode.words

-- `text` without white space at its end.
M.trim_end = heiko.text.trim_end

-- Whether `text` is only white space, or empty.
M.blank = heiko.text.blank

-- The lines of `text`, as `str::lines` gives them.
M.lines = heiko.text.lines

-- How many characters `text` holds.
function M.length(text)
	return utf8.len(text) or #text
end

return M
