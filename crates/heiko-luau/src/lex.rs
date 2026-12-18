//! Static `require(...)` extraction for Luau sources backed by
//! `tree-sitter-luau`.

use std::{cell::RefCell, collections::BTreeSet, ops::Range};

use tree_sitter::{Node, Parser};

/// A static literal `require("...")` call site with its argument byte span.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportSite {
    pub name: String,
    pub source: Range<usize>,
}

/// Constructs a fresh `tree-sitter` parser configured for Luau.
pub fn new_parser() -> Result<Parser, String> {
    let mut parser = Parser::new();
    parser
        .set_language(&tree_sitter_luau::LANGUAGE.into())
        .map_err(|error| error.to_string())?;
    Ok(parser)
}

thread_local! {
    static LUAU_PARSER: RefCell<Parser> = RefCell::new({
        let mut parser = Parser::new();
        parser
            .set_language(&tree_sitter_luau::LANGUAGE.into())
            .expect("tree-sitter-luau grammar should load");
        parser
    });
}

fn unquote_string_literal(text: &str) -> Option<&str> {
    match text.as_bytes().first().copied()? {
        quote @ (b'"' | b'\'') => {
            let quote = char::from(quote);
            text.strip_prefix(quote)?.strip_suffix(quote)
        }
        b'[' => {
            let (eqs, rest) = text.strip_prefix('[')?.split_once('[')?;
            if !eqs.bytes().all(|b| b == b'=') {
                return None;
            }
            let body = rest
                .strip_suffix(']')?
                .strip_suffix(eqs)?
                .strip_suffix(']')?;
            Some(
                body.strip_prefix("\r\n")
                    .or_else(|| body.strip_prefix('\n'))
                    .unwrap_or(body),
            )
        }
        _ => None,
    }
}

fn extract_require_arg<'a>(node: Node<'_>, source: &'a str) -> Option<&'a str> {
    if node.kind() != "function_call" {
        return None;
    }
    let callee = node.child_by_field_name("name")?;
    if callee.kind() != "identifier"
        || &source[callee.byte_range()] != "require"
    {
        return None;
    }
    let args_node = node.child_by_field_name("arguments")?;
    let mut cursor = args_node.walk();
    let mut args = args_node
        .named_children(&mut cursor)
        .filter(|child| !child.is_extra());
    let arg = args.next()?;
    if args.next().is_some() || arg.kind() != "string" {
        return None;
    }
    unquote_string_literal(&source[arg.byte_range()])
}

/// Extracts every static module name passed to a standalone `require` call in
/// `source` (`require("x")`, `require 'x'`, `require [[x]]`, spaced or
/// commented), visiting both top-level code and `{...}` expressions inside
/// backtick interpolated strings while skipping comments and string bodies.
pub fn requires(source: &str) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    let tree =
        LUAU_PARSER.with(|parser| parser.borrow_mut().parse(source, None));
    let Some(tree) = tree else {
        return names;
    };

    let mut stack = vec![tree.root_node()];
    while let Some(node) = stack.pop() {
        if let Some(name) = extract_require_arg(node, source) {
            names.insert(crate::vm::normalize_module_name(name).to_owned());
        }
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            if !child.is_extra() {
                stack.push(child);
            }
        }
    }
    names
}

fn named_children(node: Node<'_>) -> Vec<Node<'_>> {
    node.named_children(&mut node.walk())
        .filter(|child| !child.is_extra())
        .collect()
}

/// Collects every static `require("<module>")` call site in `source`, rejecting
/// syntax errors, non-literal/invalid module names, and any aliasing or
/// shadowing of `require`.
pub fn import_sites(source: &str) -> Result<Vec<ImportSite>, String> {
    LUAU_PARSER.with(|parser| {
        imports_with_parser(&mut parser.borrow_mut(), source, true)
    })
}

/// Same as [`import_sites`], reusing a caller-provided [`Parser`].
pub fn import_sites_with_parser(
    parser: &mut Parser,
    source: &str,
) -> Result<Vec<ImportSite>, String> {
    imports_with_parser(parser, source, true)
}

/// Finds valid literal imports while an editor buffer is still incomplete.
pub fn editor_import_sites(source: &str) -> Result<Vec<ImportSite>, String> {
    LUAU_PARSER.with(|parser| {
        imports_with_parser(&mut parser.borrow_mut(), source, false)
    })
}

fn imports_with_parser(
    parser: &mut Parser,
    source: &str,
    strict: bool,
) -> Result<Vec<ImportSite>, String> {
    let tree = parser.parse(source, None).ok_or("cannot parse source")?;
    let root = tree.root_node();
    if strict && root.has_error() {
        return Err("invalid Luau syntax".to_owned());
    }
    let mut nodes = vec![root];
    let mut calls = BTreeSet::new();
    let mut references = BTreeSet::new();
    let mut modules = Vec::new();
    while let Some(node) = nodes.pop() {
        let text = |node: Node<'_>| &source[node.byte_range()];
        if node.kind() == "identifier" && text(node) == "require" {
            references.insert(node.start_byte());
        }
        if node.kind() == "function_call"
            && let Some(callee) = node.child_by_field_name("name")
            && text(callee) == "require"
        {
            let line = node.start_position().row + 1;
            let args = node
                .child_by_field_name("arguments")
                .map(named_children)
                .unwrap_or_default();
            let [argument] = args.as_slice() else {
                if !strict {
                    continue;
                }
                return Err(format!(
                    "line {line}: require takes one literal module name"
                ));
            };
            let name = unquote_string_literal(text(*argument))
                .map(crate::vm::normalize_module_name)
                .filter(|name| {
                    !name.is_empty()
                        && name.bytes().all(|ch| {
                            ch.is_ascii_alphanumeric()
                                || matches!(ch, b'_' | b'-')
                        })
                })
                .map(str::to_owned);
            let Some(name) = name else {
                if !strict {
                    continue;
                }
                return Err(format!(
                    "line {line}: require needs a literal module name"
                ));
            };
            modules.push(ImportSite {
                name,
                source: argument.byte_range(),
            });
            calls.insert(callee.start_byte());
        }
        nodes.extend(named_children(node));
    }
    if strict && let Some(offset) = references.difference(&calls).next() {
        let line = source.as_bytes()[..*offset]
            .iter()
            .filter(|&&byte| byte == b'\n')
            .count()
            + 1;
        return Err(format!(
            "line {line}: aliasing or shadowing require is not supported"
        ));
    }
    modules.sort_unstable_by_key(|site| site.source.start);
    Ok(modules)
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
    fn requires_stays_in_sync_across_strings_and_comments_in_braces() {
        let src = r#"local x = `a {"}"} {--[[ } ` ]] require("in_interp")}` .. require("after")"#;
        assert_eq!(
            requires(src),
            BTreeSet::from(["after".to_owned(), "in_interp".to_owned()])
        );
    }

    #[test]
    fn requires_ignores_method_calls_non_literals_and_multi_args() {
        let src = r#"
            local a = obj:require("colon_method")
            local b = require()
            local c = require("first", "second")
            local d = require(`interpolated`)
            local e = require(dynamic_name)
            local f = require("a" .. "b")
            local g = require(("parenthesized"))
            local h = require --[[comment]] "spaced"
            local i = require([[long]])
            local j = require [=[
leading_newline]=]
        "#;
        assert_eq!(
            requires(src),
            BTreeSet::from([
                "leading_newline".to_owned(),
                "long".to_owned(),
                "spaced".to_owned(),
            ])
        );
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
