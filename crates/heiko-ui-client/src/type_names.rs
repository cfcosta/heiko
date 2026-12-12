//! Emit exact Luau names without interpreting contract strings as source.

use std::fmt::Write;

use crate::contract::is_identifier;

pub(crate) fn bare_identifier(name: &str) -> bool {
    is_identifier(name)
        && !name.contains('-')
        && !matches!(
            name,
            "and"
                | "break"
                | "continue"
                | "do"
                | "else"
                | "elseif"
                | "end"
                | "false"
                | "for"
                | "function"
                | "if"
                | "in"
                | "local"
                | "nil"
                | "not"
                | "or"
                | "repeat"
                | "return"
                | "then"
                | "true"
                | "until"
                | "while"
        )
}

/// Public keys appear unchanged in the indexed type.
pub fn table_key(name: &str) -> String {
    if bare_identifier(name) {
        name.to_owned()
    } else {
        format!("[{}]", string_literal(name))
    }
}

/// Stable symbols for declarations have a separate namespace from field keys.
pub fn type_symbol(domain: &str, public_name: &str) -> String {
    let mut symbol = String::from("Heiko_");
    for bytes in [domain, public_name] {
        for byte in bytes.bytes() {
            write!(&mut symbol, "{byte:02x}").expect("string formatting");
        }
        symbol.push('_');
    }
    symbol
}

pub fn string_literal(value: &str) -> String {
    let mut source = String::from("\"");
    for ch in value.chars() {
        match ch {
            '"' => source.push_str("\\\""),
            '\\' => source.push_str("\\\\"),
            ch if ch.is_control() => {
                for byte in ch.encode_utf8(&mut [0; 4]).bytes() {
                    write!(&mut source, "\\{byte:03}")
                        .expect("string formatting");
                }
            }
            ch => source.push(ch),
        }
    }
    source.push('"');
    source
}

#[cfg(test)]
mod tests {
    use std::{
        fs,
        process::{Command, Output},
    };

    use hegel::{TestCase, generators as gs};

    use super::*;

    fn analyze(source: &str) -> Output {
        let dir = tempfile::tempdir().unwrap();
        let entry = dir.path().join("types.luau");
        fs::write(&entry, source).unwrap();
        let program = std::env::var_os("HEIKO_LUAU_ANALYZE")
            .unwrap_or_else(|| "luau-analyze".into());
        Command::new(program).arg("--mode=strict").arg(entry).output()
            .expect("run luau-analyze from the development shell or HEIKO_LUAU_ANALYZE")
    }

    #[test]
    fn client_type_names_compile_with_exact_indexed_types() {
        let dashed = table_key("due-date");
        let keyword = table_key("end");
        let underscore = table_key("due_date");
        assert_eq!(dashed, "[\"due-date\"]");
        assert_eq!(keyword, "[\"end\"]");
        assert_eq!(underscore, "due_date");
        let symptom = string_literal("a\"b\\c\n0");
        let script = format!(
            "type R = {{ read {dashed}: string, read {keyword}: boolean, read {underscore}: number }}\n\
             local row: R = {{ {dashed} = {symptom}, {keyword} = true, {underscore} = 2 }}\n\
             local date: string = row[\"due-date\"]\n\
             local ended: boolean = row[\"end\"]\n\
             local other: number = row.due_date\n\
             assert(date ~= \"\" and ended and other == 2)\n"
        );
        let ok = analyze(&script);
        assert!(
            ok.status.success(),
            "{}",
            String::from_utf8_lossy(&ok.stderr)
        );
        for broken in [
            script.replace("read [\"due-date\"]", "read due-date"),
            script.replace("local ended: boolean", "local ended: number"),
        ] {
            assert!(!analyze(&broken).status.success());
        }
    }

    #[hegel::test(test_cases = 64)]
    fn client_type_names_keep_case_and_differently_punctuated_names(
        tc: TestCase,
    ) {
        let prefix = format!("word{}", tc.draw(gs::integers::<u64>()));
        let dashed = format!("{prefix}-x");
        let underscore = format!("{prefix}_x");
        let uppercase = underscore.to_uppercase();
        assert_eq!(table_key(&dashed), format!("[\"{dashed}\"]"));
        assert_eq!(table_key(&underscore), underscore);
        assert_eq!(table_key(&uppercase), uppercase);
        for keyword in ["end", "if", "local", "continue"] {
            assert_eq!(table_key(keyword), format!("[\"{keyword}\"]"));
        }
        let names = [
            type_symbol("row", &dashed),
            type_symbol("row", &underscore),
            type_symbol("row", &uppercase),
            type_symbol("service", &dashed),
        ];
        assert!(names.iter().all(|name| bare_identifier(name)));
        assert_eq!(
            names
                .iter()
                .collect::<std::collections::BTreeSet<_>>()
                .len(),
            names.len()
        );
    }
}
