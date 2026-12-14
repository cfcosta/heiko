//! Literal module imports shared by the host packer and client loader.

use std::{collections::BTreeSet, ops::Range};

fn children(node: tree_sitter::Node<'_>) -> Vec<tree_sitter::Node<'_>> {
    node.named_children(&mut node.walk())
        .filter(|child| !child.is_extra())
        .collect()
}

fn literal_module(text: &str) -> Option<String> {
    match text.as_bytes().first().copied()? {
        quoted @ (b'"' | b'\'') => {
            let quote = char::from(quoted);
            Some(text.strip_prefix(quote)?.strip_suffix(quote)?.to_owned())
        }
        b'[' => {
            let (eqs, remaining) = text.strip_prefix('[')?.split_once('[')?;
            if !eqs.bytes().all(|byte| byte == b'=') {
                return None;
            }
            let body = remaining
                .strip_suffix(']')?
                .strip_suffix(eqs)?
                .strip_suffix(']')?;
            Some(
                body.strip_prefix("\r\n")
                    .or_else(|| body.strip_prefix('\n'))
                    .unwrap_or(body)
                    .to_owned(),
            )
        }
        _ => None,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportSite {
    pub name: String,
    pub source: Range<usize>,
}

pub(crate) fn new_parser() -> Result<tree_sitter::Parser, String> {
    let mut parser = tree_sitter::Parser::new();
    parser
        .set_language(&tree_sitter_luau::LANGUAGE.into())
        .map_err(|error| error.to_string())?;
    Ok(parser)
}

/// Collect the permitted call sites before rejecting references that could
/// pass or alias the import function. Work from the syntax tree so interpolated
/// expressions are checked and comments or ordinary string bodies are ignored.
pub fn import_sites(source: &str) -> Result<Vec<ImportSite>, String> {
    let mut parser = new_parser()?;
    import_sites_with_parser(&mut parser, source)
}

pub(crate) fn import_sites_with_parser(
    parser: &mut tree_sitter::Parser,
    source: &str,
) -> Result<Vec<ImportSite>, String> {
    imports_with_parser(parser, source, true)
}

/// Finds valid literal imports while an editor buffer is still incomplete.
pub fn editor_import_sites(source: &str) -> Result<Vec<ImportSite>, String> {
    let mut parser = new_parser()?;
    imports_with_parser(&mut parser, source, false)
}

fn imports_with_parser(
    parser: &mut tree_sitter::Parser,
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
        let text = |node: tree_sitter::Node<'_>| &source[node.byte_range()];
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
                .map(children)
                .unwrap_or_default();
            let [argument] = args.as_slice() else {
                if !strict {
                    continue;
                }
                return Err(format!(
                    "line {line}: require takes one literal module name"
                ));
            };
            let name = literal_module(text(*argument)).filter(|name| {
                !name.is_empty()
                    && name.bytes().all(|ch| {
                        ch.is_ascii_alphanumeric() || matches!(ch, b'_' | b'-')
                    })
            });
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
        nodes.extend(children(node));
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
