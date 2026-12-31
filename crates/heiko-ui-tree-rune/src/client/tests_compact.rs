//! What a phone makes of a plugin's rows.

use hegel::{TestCase, generators as gs};
use heiko_ui_client::plan::{Node, Style, Surface};

use super::{collapse_rows_for_compact, is_columns};

fn text(text: &str) -> Node {
    Node::Text {
        key: None,
        text: text.into(),
    }
}

fn styled(style: Style, content: Node) -> Node {
    Node::Styled {
        style,
        content: Box::new(content),
    }
}

fn cell(content: Node) -> Node {
    let style = Style {
        grow: Some(true),
        ..Style::default()
    };
    styled(style, content)
}

fn row(children: Vec<Node>) -> Node {
    Node::Row {
        key: None,
        children,
    }
}

fn table_row(surface: Option<Surface>, cells: &[&str]) -> Node {
    let style = Style {
        surface,
        ..Style::default()
    };
    styled(style, row(cells.iter().map(|c| cell(text(c))).collect()))
}

fn compact(mut node: Node) -> Node {
    collapse_rows_for_compact(&mut node);
    node
}

/// The texts of a tree in their order, without the names of columns.
fn texts(node: &Node, out: &mut Vec<String>) {
    match node {
        Node::Text { text, .. } => out.push(text.clone()),
        Node::Styled { style, content } => {
            if style.surface != Some(Surface::TableHead) {
                texts(content, out);
            }
        }
        Node::Row { children, .. } | Node::Stack { children, .. } => {
            children.iter().for_each(|child| texts(child, out));
        }
        _ => {}
    }
}

fn has_columns(node: &Node) -> bool {
    is_columns(node)
        || match node {
            Node::Styled { content, .. } => has_columns(content),
            Node::Row { children, .. } | Node::Stack { children, .. } => {
                children.iter().any(has_columns)
            }
            _ => false,
        }
}

#[test]
fn the_cells_of_a_table_stand_under_each_other() {
    let table = compact(Node::Stack {
        key: None,
        children: vec![
            table_row(Some(Surface::TableHead), &["Skill", "What it is for"]),
            table_row(None, &["code-review", "Reviews the current diff"]),
        ],
    });
    let Node::Stack { children, .. } = table else {
        panic!("{table:?}");
    };
    // Nothing to name: the columns are gone.
    assert_eq!(children.len(), 1, "{children:?}");
    let Node::Styled { style, content } = &children[0] else {
        panic!("{children:?}");
    };
    assert_eq!(style.surface, Some(Surface::TableRow));
    let Node::Stack {
        children: cells, ..
    } = content.as_ref()
    else {
        panic!("{content:?}");
    };
    // A growing cell in a column has no width of its own.
    for cell in cells {
        assert!(
            matches!(cell, Node::Styled { style, .. } if style.grow.is_none())
        );
    }
}

#[test]
fn a_line_with_free_space_stays_a_line() {
    let line = row(vec![text("1 of 3"), cell(text("")), text("Next")]);
    assert_eq!(compact(line.clone()), line);
    let named = row(vec![cell(text("#7 A memory")), text("2 days ago")]);
    assert_eq!(compact(named.clone()), named);
}

fn tree(tc: &TestCase, depth: usize) -> Node {
    let kind = if depth == 0 {
        0
    } else {
        tc.draw(gs::integers::<u8>().min_value(0).max_value(4))
    };
    if kind == 0 {
        let n = tc.draw(gs::integers::<u8>().min_value(0).max_value(9));
        return text(&if n == 0 {
            String::new()
        } else {
            format!("t{n}")
        });
    }
    if kind == 1 {
        let surfaces = [None, Some(Surface::TableHead), Some(Surface::Card)];
        let pick = tc.draw(gs::integers::<u8>().min_value(0).max_value(2));
        let style = Style {
            grow: tc.draw(gs::booleans()).then_some(true),
            surface: surfaces[usize::from(pick)],
            ..Style::default()
        };
        return styled(style, tree(tc, depth - 1));
    }
    let count = tc.draw(gs::integers::<u8>().min_value(0).max_value(4));
    let children = (0..count).map(|_| tree(tc, depth - 1)).collect();
    if kind == 2 {
        Node::Stack {
            key: None,
            children,
        }
    } else {
        row(children)
    }
}

#[hegel::test]
fn a_phone_has_no_columns_and_loses_no_text(tc: TestCase) {
    let before = tree(&tc, 5);
    let after = compact(before.clone());
    assert!(!has_columns(&after), "{after:?}");
    let (mut said, mut shown) = (Vec::new(), Vec::new());
    texts(&before, &mut said);
    texts(&after, &mut shown);
    assert_eq!(said, shown);
    assert_eq!(compact(after.clone()), after);
}
