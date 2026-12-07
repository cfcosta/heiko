//! Shared Luau lexical scanners for trivia, comments, quoted and raw
//! long-bracket strings, backtick interpolated strings, and static `require`
//! extraction.

use std::collections::BTreeSet;

/// If `bytes` starts with a Luau long-bracket opener `[=*[`, returns the
/// count of `=` signs.
pub fn long_bracket_eqs(bytes: &[u8]) -> Option<usize> {
    if bytes.first() != Some(&b'[') {
        return None;
    }
    let eqs = bytes[1..].iter().take_while(|&&b| b == b'=').count();
    (bytes.get(1 + eqs) == Some(&b'[')).then_some(eqs)
}

/// Finds the matching `]=*]` closing a long bracket opened at `start` with
/// `eqs` `=` signs, returning `(content_end, after_close)`.
pub fn find_long_bracket_end(
    bytes: &[u8],
    start: usize,
    eqs: usize,
) -> Option<(usize, usize)> {
    let mut i = start + 2 + eqs;
    while i < bytes.len() {
        if bytes[i] == b']'
            && bytes[i + 1..].iter().take_while(|&&b| b == b'=').count() == eqs
            && bytes.get(i + 1 + eqs) == Some(&b']')
        {
            return Some((i, i + 2 + eqs));
        }
        i += 1;
    }
    None
}

/// Advances past a long-bracket literal or comment opened at `start` with
/// `eqs` `=` signs, returning `bytes.len()` if unterminated.
pub fn skip_long_bracket(bytes: &[u8], start: usize, eqs: usize) -> usize {
    find_long_bracket_end(bytes, start, eqs)
        .map_or(bytes.len(), |(_, after)| after)
}

/// Advances past a single- or double-quoted string opened at `start`,
/// stopping after the closing quote, an unescaped newline, or EOF.
pub fn skip_quoted(bytes: &[u8], start: usize) -> usize {
    let quote = bytes[start];
    let mut i = start + 1;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i = (i + 2).min(bytes.len()),
            b if b == quote || b == b'\n' => return (i + 1).min(bytes.len()),
            _ => i += 1,
        }
    }
    bytes.len()
}

/// Finds the byte offset immediately after the closing `` ` `` of a Luau
/// interpolated backtick string opened at `start`, tracking `{...}`
/// expression interpolations (including nested strings, comments, raw long
/// brackets, table braces, and nested backtick strings). Returns `None` if
/// unterminated.
pub fn find_backtick_end(bytes: &[u8], start: usize) -> Option<usize> {
    enum State {
        Template,
        Code(usize),
    }

    let mut i = start + 1;
    let mut state = State::Template;
    let mut stack: Vec<usize> = Vec::new();

    while i < bytes.len() {
        match &mut state {
            State::Template => match bytes[i] {
                b'\\' => i = (i + 2).min(bytes.len()),
                b'`' => match stack.pop() {
                    Some(braces) => {
                        state = State::Code(braces);
                        i += 1;
                    }
                    None => return Some(i + 1),
                },
                b'{' => {
                    state = State::Code(1);
                    i += 1;
                }
                _ => i += 1,
            },
            State::Code(braces) => {
                let after_trivia = skip_trivia(bytes, i);
                if after_trivia > i {
                    i = after_trivia;
                    continue;
                }
                if i >= bytes.len() {
                    break;
                }
                if let Some(eqs) = long_bracket_eqs(&bytes[i..]) {
                    i = skip_long_bracket(bytes, i, eqs);
                    continue;
                }
                match bytes[i] {
                    b'"' | b'\'' => i = skip_quoted(bytes, i),
                    b'`' => {
                        stack.push(*braces);
                        state = State::Template;
                        i += 1;
                    }
                    b'{' => {
                        *braces += 1;
                        i += 1;
                    }
                    b'}' => {
                        *braces -= 1;
                        i += 1;
                        if *braces == 0 {
                            state = State::Template;
                        }
                    }
                    _ => i += 1,
                }
            }
        }
    }
    None
}

/// Advances past a Luau backtick string opened at `start`, returning
/// `bytes.len()` if unterminated.
pub fn skip_backtick(bytes: &[u8], start: usize) -> usize {
    find_backtick_end(bytes, start).unwrap_or(bytes.len())
}

/// Advances past ASCII whitespace and `--` line or `--[=[...]=]` block
/// comments starting at `i`.
pub fn skip_trivia(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() {
        if bytes[i].is_ascii_whitespace() {
            i += 1;
        } else if bytes[i..].starts_with(b"--") {
            if let Some(eqs) = long_bracket_eqs(&bytes[i + 2..]) {
                i = skip_long_bracket(bytes, i + 2, eqs);
            } else {
                i += 2;
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
            }
        } else {
            break;
        }
    }
    i
}

pub fn is_ident_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_'
}

pub fn is_ident_continue(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// Parses a closed static string literal (`"..."`, `'...'`, or `[=[...]=]`)
/// starting at byte offset `start` in `source`, returning its inner slice and
/// the byte offset immediately after the closing delimiter.
pub fn string_literal(source: &str, start: usize) -> Option<(&str, usize)> {
    let bytes = source.as_bytes();
    match *bytes.get(start)? {
        quote @ (b'"' | b'\'') => {
            let mut i = start + 1;
            while i < bytes.len() {
                match bytes[i] {
                    b'\\' => i = (i + 2).min(bytes.len()),
                    b if b == quote => {
                        return Some((&source[start + 1..i], i + 1));
                    }
                    b'\n' => return None,
                    _ => i += 1,
                }
            }
            None
        }
        b'[' => {
            let eqs = long_bracket_eqs(&bytes[start..])?;
            let (content_end, after_close) =
                find_long_bracket_end(bytes, start, eqs)?;
            Some((&source[start + 2 + eqs..content_end], after_close))
        }
        _ => None,
    }
}

/// Extracts every static module name passed to a standalone `require` call in
/// `source` (`require("x")`, `require 'x'`, `require [[x]]`, spaced or
/// commented), visiting both top-level code and `{...}` expressions inside
/// backtick interpolated strings while skipping comments and string bodies.
pub fn requires(source: &str) -> BTreeSet<String> {
    enum Mode {
        /// Luau expressions/statements; `Some(braces)` inside `{...}` of a
        /// backtick string (`braces >= 1`), `None` at top level.
        Code(Option<usize>),
        /// Literal body of a backtick string `` `...` `` outside `{...}`.
        Template,
    }

    let bytes = source.as_bytes();
    let mut names = BTreeSet::new();
    let mut mode = Mode::Code(None);
    let mut stack: Vec<Option<usize>> = Vec::new();
    let mut after_member_op = false;
    let mut i = 0usize;

    while i < bytes.len() {
        match &mut mode {
            Mode::Template => match bytes[i] {
                b'\\' => i = (i + 2).min(bytes.len()),
                b'{' => {
                    mode = Mode::Code(Some(1));
                    after_member_op = false;
                    i += 1;
                }
                b'`' => {
                    mode = Mode::Code(stack.pop().flatten());
                    after_member_op = false;
                    i += 1;
                }
                _ => i += 1,
            },
            Mode::Code(interp_braces) => {
                let next = skip_trivia(bytes, i);
                if next > i {
                    i = next;
                    continue;
                }
                if i >= bytes.len() {
                    break;
                }
                if let Some(eqs) = long_bracket_eqs(&bytes[i..]) {
                    i = skip_long_bracket(bytes, i, eqs);
                    after_member_op = false;
                    continue;
                }
                let b = bytes[i];
                if b == b'"' || b == b'\'' {
                    i = skip_quoted(bytes, i);
                    after_member_op = false;
                    continue;
                }
                if b == b'`' {
                    stack.push(*interp_braces);
                    mode = Mode::Template;
                    after_member_op = false;
                    i += 1;
                    continue;
                }
                if b == b'{' {
                    if let Some(braces) = interp_braces {
                        *braces += 1;
                    }
                    after_member_op = false;
                    i += 1;
                    continue;
                }
                if b == b'}' {
                    after_member_op = false;
                    i += 1;
                    if let Some(braces) = interp_braces {
                        *braces -= 1;
                        if *braces == 0 {
                            mode = Mode::Template;
                        }
                    }
                    continue;
                }
                if is_ident_start(b) {
                    let start = i;
                    i += 1;
                    while i < bytes.len() && is_ident_continue(bytes[i]) {
                        i += 1;
                    }
                    let is_field = after_member_op;
                    after_member_op = false;
                    if is_field || &source[start..i] != "require" {
                        continue;
                    }
                    let after_ident = skip_trivia(bytes, i);
                    if bytes.get(after_ident) == Some(&b'(') {
                        let arg_at = skip_trivia(bytes, after_ident + 1);
                        if let Some((name, after_arg)) =
                            string_literal(source, arg_at)
                        {
                            let close_at = skip_trivia(bytes, after_arg);
                            if bytes.get(close_at) == Some(&b')') {
                                names.insert(name.to_owned());
                                i = close_at + 1;
                            }
                        }
                    } else if let Some((name, after_arg)) =
                        string_literal(source, after_ident)
                    {
                        names.insert(name.to_owned());
                        i = after_arg;
                    }
                    continue;
                }
                if b == b'.' {
                    if bytes.get(i + 1) == Some(&b'.') {
                        i += if bytes.get(i + 2) == Some(&b'.') {
                            3
                        } else {
                            2
                        };
                        after_member_op = false;
                    } else {
                        i += 1;
                        after_member_op = true;
                    }
                    continue;
                }
                if b == b':' {
                    if bytes.get(i + 1) == Some(&b':') {
                        i += 2;
                        after_member_op = false;
                    } else {
                        i += 1;
                        after_member_op = true;
                    }
                    continue;
                }
                after_member_op = false;
                i += 1;
            }
        }
    }
    names
}

#[cfg(test)]
mod tests {
    use hegel::generators as gs;

    use super::*;

    #[test]
    fn requires_handles_backtick_interpolations_and_quoted_braces() {
        let src = r#"
            local a = `hello {require("foo")} and require("not_in_template")`
            local b = `quote {"}"} and {[=[}`]=]} ` .. require("bar")
            local c = `nested { { k = `inner {require('baz')}` } }`
            local d = `escaped \{require("escaped_out")}`
            --[=[ require("in_block_comment") ]=]
            local e = obj.require("method_not_global")
            local f = "p"..require [=[qux]=]
        "#;
        let found = requires(src);
        assert_eq!(
            found,
            BTreeSet::from([
                "bar".to_owned(),
                "baz".to_owned(),
                "foo".to_owned(),
                "qux".to_owned(),
            ])
        );
    }

    #[test]
    fn skip_backtick_stays_in_sync_across_strings_and_comments_in_braces() {
        let src = b"`a {\"}\"} {--[[ } ` ]] 1}` + 2";
        let end = skip_backtick(src, 0);
        assert_eq!(&src[end..], b" + 2");
    }

    #[hegel::test(test_cases = 300)]
    fn requires_extracts_interpolated_and_post_backtick_calls_accurately(
        tc: hegel::TestCase,
    ) {
        let modules = ["alpha", "beta", "gamma", "delta"];
        let count = tc.draw(gs::integers::<usize>().min_value(1).max_value(6));
        let mut pieces = Vec::new();
        let mut expected = BTreeSet::new();

        for idx in 0..count {
            let name = modules[tc.draw(gs::integers::<usize>().max_value(3))];
            let kind = tc.draw(gs::integers::<usize>().max_value(9));
            match kind {
                0 => {
                    expected.insert(name.to_owned());
                    pieces.push(format!(
                        "local v{idx} = `pre {{require(\"{name}\")}} post`"
                    ));
                }
                1 => {
                    expected.insert(name.to_owned());
                    pieces.push(format!(
                        "local v{idx} = `brace {{\"}}\"}}` .. tostring(require('{name}'))"
                    ));
                }
                2 => {
                    expected.insert(name.to_owned());
                    pieces.push(format!(
                        "local v{idx} = `deep {{{{ k = `in {{require([[{name}]])}}` }}}}`"
                    ));
                }
                3 => {
                    expected.insert(name.to_owned());
                    pieces.push(format!(
                        "local v{idx} = `cmt {{--[=[ }} ` ]=] require [=[{name}]=]}}`"
                    ));
                }
                4 => {
                    // Template literal text outside `{...}`: not a require.
                    pieces
                        .push(format!("local v{idx} = `require(\"{name}\")`"));
                }
                5 => {
                    // Escaped `{` in template: not an interpolation.
                    pieces.push(format!(
                        "local v{idx} = `\\{{require(\"{name}\")}}`"
                    ));
                }
                6 => {
                    // Inside a string literal inside `{...}`: not a require.
                    pieces.push(format!(
                        "local v{idx} = `{{\"require('{name}')\"}}`"
                    ));
                }
                7 => {
                    // Inside a block comment inside `{...}`: not a require.
                    pieces.push(format!(
                        "local v{idx} = `{{--[[ require(\"{name}\") ]] 1}}`"
                    ));
                }
                8 => {
                    // Member call `.require(...)`: not a global require.
                    pieces.push(format!(
                        "local v{idx} = pkg.require(\"{name}\")"
                    ));
                }
                _ => {
                    expected.insert(name.to_owned());
                    pieces.push(format!(
                        "local v{idx} = require(--[[c]] \"{name}\")"
                    ));
                }
            }
        }

        let source = pieces.join("\n");
        assert_eq!(requires(&source), expected, "source:\n{source}");
    }
}
