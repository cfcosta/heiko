//! Which plugin views each phone is sent
//! (`heiko_ui::mirror::PhoneViewSubscriptions`), as the window and
//! `heiko serve` both keep it: a phone gets the views it asked for, and
//! after a change only those whose answer changed; a phone that drops a
//! view or leaves is sent it no more; a heartbeat goes to every phone
//! heard from or drawing a view. Checked against a plain record of what
//! each phone asked for and what each view was last built as.

use std::collections::{BTreeMap, BTreeSet};

use hegel::{TestCase, generators as gs};
use heiko_ui::mirror::PhoneViewSubscriptions;
use heiko_ui_plugin::wire::{Built, Layout, View, ViewKey};
use heiko_ui_remote::update::HostUpdate;

const DEVICES: [&str; 3] = ["phone-a", "phone-b", "phone-c"];
const PAGES: [&str; 3] = ["board", "notes", "settings"];

/// The view of page `page` of a plugin no computer-only rule covers.
fn key(page: usize) -> ViewKey {
    ViewKey {
        view: View::Title {
            plugin: "views-under-test".into(),
            page: PAGES[page].into(),
            params: BTreeMap::new(),
        },
        layout: Layout::of(true, 400.),
    }
}

/// What page `page` builds as at `version` of what the host applied.
fn built(page: usize, version: u32) -> Built {
    Built::Title {
        title: format!("{}-{version}", PAGES[page]),
    }
}

/// The page a key names.
fn page_of(key: &ViewKey) -> usize {
    let View::Title { page, .. } = &key.view else {
        panic!("not a page title: {key:?}");
    };
    PAGES.iter().position(|name| name == page).unwrap()
}

fn answers(update: HostUpdate) -> Vec<(ViewKey, Built)> {
    let HostUpdate::Views { answers } = update else {
        panic!("not views: {update:?}");
    };
    answers
}

struct Subscribing {
    phones: PhoneViewSubscriptions,
    /// What the host applied, as a version of each page.
    content: [u32; 3],
    /// The phones heard from since they last left.
    heard: BTreeSet<&'static str>,
    /// The pages each phone draws.
    drawn: BTreeMap<&'static str, BTreeSet<usize>>,
    /// The version each drawn page was last built at.
    last_built: BTreeMap<usize, u32>,
}

impl Subscribing {
    fn build(&self) -> impl Fn(&ViewKey) -> Built + use<> {
        let content = self.content;
        move |key| {
            let page = page_of(key);
            built(page, content[page])
        }
    }

    fn device(tc: &TestCase) -> &'static str {
        tc.draw(gs::sampled_from(DEVICES.to_vec()))
    }

    fn pages(tc: &TestCase) -> Vec<usize> {
        tc.draw(gs::vecs(gs::integers::<usize>().max_value(2)).max_size(3))
    }

    /// Pages no phone draws any more are not built again.
    fn forget_undrawn(&mut self) {
        let drawn: BTreeSet<usize> =
            self.drawn.values().flatten().copied().collect();
        self.last_built.retain(|page, _| drawn.contains(page));
    }
}

#[hegel::state_machine]
impl Subscribing {
    /// A phone asks for views: each is answered as built now.
    #[rule]
    fn ask(&mut self, tc: TestCase) {
        let device = Self::device(&tc);
        let pages = Self::pages(&tc);
        let build = self.build();
        let got = answers(self.phones.ask(
            device,
            pages.iter().copied().map(key).collect(),
            build,
        ));
        let expected: Vec<(ViewKey, Built)> = pages
            .iter()
            .map(|&page| (key(page), built(page, self.content[page])))
            .collect();
        assert_eq!(got, expected);
        self.heard.insert(device);
        for page in pages {
            self.drawn.entry(device).or_default().insert(page);
            self.last_built.insert(page, self.content[page]);
        }
    }

    /// A phone no longer draws some views.
    #[rule]
    fn drop_views(&mut self, tc: TestCase) {
        let device = Self::device(&tc);
        let pages = Self::pages(&tc);
        let keys: Vec<ViewKey> = pages.iter().copied().map(key).collect();
        self.phones.drop_views(device, &keys);
        self.heard.insert(device);
        if let Some(drawn) = self.drawn.get_mut(device) {
            for page in &pages {
                drawn.remove(page);
            }
        }
        self.forget_undrawn();
    }

    /// A phone left.
    #[rule]
    fn leave(&mut self, tc: TestCase) {
        let device = Self::device(&tc);
        self.phones.leave(device);
        self.heard.remove(device);
        self.drawn.remove(device);
        self.forget_undrawn();
    }

    /// A phone was heard from.
    #[rule]
    fn see(&mut self, tc: TestCase) {
        let device = Self::device(&tc);
        self.phones.see(device);
        self.heard.insert(device);
    }

    /// The mirror was switched off: no phone is connected.
    #[rule(weight = 1)]
    fn forget_all(&mut self, _tc: TestCase) {
        self.phones.forget_all();
        self.heard.clear();
        self.drawn.clear();
        self.last_built.clear();
    }

    /// The host applied something that changes a page.
    #[rule(weight = 3)]
    fn change(&mut self, tc: TestCase) {
        let page = tc.draw(gs::integers::<usize>().max_value(2));
        self.content[page] += 1;
    }

    /// Views are built again: only those whose answer changed are sent.
    #[rule(weight = 3)]
    fn rebuild(&mut self, _tc: TestCase) {
        let build = self.build();
        let got = self.phones.rebuild(build);
        let mut expected: Vec<(ViewKey, Built)> = Vec::new();
        for (&page, version) in &mut self.last_built {
            if *version != self.content[page] {
                *version = self.content[page];
                expected.push((key(page), built(page, *version)));
            }
        }
        match got {
            None => assert!(expected.is_empty(), "missed {expected:?}"),
            Some(update) => {
                let mut got = answers(update);
                got.sort_by(|a, b| a.0.cmp(&b.0));
                expected.sort_by(|a, b| a.0.cmp(&b.0));
                assert!(!got.is_empty(), "an empty answer is sent as none");
                assert_eq!(got, expected);
            }
        }
    }

    /// Each phone holds exactly the views it draws, each as last built,
    /// and none another phone asked for.
    #[invariant(always_run)]
    fn each_phone_holds_what_it_draws(&self, _tc: TestCase) {
        for device in DEVICES {
            let held: BTreeMap<ViewKey, Built> = self
                .drawn
                .get(device)
                .into_iter()
                .flatten()
                .map(|&page| (key(page), built(page, self.last_built[&page])))
                .collect();
            assert_eq!(self.phones.views_for(device), held, "{device}");
        }
    }

    #[invariant(always_run)]
    fn subscribers_and_heartbeats_match(&self, _tc: TestCase) {
        let mut subscribers: BTreeMap<ViewKey, BTreeSet<String>> =
            BTreeMap::new();
        for (device, pages) in &self.drawn {
            for &page in pages {
                subscribers
                    .entry(key(page))
                    .or_default()
                    .insert((*device).to_owned());
            }
        }
        assert_eq!(self.phones.subscribers(), subscribers);
        let mut targets: BTreeSet<String> =
            self.heard.iter().map(|d| (*d).to_owned()).collect();
        targets.extend(subscribers.into_values().flatten());
        assert_eq!(self.phones.heartbeat_targets(), targets);
    }
}

#[hegel::test(test_cases = 200)]
fn phones_are_sent_the_views_they_draw_and_only_changes(tc: TestCase) {
    let subscribing = Subscribing {
        phones: PhoneViewSubscriptions::default(),
        content: [0; 3],
        heard: BTreeSet::new(),
        drawn: BTreeMap::new(),
        last_built: BTreeMap::new(),
    };
    hegel::stateful::machine(subscribing).steps(40).run(tc);
}

/// A view built again the same is not sent again; one that changed is,
/// once.
#[test]
fn a_view_built_the_same_is_not_sent_again() {
    let mut phones = PhoneViewSubscriptions::default();
    phones.ask("phone-a", vec![key(0)], |_| built(0, 1));
    assert_eq!(phones.rebuild(|_| built(0, 1)), None);
    assert_eq!(
        phones.rebuild(|_| built(0, 2)).map(answers),
        Some(vec![(key(0), built(0, 2))])
    );
    assert_eq!(phones.rebuild(|_| built(0, 2)), None);
}

/// A view one phone dropped is still built for the phone that draws it,
/// and for no phone once both dropped it.
#[test]
fn a_dropped_view_is_built_only_for_phones_that_still_draw_it() {
    let mut phones = PhoneViewSubscriptions::default();
    phones.ask("phone-a", vec![key(0)], |_| built(0, 1));
    phones.ask("phone-b", vec![key(0)], |_| built(0, 1));
    phones.drop_views("phone-a", &[key(0)]);
    assert!(phones.views_for("phone-a").is_empty());
    assert_eq!(
        phones.views_for("phone-b"),
        BTreeMap::from([(key(0), built(0, 1))])
    );
    phones.drop_views("phone-b", &[key(0)]);
    assert!(phones.subscribers().is_empty());
    assert_eq!(phones.rebuild(|_| built(0, 9)), None);
}

/// A phone that left gets no heartbeat and holds no view; asking again
/// when it is back answers it as the view is built now.
#[test]
fn a_phone_that_left_holds_nothing_until_it_asks_again() {
    let mut phones = PhoneViewSubscriptions::default();
    phones.see("phone-c");
    phones.ask("phone-a", vec![key(1), key(2)], |key| {
        built(page_of(key), 1)
    });
    assert_eq!(
        phones.heartbeat_targets(),
        BTreeSet::from(["phone-a".to_owned(), "phone-c".to_owned()])
    );
    phones.leave("phone-a");
    assert!(phones.views_for("phone-a").is_empty());
    assert_eq!(
        phones.heartbeat_targets(),
        BTreeSet::from(["phone-c".to_owned()])
    );
    let again = answers(phones.ask("phone-a", vec![key(1)], |_| built(1, 5)));
    assert_eq!(again, [(key(1), built(1, 5))]);
}
