//! A sheet is a bounded rectangular snapshot. A program supplies only
//! values. Delimiters, quoting and the file type belong to the client.

use serde::{Deserialize, Serialize};

use super::Label;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
enum Cell {
    Text(String),
    Number(serde_json::Number),
    Boolean(bool),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Grid {
    columns: Vec<Label>,
    rows: Vec<Vec<Cell>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "Grid")]
pub struct Sheet(Grid);

impl TryFrom<Grid> for Sheet {
    type Error = &'static str;

    fn try_from(grid: Grid) -> Result<Self, Self::Error> {
        let width = grid.columns.len();
        if !(1..=64).contains(&width)
            || grid.rows.iter().any(|r| r.len() != width)
        {
            return Err("Use 1 to 64 named columns and one cell per column");
        }
        if grid.rows.len() > 10_000
            || serde_json::to_vec(&grid)
                .map_err(|_| "Invalid contents")?
                .len()
                > 512 * 1024
        {
            return Err("Export up to 10,000 rows and 512 KiB at once");
        }
        if grid
            .rows
            .iter()
            .flatten()
            .any(|v| matches!(v, Cell::Text(t) if t.contains('\0')))
        {
            return Err("Exported text cannot contain a null character");
        }
        Ok(Self(grid))
    }
}

impl Sheet {
    pub fn csv(&self) -> String {
        let mut result = String::new();
        for (i, header) in self.0.columns.iter().enumerate() {
            if i > 0 {
                result.push(',');
            }
            text(&mut result, header.as_str());
        }
        result.push_str("\r\n");
        for row in &self.0.rows {
            for (i, cell) in row.iter().enumerate() {
                if i > 0 {
                    result.push(',');
                }
                match cell {
                    Cell::Text(value) => text(&mut result, value),
                    Cell::Number(n) => result.push_str(&n.to_string()),
                    Cell::Boolean(b) => {
                        result.push_str(if *b { "true" } else { "false" })
                    }
                }
            }
            result.push_str("\r\n");
        }
        result
    }
}

fn text(out: &mut String, value: &str) {
    out.push('"');
    // Quoting alone does not stop spreadsheets interpreting a formula.
    let first = value.trim_start_matches(|c: char| {
        c.is_whitespace() || c.is_control() || c == '\u{feff}'
    });
    if value.starts_with(['\t', '\r', '\n'])
        || first.starts_with(['=', '+', '-', '@', '＝', '＋', '－', '＠'])
    {
        out.push('\'');
    }
    out.push_str(&value.replace('"', "\"\""));
    out.push('"');
}

#[cfg(test)]
mod tests {
    use serde_json::{from_value, json};

    use super::*;

    #[test]
    fn tables_preserve_units_and_quote_data_without_enabling_formulas() {
        let sheet: Sheet = from_value(json!({
            "columns":["Name", "Amount", "@label"],
            "rows":[["Jo, \"Léo\"\nB", -2, true],["  =1+2", "-1", "\t@a"]]
        }))
        .unwrap();
        assert_eq!(
            sheet.csv(),
            concat!(
                "\"Name\",\"Amount\",\"'@label\"\r\n",
                "\"Jo, \"\"Léo\"\"\nB\",-2,true\r\n",
                "\"'  =1+2\",\"'-1\",\"'\t@a\"\r\n",
            )
        );
    }

    #[test]
    fn exports_have_fixed_columns_and_no_paths_or_nested_data() {
        for bad in [
            json!({"columns":[],"rows":[]}),
            json!({"columns":["Name"],"rows":[["a", "b"]]}),
            json!({"columns":["Amount"],"rows":[[{"value":1}]]}),
            json!({"columns":["Name"],"rows":[["a\0b"]]}),
            json!({"columns":["Name"],"rows":[],"path":"/tmp/foo"}),
            json!({"columns":["Name"],"rows":[["a".repeat(512 * 1024)]]}),
        ] {
            assert!(from_value::<Sheet>(bad).is_err());
        }
    }
}
