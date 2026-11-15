//! `search_tools`'s ranking.
//!
//! | Property | Oracle |
//! | --- | --- |
//! | a tool's exact name ranks it first | construction |
//! | a word only one tool has finds only that tool | construction |
//! | the ranking is a function of the query's words | metamorphic |

use hegel::{TestCase, generators as gs};
use serde_json::json;
use heiko_codemode_host::{ToolEntry, search::Index};

fn tool(name: &str, description: &str) -> ToolEntry {
    ToolEntry {
        name: name.into(),
        description: description.into(),
        input_schema: json!({ "type": "object" }),
        output_schema: None,
        namespace: None,
        sequential: false,
    }
}

#[hegel::composite]
fn named(tc: &TestCase) -> Vec<(String, String)> {
    let names: Vec<String> = tc.draw(
        gs::vecs(gs::from_regex("[a-m]{1,6}(_[a-m]{1,6}){0,2}"))
            .unique(true)
            .min_size(1)
            .max_size(10),
    );
    names
        .into_iter()
        .map(|name| {
            let words: Vec<String> =
                tc.draw(gs::vecs(gs::from_regex("[a-m]{1,7}")).max_size(12));
            (name, words.join(" "))
        })
        .collect()
}

fn tools(named: Vec<(String, String)>) -> Vec<ToolEntry> {
    named.iter().map(|(n, d)| tool(n, d)).collect()
}

#[hegel::test]
fn an_exact_name_ranks_first(tc: TestCase) {
    let tools = tools(tc.draw(named()));
    let pick = tc.draw(gs::integers::<usize>().max_value(tools.len() - 1));
    let index = Index::new(&tools, &[]);
    let found = index.search(&tools[pick].name, 8, None);
    assert_eq!(found.first(), Some(&pick));
}

#[hegel::test]
fn a_word_only_one_tool_has_finds_only_it(tc: TestCase) {
    let mut tools = tools(tc.draw(named()));
    let pick = tc.draw(gs::integers::<usize>().max_value(tools.len() - 1));
    // Letters past `m` appear in no generated name or description.
    tools[pick].description.push_str(" zebras");
    let index = Index::new(&tools, &[]);
    assert_eq!(index.search("zebra", 8, None), [pick]);
}

/// A search is a function of the set of words it asks for: asked
/// again, or with its words in another order, it ranks the same tools
/// the same way.
/// Generator: tools whose descriptions hold every one of a few words,
/// each tool the same counts in another order, so every tool's score
/// for all the words is a sum of the same terms and they should tie;
/// a query of those words, maybe some said twice, and shuffled.
#[hegel::test]
fn the_ranking_is_a_function_of_the_querys_words(tc: TestCase) {
    let words = ["alpha", "beta", "gamma", "delta", "omega"];
    let base: Vec<usize> = tc.draw(
        gs::vecs(gs::integers::<usize>().min_value(1).max_value(4))
            .min_size(words.len())
            .max_size(words.len()),
    );
    let orders: Vec<Vec<usize>> = tc.draw(
        gs::vecs(gs::permutations(base))
            .min_size(2)
            .max_size(8),
    );
    let tools: Vec<ToolEntry> = orders
        .iter()
        .enumerate()
        .map(|(i, counts)| {
            let description: Vec<&str> = words
                .iter()
                .zip(counts)
                .flat_map(|(word, &count)| std::iter::repeat_n(*word, count))
                .collect();
            tool(&format!("t{i}"), &description.join(" "))
        })
        .collect();
    let mut query: Vec<&str> = tc.draw(gs::permutations(words.to_vec()));
    let again: Vec<&str> =
        tc.draw(gs::vecs(gs::sampled_from(words.to_vec())).max_size(3));
    query.extend(again);
    let shuffled: Vec<&str> = tc.draw(gs::permutations(query.clone()));
    let index = Index::new(&tools, &[]);
    let found = index.search(&query.join(" "), 8, None);
    for _ in 0..8 {
        assert_eq!(index.search(&query.join(" "), 8, None), found);
        assert_eq!(index.search(&shuffled.join(" "), 8, None), found);
    }
}

/// Shrunk from `the_ranking_is_a_function_of_the_querys_words`: two
/// tools with the same words in other proportions swapped places from
/// one search to the next.
#[test]
fn tools_that_should_tie_keep_their_places() {
    let tools = [
        tool("t0", "alpha beta beta gamma delta omega"),
        tool("t1", "alpha beta gamma delta delta omega"),
    ];
    let index = Index::new(&tools, &[]);
    let query = "alpha beta gamma delta omega alpha beta";
    let found = index.search(query, 8, None);
    for _ in 0..64 {
        assert_eq!(index.search(query, 8, None), found);
    }
}

#[test]
fn tokens_split_camel_case_and_drop_plurals() {
    use heiko_codemode_host::search::tokenize;
    assert_eq!(tokenize("listIssues"), ["list", "issue"]);
    assert_eq!(
        tokenize("HTTPServer for the queries"),
        ["http", "server", "query"]
    );
    assert_eq!(
        tokenize("mcp__linear__get_boxes"),
        ["mcp", "linear", "get", "box"]
    );
}
