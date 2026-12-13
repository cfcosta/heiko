//! jj's merge terms, as the model tests predict trees with them.

#![allow(dead_code)]

use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

/// A file's contents; `None` is no file.
pub type Val = Option<&'static str>;

/// A path's value in a tree: jj's merge terms, counted (+1 for each
/// add, -1 for each remove, zeros dropped). One value counted once is a
/// resolved file; anything else is a conflict.
#[derive(Debug, Clone, PartialEq, Eq, hegel::PrettyPrintable)]
pub struct Term(pub BTreeMap<Val, i32>);

impl Term {
    pub fn resolved(value: Val) -> Self {
        Self(BTreeMap::from([(value, 1)]))
    }

    pub fn value(&self) -> Option<Val> {
        match self.0.iter().collect::<Vec<_>>().as_slice() {
            [(value, 1)] => Some(**value),
            _ => None,
        }
    }

    fn reduce(mut counts: BTreeMap<Val, i32>) -> Self {
        counts.retain(|_, n| *n != 0);
        let positive: Vec<Val> = counts
            .iter()
            .filter(|(_, n)| **n > 0)
            .map(|(value, _)| *value)
            .collect();
        match (counts.len(), positive.as_slice()) {
            (1, [value]) | (2, [value]) => Self::resolved(*value),
            _ => Self(counts),
        }
    }

    /// What jj writes to disk for a conflict: its sides merged with a
    /// missing file read as empty, when that resolves; `None` when the
    /// file gets conflict markers.
    pub fn materialized(&self) -> Option<Val> {
        let mut counts: BTreeMap<&str, i32> = BTreeMap::new();
        for (value, n) in &self.0 {
            *counts.entry(value.unwrap_or("")).or_default() += n;
        }
        counts.retain(|_, n| *n != 0);
        let positive: Vec<&str> = counts
            .iter()
            .filter(|(_, n)| **n > 0)
            .map(|(value, _)| *value)
            .collect();
        match (counts.len(), positive.as_slice()) {
            (1, [value]) | (2, [value]) => Some(Some(*value)),
            _ => None,
        }
    }

    /// `old`, rebased from `base` onto `onto`: jj's `onto + old - base`,
    /// resolved as `trivial_merge` does with `same-change = accept`.
    pub fn rebase(onto: &Term, base: &Term, old: &Term) -> Term {
        let mut counts = onto.0.clone();
        for (value, n) in &old.0 {
            *counts.entry(*value).or_default() += n;
        }
        for (value, n) in &base.0 {
            *counts.entry(*value).or_default() -= n;
        }
        Self::reduce(counts)
    }

    /// N-way merge of `parents` over a common `base`: jj's
    /// `base + Σ(parent_i - base)`, resolved as `trivial_merge` does
    /// with `same-change = accept`.
    pub fn merge_parents(base: &Term, parents: &[&Term]) -> Term {
        let mut counts = base.0.clone();
        for parent in parents {
            for (value, n) in &parent.0 {
                *counts.entry(*value).or_default() += n;
            }
            for (value, n) in &base.0 {
                *counts.entry(*value).or_default() -= n;
            }
        }
        Self::reduce(counts)
    }

    /// ADR 0078 §3's per-path resolution pruning rule when `M`'s parent
    /// merge moves from `old_base` to `new_base`:
    /// - snaps to `new_base` when `old_m == old_base`, when `old_base`
    ///   was conflicted and `new_base` is clean, or when rebasing
    ///   `old_m` onto conflicted `new_base` stays conflicted;
    /// - preserves a resolved `old_m` when rebasing onto conflicted
    ///   `new_base` yields a resolved [`Term`].
    pub fn recompute_megamerge(
        old_base: &Term,
        new_base: &Term,
        old_m: &Term,
    ) -> Term {
        if old_m == old_base {
            return new_base.clone();
        }
        if old_base.value().is_none() {
            if new_base.value().is_some() || old_m.value().is_none() {
                return new_base.clone();
            }
            let rebased = Self::rebase(new_base, old_base, old_m);
            return if rebased.value().is_some() {
                rebased
            } else {
                new_base.clone()
            };
        }
        let rebased = Self::rebase(new_base, old_base, old_m);
        if new_base.value().is_none() && rebased.value().is_none() {
            new_base.clone()
        } else {
            rebased
        }
    }
}

/// Path to value; a path missing is no file.
pub type Tree = BTreeMap<&'static str, Term>;

pub fn get(tree: &Tree, path: &'static str) -> Term {
    tree.get(path)
        .cloned()
        .unwrap_or_else(|| Term::resolved(None))
}

pub fn set(tree: &mut Tree, path: &'static str, term: Term) {
    if term == Term::resolved(None) {
        tree.remove(path);
    } else {
        tree.insert(path, term);
    }
}

/// `old`, rebased from `base` onto `onto`, path by path. A path none of
/// them has stays missing.
pub fn rebase_tree(onto: &Tree, base: &Tree, old: &Tree) -> Tree {
    let paths: BTreeSet<&'static str> = onto
        .keys()
        .chain(base.keys())
        .chain(old.keys())
        .copied()
        .collect();
    let mut tree = Tree::new();
    for path in paths {
        set(
            &mut tree,
            path,
            Term::rebase(&get(onto, path), &get(base, path), &get(old, path)),
        );
    }
    tree
}

/// N-way merge of `parents` over `base`, path by path. A path none of
/// them has stays missing.
pub fn merge_trees(base: &Tree, parents: &[&Tree]) -> Tree {
    let mut paths: BTreeSet<&'static str> = base.keys().copied().collect();
    for parent in parents {
        paths.extend(parent.keys().copied());
    }
    let mut tree = Tree::new();
    for path in paths {
        let base_term = get(base, path);
        let parent_terms: Vec<Term> =
            parents.iter().map(|parent| get(parent, path)).collect();
        let parent_refs: Vec<&Term> = parent_terms.iter().collect();
        set(
            &mut tree,
            path,
            Term::merge_parents(&base_term, &parent_refs),
        );
    }
    tree
}

/// Recomputes `M`'s tree when its parent merge moves from `old_base` to
/// `new_base`, applying [`Term::recompute_megamerge`] path by path.
pub fn recompute_megamerge_tree_model(
    old_base: &Tree,
    new_base: &Tree,
    old_m: &Tree,
) -> Tree {
    let paths: BTreeSet<&'static str> = old_base
        .keys()
        .chain(new_base.keys())
        .chain(old_m.keys())
        .copied()
        .collect();
    let mut tree = Tree::new();
    for path in paths {
        set(
            &mut tree,
            path,
            Term::recompute_megamerge(
                &get(old_base, path),
                &get(new_base, path),
                &get(old_m, path),
            ),
        );
    }
    tree
}

/// The paths of `tree` in conflict.
pub fn conflicts(tree: &Tree) -> Vec<String> {
    tree.iter()
        .filter(|(_, term)| term.value().is_none())
        .map(|(path, _)| (*path).to_owned())
        .collect()
}

/// Keeps a markerless conflict in `candidate` when `seen`'s materialized
/// bytes match `candidate`'s resolved bytes for any path in `paths`.
pub fn retain_same_materializations(
    tc: &hegel::TestCase,
    paths: &[&'static str],
    seen: &Tree,
    candidate: &mut Tree,
    event: &str,
) {
    for &path in paths {
        let old = get(seen, path);
        if old.value().is_none()
            && let Some(value) = old.materialized()
            && get(candidate, path).value() == Some(value)
        {
            tc.event(event);
            set(candidate, path, old);
        }
    }
}

/// Builds a resolved [`Tree`] from `(path, content)` pairs.
pub fn tree_from(entries: &[(&'static str, &'static str)]) -> Tree {
    let mut tree = Tree::new();
    for &(path, value) in entries {
        set(&mut tree, path, Term::resolved(Some(value)));
    }
    tree
}

/// Writes `edits` to `dir` and returns `tree` updated with them.
/// When `conflict_event` is `Some((tc, event))`, records `event` whenever an
/// edit touches a currently-conflicted path.
pub fn write_edits(
    dir: &Path,
    tree: &Tree,
    edits: &[(&'static str, Val)],
    conflict_event: Option<(&hegel::TestCase, &str)>,
) -> Tree {
    let mut tree = tree.clone();
    for (path, value) in edits {
        let file = dir.join(path);
        match value {
            Some(text) => {
                std::fs::create_dir_all(file.parent().unwrap()).unwrap();
                std::fs::write(&file, text).unwrap();
            }
            None => match std::fs::remove_file(&file) {
                Ok(()) => {}
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                Err(err) => panic!("{err}"),
            },
        }
        if let Some((tc, event)) = conflict_event
            && get(&tree, path).value().is_none()
        {
            tc.event(event);
        }
        set(&mut tree, path, Term::resolved(*value));
    }
    tree
}

/// Checks that the files under `paths` in `dir` match `tree`: resolved files
/// have exact bytes, markerless conflicts match their materialized bytes, and
/// marked conflicts contain jj's `<<<<<<<` conflict markers.
pub fn check_files(
    dir: &Path,
    tree: &Tree,
    paths: &[&'static str],
    what: &str,
) {
    for &path in paths {
        let term = get(tree, path);
        let on_disk = std::fs::read(dir.join(path)).ok();
        match term.value() {
            Some(value) => assert_eq!(
                on_disk.as_deref(),
                value.map(str::as_bytes),
                "{what}: resolved path {path}"
            ),
            None => match term.materialized() {
                Some(value) => assert_eq!(
                    on_disk.as_deref().unwrap_or_default(),
                    value.unwrap_or_default().as_bytes(),
                    "{what}: markerless conflicted path {path}"
                ),
                None => {
                    let bytes = on_disk.unwrap_or_else(|| {
                        panic!("{what}: conflicted path {path} missing on disk")
                    });
                    let text = String::from_utf8_lossy(&bytes);
                    assert!(
                        text.contains("<<<<<<<"),
                        "{what}: expected conflict markers in {path}, got {text:?}"
                    );
                }
            },
        }
    }
}

/// Lists every path in `paths` whose [`Term`] differs between `from` and `to`,
/// sorted.
pub fn changed_paths(
    paths: &[&'static str],
    from: &Tree,
    to: &Tree,
) -> Vec<String> {
    let mut expected: Vec<String> = paths
        .iter()
        .copied()
        .filter(|path| get(from, path) != get(to, path))
        .map(str::to_owned)
        .collect();
    expected.sort_unstable();
    expected
}

/// `Term`, a path's value as merge terms, as `jj_lib::merge::Merge` holds it:
/// the added values, then the removed ones, interleaved.
pub fn as_merge(term: &Term) -> jj_lib::merge::Merge<Val> {
    let mut adds = Vec::new();
    let mut removes = Vec::new();
    for (value, count) in &term.0 {
        let side = if *count > 0 { &mut adds } else { &mut removes };
        side.extend(std::iter::repeat_n(*value, count.unsigned_abs() as usize));
    }
    assert_eq!(adds.len(), removes.len() + 1, "{term:?}");
    let mut values = vec![adds[0]];
    for (remove, add) in removes.into_iter().zip(&adds[1..]) {
        values.extend([remove, *add]);
    }
    jj_lib::merge::Merge::from_vec(values)
}

/// Asserts that `model` matches `jj` under `resolve_trivial(SameChange::Accept)`.
pub fn assert_matches_jj(
    model: &Term,
    jj: &jj_lib::merge::Merge<Val>,
    context: &str,
) {
    match jj.resolve_trivial(jj_lib::merge::SameChange::Accept) {
        Some(value) => {
            assert_eq!(model.value(), Some(*value), "{context}");
        }
        None => {
            let mut counts: BTreeMap<Val, i32> = BTreeMap::new();
            for value in jj.adds() {
                *counts.entry(*value).or_default() += 1;
            }
            for value in jj.removes() {
                *counts.entry(*value).or_default() -= 1;
            }
            counts.retain(|_, count| *count != 0);
            assert_eq!(model, &Term(counts), "{context}");
        }
    }
}

#[cfg(test)]
mod tests {
    use hegel::{TestCase, generators as gs};
    use jj_lib::merge::Merge;

    use super::*;

    const VALS: [Val; 6] = [
        None,
        Some("main\n"),
        Some("a\n"),
        Some("b\n"),
        Some("c\n"),
        Some("d\n"),
    ];
    const PATHS: [&str; 3] = ["auth.rs", "ui.rs", "readme.md"];

    fn jj_merge_parents(base: &Term, parents: &[&Term]) -> Merge<Val> {
        let mut parts = vec![as_merge(base)];
        for parent in parents {
            parts.extend([as_merge(base), as_merge(parent)]);
        }
        Merge::from_vec(parts).flatten()
    }

    #[hegel::composite]
    fn leaf_term(tc: &TestCase) -> Term {
        Term::resolved(tc.draw(gs::sampled_from(VALS.to_vec())))
    }

    #[hegel::composite]
    fn arbitrary_term(tc: &TestCase) -> Term {
        if tc.draw(gs::booleans()) {
            return tc.draw(leaf_term());
        }
        let base = tc.draw(leaf_term());
        let sides: Vec<Term> =
            tc.draw(gs::vecs(leaf_term()).min_size(2).max_size(4));
        let refs: Vec<&Term> = sides.iter().collect();
        Term::merge_parents(&base, &refs)
    }

    #[hegel::composite]
    fn resolved_tree(tc: &TestCase) -> Tree {
        let mut tree = Tree::new();
        for path in PATHS {
            let val = tc.draw(gs::sampled_from(VALS.to_vec()));
            set(&mut tree, path, Term::resolved(val));
        }
        tree
    }

    /// N-way `Term::merge_parents` matches `jj_lib::merge::Merge` with
    /// `resolve_trivial(SameChange::Accept)` across 0..=5 parents (clean
    /// or already conflicted), is invariant under parent permutation,
    /// and ignores redundant 0-commit parents equal to `base`.
    #[hegel::test(test_cases = 300)]
    fn n_way_merge_parents_matches_jjs_trivial_merge(tc: TestCase) {
        let base = tc.draw(arbitrary_term());
        let parents: Vec<Term> =
            tc.draw(gs::vecs(arbitrary_term()).max_size(5));
        let refs: Vec<&Term> = parents.iter().collect();
        let model = Term::merge_parents(&base, &refs);
        let jj = jj_merge_parents(&base, &refs);
        assert_matches_jj(
            &model,
            &jj,
            &format!("base={base:?}, parents={parents:?}"),
        );

        // Parent order does not affect the merged term.
        let mut reversed = refs.clone();
        reversed.reverse();
        assert_eq!(Term::merge_parents(&base, &reversed), model);

        // Adding a redundant parent equal to `base` changes nothing.
        let mut with_base = refs;
        with_base.push(&base);
        assert_eq!(Term::merge_parents(&base, &with_base), model);
    }

    /// Per-path megamerge pruning preserves clean updates and valid
    /// conflict resolutions while eliminating phantom conflicts and
    /// nested conflicts-of-conflicts across arbitrary N-way parent sets.
    #[hegel::test(test_cases = 300)]
    fn per_path_megamerge_pruning_satisfies_invariants(tc: TestCase) {
        let main = tc.draw(resolved_tree());
        let old_parents: Vec<Tree> =
            tc.draw(gs::vecs(resolved_tree()).max_size(4));
        let mut new_parents = Vec::new();
        for parent in &old_parents {
            // Keep, mutate one path, or exclude each prior parent.
            match tc.draw(gs::integers::<u8>().max_value(2)) {
                0 => new_parents.push(parent.clone()),
                1 => {
                    let mut edited = parent.clone();
                    let path = tc.draw(gs::sampled_from(PATHS.to_vec()));
                    let val = tc.draw(gs::sampled_from(VALS.to_vec()));
                    set(&mut edited, path, Term::resolved(val));
                    new_parents.push(edited);
                }
                _ => {}
            }
        }
        if tc.draw(gs::booleans()) {
            new_parents.push(tc.draw(resolved_tree()));
        }

        let old_refs: Vec<&Tree> = old_parents.iter().collect();
        let new_refs: Vec<&Tree> = new_parents.iter().collect();
        let old_base = merge_trees(&main, &old_refs);
        let new_base = merge_trees(&main, &new_refs);

        let mut old_m = old_base.clone();
        for path in PATHS {
            let base_term = get(&old_base, path);
            if base_term.value().is_none() && tc.draw(gs::booleans()) {
                let res = tc.draw(gs::sampled_from(vec![
                    None,
                    Some("res-1\n"),
                    Some("res-2\n"),
                ]));
                set(&mut old_m, path, Term::resolved(res));
            }
        }

        // Unmodified M always tracks `new_base` exactly.
        assert_eq!(
            recompute_megamerge_tree_model(&old_base, &new_base, &old_base),
            new_base
        );

        let m_prime =
            recompute_megamerge_tree_model(&old_base, &new_base, &old_m);

        // Consecutive refresh with unchanged parents is strictly idempotent.
        assert_eq!(
            recompute_megamerge_tree_model(&new_base, &new_base, &m_prime),
            m_prime
        );

        for path in PATHS {
            let ob = get(&old_base, path);
            let nb = get(&new_base, path);
            let om = get(&old_m, path);
            let mp = get(&m_prime, path);

            if ob.value().is_none() && nb.value().is_some() {
                assert_eq!(mp, nb, "clean new_base must snap on {path}");
            }
            if nb.value().is_none() {
                assert!(
                    mp.value().is_some() || mp == nb,
                    "conflicted new_base on {path} must either stay resolved or snap cleanly to new_base, got {mp:?}"
                );
            }
            if ob.value().is_none() && om.value().is_some() && nb == ob {
                assert_eq!(
                    mp, om,
                    "prior resolution on {path} must survive unrelated parent updates"
                );
            }
            if mp.value().is_none() {
                let parent_terms: Vec<Term> =
                    new_parents.iter().map(|p| get(p, path)).collect();
                let parent_refs: Vec<&Term> = parent_terms.iter().collect();
                let jj = jj_merge_parents(&get(&main, path), &parent_refs);
                assert_matches_jj(&mp, &jj, path);
            }
        }
    }

    /// Exhaustive 0..=3 parent merge check against jj's `resolve_trivial`.
    #[test]
    fn exhaustive_up_to_three_parents_matches_jjs_trivial_merge() {
        let leaves: Vec<Term> = [None, Some("0"), Some("a"), Some("b")]
            .into_iter()
            .map(Term::resolved)
            .collect();
        for base in &leaves {
            assert_matches_jj(
                &Term::merge_parents(base, &[]),
                &jj_merge_parents(base, &[]),
                "0 parents",
            );
            for p1 in &leaves {
                assert_matches_jj(
                    &Term::merge_parents(base, &[p1]),
                    &jj_merge_parents(base, &[p1]),
                    "1 parent",
                );
                for p2 in &leaves {
                    assert_matches_jj(
                        &Term::merge_parents(base, &[p1, p2]),
                        &jj_merge_parents(base, &[p1, p2]),
                        "2 parents",
                    );
                    for p3 in &leaves {
                        let parents = [p1, p2, p3];
                        assert_matches_jj(
                            &Term::merge_parents(base, &parents),
                            &jj_merge_parents(base, &parents),
                            "3 parents",
                        );
                    }
                }
            }
        }
    }

    /// ADR 0078 §3's 3-run `[A, B, C]` exclude-`A` counterexample:
    /// whole-tree 3-way rebase creates a phantom conflict leaking `A`
    /// when `auth.rs` (`A × B`) was resolved in `M` and `A` is excluded
    /// while `ui.rs` (`B × C`) remains in `M`; per-path pruning snaps
    /// `auth.rs` cleanly to `B`, preserves any resolution on `ui.rs`,
    /// and likewise prunes `A` cleanly when all three runs conflicted
    /// on the same file.
    #[test]
    fn excluding_a_run_from_three_run_megamerge_prunes_phantom_conflicts() {
        let tree_of = |entries: &[(&'static str, &'static str)]| {
            let mut t = Tree::new();
            for (path, val) in entries {
                set(&mut t, path, Term::resolved(Some(val)));
            }
            t
        };

        let main = tree_of(&[
            ("auth.rs", "main\n"),
            ("ui.rs", "main\n"),
            ("readme.md", "main\n"),
        ]);
        let run_a = tree_of(&[
            ("auth.rs", "run-a\n"),
            ("ui.rs", "main\n"),
            ("readme.md", "main\n"),
        ]);
        let run_b = tree_of(&[
            ("auth.rs", "run-b\n"),
            ("ui.rs", "run-b\n"),
            ("readme.md", "main\n"),
        ]);
        let run_c = tree_of(&[
            ("auth.rs", "main\n"),
            ("ui.rs", "run-c\n"),
            ("readme.md", "main\n"),
        ]);

        let old_base = merge_trees(&main, &[&run_a, &run_b, &run_c]);
        assert_eq!(conflicts(&old_base), vec!["auth.rs", "ui.rs"]);

        // Person resolves `auth.rs` (`A × B`) and `ui.rs` (`B × C`) in M.
        let mut old_m = old_base.clone();
        set(&mut old_m, "auth.rs", Term::resolved(Some("a+b\n")));
        set(&mut old_m, "ui.rs", Term::resolved(Some("b+c\n")));

        // Exclude run A: P_new = [B, C].
        let new_base = merge_trees(&main, &[&run_b, &run_c]);
        assert_eq!(get(&new_base, "auth.rs"), Term::resolved(Some("run-b\n")));
        assert_eq!(conflicts(&new_base), vec!["ui.rs"]);

        // Naive whole-tree 3-way rebase leaks `run-a\n` as a phantom conflict!
        let naive = rebase_tree(&new_base, &old_base, &old_m);
        assert_eq!(
            conflicts(&naive),
            vec!["auth.rs"],
            "naive whole-tree rebase creates a phantom conflict on auth.rs"
        );
        assert!(
            get(&naive, "auth.rs").0.contains_key(&Some("run-a\n")),
            "naive rebase leaks excluded run A into auth.rs"
        );

        // Per-path pruning snaps `auth.rs` cleanly to `run-b\n` while
        // keeping the still-valid `B × C` resolution on `ui.rs`!
        let pruned =
            recompute_megamerge_tree_model(&old_base, &new_base, &old_m);
        assert!(conflicts(&pruned).is_empty());
        assert_eq!(get(&pruned, "auth.rs"), Term::resolved(Some("run-b\n")));
        assert_eq!(get(&pruned, "ui.rs"), Term::resolved(Some("b+c\n")));
        assert_eq!(get(&pruned, "readme.md"), Term::resolved(Some("main\n")));

        // Same-file 3-way conflict (`A × B × C` all editing `auth.rs`),
        // resolved to `a+b+c\n`, then `A` excluded: `new_base["auth.rs"]`
        // is `B × C` (still conflicted), and pruning snaps cleanly to
        // `B × C` with zero trace of `A` or `a+b+c\n`.
        let mut run_c_all = run_c;
        set(&mut run_c_all, "auth.rs", Term::resolved(Some("run-c\n")));
        let old_base_3 = merge_trees(&main, &[&run_a, &run_b, &run_c_all]);
        let mut old_m_3 = old_base_3.clone();
        set(&mut old_m_3, "auth.rs", Term::resolved(Some("a+b+c\n")));
        let new_base_3 = merge_trees(&main, &[&run_b, &run_c_all]);
        let pruned_3 =
            recompute_megamerge_tree_model(&old_base_3, &new_base_3, &old_m_3);
        assert_eq!(
            get(&pruned_3, "auth.rs"),
            get(&new_base_3, "auth.rs"),
            "3-way resolution must snap cleanly to B × C when A leaves"
        );
        assert!(!get(&pruned_3, "auth.rs").0.contains_key(&Some("run-a\n")));
        assert!(!get(&pruned_3, "auth.rs").0.contains_key(&Some("a+b+c\n")));
    }
}
