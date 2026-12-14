//! heiko-vcs's UI: the picks its log cards keep as UI state.

use std::collections::BTreeMap;

use hegel::generators as gs;
use heiko_agent::tool::RunId;
use heiko_vcs::ui::{pick, pick_key};

/// Picking changes over any clicks: a log's pick is the last change
/// clicked unless clicked again, and each card keeps its own under its
/// own key.
#[hegel::test(test_cases = 200)]
fn a_log_keeps_the_change_last_clicked(tc: hegel::TestCase) {
    // (card, which)
    let clicks: Vec<(u8, u8)> = tc.draw(gs::vecs(hegel::tuples!(
        gs::integers::<u8>().max_value(2),
        gs::integers::<u8>().max_value(3),
    )));
    let run = RunId("r".into());
    let mut state: BTreeMap<String, String> = BTreeMap::new();
    let mut model: BTreeMap<String, String> = BTreeMap::new();
    for (card, which) in &clicks {
        let (card, which) = (format!("c{card}"), format!("x{which}"));
        let key = pick_key(&run, &card);
        match pick(state.get(&key).map(String::as_str), &which) {
            Some(change) => state.insert(key, change),
            None => state.remove(&key),
        };
        if model.get(&card) == Some(&which) {
            model.remove(&card);
        } else {
            model.insert(card.clone(), which.clone());
        }
    }
    for card in 0..3 {
        let card = format!("c{card}");
        assert_eq!(state.get(&pick_key(&run, &card)), model.get(&card));
    }
}
