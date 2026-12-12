//! Reads provider metadata as data. No executable modules are loaded.

use std::{collections::BTreeMap, fmt, ops::Range};

use heiko_ui_client::contract::ServiceContract;
use serde_json::{Map, Number, Value};
use tree_sitter::{Node, Parser};

use crate::runtime::Files;

const MAX_DEPTH: usize = 32;
const MAX_SOURCE: usize = 256 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Span {
    pub file: String,
    pub line: usize,
    pub column: usize,
    pub bytes: Range<usize>,
}

impl Span {
    fn of(file: &str, node: Node<'_>) -> Self {
        let start = node.start_position();
        Self {
            file: file.to_owned(),
            line: start.row + 1,
            column: start.column + 1,
            bytes: node.byte_range(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    pub span: Span,
    pub message: String,
}

impl fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}:{}:{}: {}",
            self.span.file, self.span.line, self.span.column, self.message
        )
    }
}

impl std::error::Error for Diagnostic {}

#[derive(Debug)]
pub struct ParsedContract {
    pub schema: ServiceContract,
    pub spans: BTreeMap<String, Span>,
}

impl Files {
    /// Reads the declared provider schema without starting a host actor.
    pub fn public_contract(
        &self,
    ) -> Result<Option<ParsedContract>, Diagnostic> {
        self.manifest
            .contract
            .as_ref()
            .zip(self.contract.as_ref())
            .map(|(path, source)| parse(path, source))
            .transpose()
    }
}

pub(crate) fn syntax(source: &str) -> Option<tree_sitter::Tree> {
    let mut parser = Parser::new();
    parser
        .set_language(&tree_sitter_luau::LANGUAGE.into())
        .ok()?;
    parser.parse(source, None)
}

pub(crate) fn children(node: Node<'_>) -> Vec<Node<'_>> {
    node.named_children(&mut node.walk())
        .filter(|child| !child.is_extra())
        .collect()
}

pub fn parse(file: &str, source: &str) -> Result<ParsedContract, Diagnostic> {
    let mut reader = Reader {
        file,
        source,
        spans: BTreeMap::new(),
    };
    let fallback = |message: &str| Diagnostic {
        span: Span {
            file: file.to_owned(),
            line: 1,
            column: 1,
            bytes: 0..0,
        },
        message: message.to_owned(),
    };
    if source.len() > MAX_SOURCE {
        return Err(fallback("contract source exceeds its size limit"));
    }
    let tree =
        syntax(source).ok_or_else(|| fallback("could not parse Luau"))?;
    let root = tree.root_node();
    if root.has_error() {
        let mut cursor = root.walk();
        let bad = loop {
            let node = cursor.node();
            if node.is_error() || node.is_missing() {
                break node;
            }
            if !cursor.goto_first_child() {
                while !cursor.goto_next_sibling() {
                    if !cursor.goto_parent() {
                        return Err(reader.error(root, "invalid Luau syntax"));
                    }
                }
            }
        };
        return Err(reader.error(bad, "invalid Luau syntax"));
    }
    let statements = children(root);
    let [statement] = statements.as_slice() else {
        return Err(reader.error(
            *statements.get(1).unwrap_or(&root),
            "contract must contain one return statement",
        ));
    };
    let list = children(*statement);
    let [expressions] = list.as_slice() else {
        return Err(
            reader.error(*statement, "contract must return one literal table")
        );
    };
    let values = children(*expressions);
    let [table] = values.as_slice() else {
        return Err(reader
            .error(*expressions, "contract must return one literal table"));
    };
    if statement.kind() != "return_statement"
        || table.kind() != "table_constructor"
    {
        return Err(
            reader.error(*statement, "contract must return one literal table")
        );
    }

    let value = reader.literal(*table, "", 0)?;
    let schema =
        ServiceContract::parse_json(&value.to_string()).map_err(|error| {
            let mut path = error.path.as_str();
            let span = loop {
                if let Some(span) = reader.spans.get(path) {
                    break span.clone();
                }
                let Some((parent, _)) = path.rsplit_once('.') else {
                    break Span::of(file, *table);
                };
                path = parent;
            };
            Diagnostic {
                span,
                message: error.to_string(),
            }
        })?;
    Ok(ParsedContract {
        schema,
        spans: reader.spans,
    })
}

struct Reader<'a> {
    file: &'a str,
    source: &'a str,
    spans: BTreeMap<String, Span>,
}

impl Reader<'_> {
    fn error(&self, node: Node<'_>, message: impl Into<String>) -> Diagnostic {
        Diagnostic {
            span: Span::of(self.file, node),
            message: message.into(),
        }
    }

    fn literal(
        &mut self,
        node: Node<'_>,
        path: &str,
        depth: usize,
    ) -> Result<Value, Diagnostic> {
        if depth > MAX_DEPTH {
            return Err(self.error(node, "contract exceeds its nesting limit"));
        }
        self.spans
            .insert(path.to_owned(), Span::of(self.file, node));
        match node.kind() {
            "table_constructor" => {
                let fields = children(node);
                if fields.first().is_some_and(|field| field.child_by_field_name("name").is_none()) {
                    let mut items = Vec::with_capacity(fields.len());
                    for (index, field) in fields.into_iter().enumerate() {
                        if field.child_by_field_name("name").is_some() {
                            return Err(self.error(field, "contract lists cannot mix named and positional fields"));
                        }
                        let item = field.child_by_field_name("value")
                            .ok_or_else(|| self.error(field, "contract list item has no value"))?;
                        items.push(self.literal(item, &format!("{path}[{index}]"), depth + 1)?);
                    }
                    return Ok(Value::Array(items));
                }
                let mut table = Map::new();
                for field in fields {
                    let Some(name) = field.child_by_field_name("name").filter(|name| name.kind() == "identifier" && field.child(0) == Some(*name)) else {
                        return Err(self.error(field, "contract fields must have literal names"));
                    };
                    let name_text = &self.source[name.byte_range()];
                    if table.contains_key(name_text) {
                        return Err(self.error(name, format!("duplicate field {name_text:?}")));
                    }
                    let child = field.child_by_field_name("value").ok_or_else(|| self.error(field, "contract field has no value"))?;
                    let child_path = if path.is_empty() { name_text.to_owned() } else { format!("{path}.{name_text}") };
                    table.insert(name_text.to_owned(), self.literal(child, &child_path, depth + 1)?);
                }
                Ok(Value::Object(table))
            }
            "string" => literal_string(self.source, node)
                .map(Value::String)
                .ok_or_else(|| self.error(node, "expected a plain string literal")),
            "true" | "false" => Ok(Value::Bool(node.kind() == "true")),
            "number" => number(&self.source[node.byte_range()]).map(Value::Number)
                .ok_or_else(|| self.error(node, "expected a finite numeric literal")),
            "unary_expression" if node.child(0).is_some_and(|operator| operator.kind() == "-") => {
                let operand = node.child_by_field_name("operand").filter(|operand| operand.kind() == "number")
                    .ok_or_else(|| self.error(node, "expected a finite numeric literal"))?;
                let literal = format!("-{}", &self.source[operand.byte_range()]);
                number(&literal).map(Value::Number).ok_or_else(|| self.error(node, "expected a finite numeric literal"))
            }
            _ => Err(self.error(node, "contract values must be literal tables, strings, booleans or numbers")),
        }
    }
}

pub(crate) fn literal_string(source: &str, node: Node<'_>) -> Option<String> {
    let (raw, end) =
        heiko_luau::lex::string_literal(source, node.start_byte())?;
    if end != node.end_byte() {
        return None;
    }
    if source.as_bytes()[node.start_byte()] == b'[' {
        return Some(
            raw.strip_prefix("\r\n")
                .or_else(|| raw.strip_prefix('\n'))
                .unwrap_or(raw)
                .to_owned(),
        );
    }
    let mut value = String::new();
    let mut chars = raw.chars();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            value.push(ch);
            continue;
        }
        value.push(match chars.next()? {
            'a' => '\x07',
            'b' => '\x08',
            'f' => '\x0c',
            'n' => '\n',
            'r' => '\r',
            't' => '\t',
            'v' => '\x0b',
            escaped @ ('"' | '\'' | '\\' | '\n') => escaped,
            _ => return None,
        });
    }
    Some(value)
}

fn number(text: &str) -> Option<Number> {
    let clean = text.replace('_', "");
    if let Ok(integer) = clean.parse::<u64>() {
        return Some(integer.into());
    }
    if let Ok(integer) = clean.parse::<i64>() {
        return Some(integer.into());
    }
    for (prefix, radix) in [("0x", 16), ("0b", 2)] {
        if let Some(digits) = clean.strip_prefix(prefix) {
            return u64::from_str_radix(digits, radix).ok().map(Number::from);
        }
    }
    Number::from_f64(clean.parse().ok()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXAMPLE: &str = r#"return { tasks = { version = 1, scope = "project", row = { title = "string", done = "boolean" }, queries = { list = { returns = "rows", limit = 50 } }, commands = { finish = { target = "row", returns = "row", offline = "queue" } } } }"#;

    #[test]
    fn client_contract_literal_reads_the_example_and_tracks_field_spans() {
        let original = parse("src/contract.luau", EXAMPLE).unwrap();
        let reordered = EXAMPLE.replace(
            r#"title = "string", done = "boolean""#,
            r#"done = 'boolean', title = [[string]]"#,
        );
        let commented = format!("-- leading comment\n{reordered}\n-- eof");
        let result = parse("src/contract.luau", &commented).unwrap();
        assert_eq!(original.schema, result.schema);
        assert_eq!(result.spans["tasks.queries.list.limit"].line, 2);
        let invalid = EXAMPLE.replace("limit = 50", "limit = 0");
        let error = parse("src/contract.luau", &invalid).unwrap_err();
        assert_eq!(&invalid[error.span.bytes.clone()], "0");
        assert!(
            error.message.contains("tasks.queries.list.limit"),
            "{error}"
        );
    }

    #[test]
    fn client_contract_literal_rejects_code_and_duplicate_keys_without_an_evaluator()
     {
        for (source, why) in [
            ("return { tasks = {}, tasks = {} }", "duplicate field"),
            ("return { [name()] = {} }", "literal names"),
            ("return { tasks = { 'a', b = 'b' } }", "cannot mix"),
            (
                "return { tasks = { error('side-effect marker') } }",
                "literal tables",
            ),
            ("return { tasks = function() end }", "literal tables"),
            (
                "return { tasks = error('side-effect marker') }",
                "literal tables",
            ),
            ("return { tasks = require('other') }", "literal tables"),
            ("error('side-effect marker')\nreturn {}", "one return"),
            ("return { tasks = ", "invalid Luau syntax"),
        ] {
            let error = parse("src/contract.luau", source).unwrap_err();
            assert_eq!(error.span.file, "src/contract.luau");
            assert!(error.span.line > 0 && error.span.column > 0);
            assert!(error.message.contains(why), "{source}: {error}");
        }
        let deep = format!(
            "return {}1{}",
            "{ child = ".repeat(MAX_DEPTH + 2),
            " }".repeat(MAX_DEPTH + 2)
        );
        assert!(
            parse("src/api.luau", &deep)
                .unwrap_err()
                .message
                .contains("nesting limit")
        );
    }
}
