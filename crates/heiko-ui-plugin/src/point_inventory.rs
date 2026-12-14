//! Author inventory for existing registration points and their client placement.

use std::{any::type_name, fmt::Write};

use heiko_ui_client::points::{Placement, Point as ClientPoint};

use crate::{manifest::Point, points::*};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Cardinality {
    All,
    First,
    ReplaceWithAll,
    Catalog,
}

impl Cardinality {
    fn name(self) -> &'static str {
        match self {
            Self::All => "ordered",
            Self::First => "first",
            Self::ReplaceWithAll => "replace_with_all",
            Self::Catalog => "catalog",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::All => "ordered contributions",
            Self::First => "first available",
            Self::ReplaceWithAll => "ordered contributions replace the default",
            Self::Catalog => "catalog inputs",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reach {
    Compat,
    Client(ClientPoint),
    Native,
    HostProjection,
    EmptyReader,
    Unmounted,
}

impl Reach {
    fn label(self) -> &'static str {
        match self {
            Self::Compat => "compatibility adapter",
            Self::Client(ClientPoint::RunStatus) => {
                "compatibility adapter and client run_status"
            }
            Self::Client(ClientPoint::Composer) => {
                "compatibility adapter and client composer"
            }
            Self::Client(_) => {
                unreachable!("client-only points have separate names")
            }
            Self::Native => "native contribution only",
            Self::HostProjection => "host or catalog input",
            Self::EmptyReader => "native reader with no built-in provider",
            Self::Unmounted => "declared with no mounted reader",
        }
    }
}

#[derive(Clone, Copy)]
struct Entry {
    name: &'static str,
    types: fn() -> (&'static str, &'static str),
    use_at: &'static str,
    cardinality: Cardinality,
    reach: Reach,
}

const fn entry<Cx: 'static, Out: 'static>(
    point: Point<Cx, Out>,
    use_at: &'static str,
    cardinality: Cardinality,
    reach: Reach,
) -> Entry {
    Entry {
        name: point.name,
        types: || (short_type::<Cx>(), short_type::<Out>()),
        use_at,
        cardinality,
        reach,
    }
}

fn short_type<T: 'static>() -> &'static str {
    type_name::<T>()
        .rsplit("::")
        .next()
        .expect("a named point type")
}

use Cardinality::{All as Ordered, Catalog, First, ReplaceWithAll};
use Reach::{Client, Compat, EmptyReader, HostProjection, Native, Unmounted};

const LEGACY: &[Entry] = &[
    entry(
        CARD,
        "Tool card body selected by the run renderer",
        First,
        Compat,
    ),
    entry(
        CARD_STAT,
        "Comparison statistic selected from the newest matching card",
        First,
        HostProjection,
    ),
    entry(
        CHANGES,
        "Landing preview and transcript card for the active VCS",
        First,
        Unmounted,
    ),
    entry(
        REPO_KIND,
        "Repository kinds indexed for navigation and host jobs",
        Catalog,
        HostProjection,
    ),
    entry(
        KIND_ROW_END,
        "End of a repository kind row",
        Ordered,
        Compat,
    ),
    entry(
        KIND_ROW_LINE,
        "Detail of a repository kind row",
        Ordered,
        Compat,
    ),
    entry(
        WAITING,
        "Host notices derived from waiting items",
        Catalog,
        HostProjection,
    ),
    entry(TRANSCRIPT, "Run transcript anchor", Ordered, Compat),
    entry(
        REWRITE,
        "Context rewrite in a run transcript",
        Ordered,
        Compat,
    ),
    entry(CONTEXT, "Reserved context meter detail", Ordered, Unmounted),
    entry(CARD_BADGE, "Tool card title", Ordered, Compat),
    entry(CARD_BODY, "Below a tool card", Ordered, Compat),
    entry(RUN_DOING, "Current run activity label", First, Compat),
    entry(RUN_BANNER, "Above the run transcript", Ordered, Compat),
    entry(INSPECTOR, "Run inspector sections", Ordered, Compat),
    entry(
        STATUS,
        "Run plugin status rows",
        Ordered,
        Client(ClientPoint::RunStatus),
    ),
    entry(PLAN, "Plan fields", Ordered, Compat),
    entry(
        CONTEXT_TRIGGER,
        "Reserved context meter threshold",
        First,
        Unmounted,
    ),
    entry(RUN_ROW, "Run row line and small print", Ordered, Compat),
    entry(
        ASKS,
        "Waiting question and notification text",
        First,
        HostProjection,
    ),
    entry(
        USER_MESSAGE,
        "User transcript message when any adapter supplies a replacement",
        ReplaceWithAll,
        Compat,
    ),
    entry(SIDEBAR, "Application navigation entries", Ordered, Compat),
    entry(
        EVERYWHERE,
        "Application navigation entries after History",
        Ordered,
        Native,
    ),
    entry(
        SIDEBAR_PROJECT,
        "Project navigation and matching search hits",
        Ordered,
        Compat,
    ),
    entry(
        INBOX,
        "Project Inbox items and their actions",
        Ordered,
        Compat,
    ),
    entry(MODELS, "Models screen sections", Ordered, Compat),
    entry(
        SEARCH,
        "Search palette results following issue matches",
        Ordered,
        EmptyReader,
    ),
    entry(PLAN_STEPS, "Plan screen step sections", Ordered, Compat),
    entry(
        PICKER_AUTO,
        "Automatic model picker explanation",
        First,
        Compat,
    ),
    entry(
        COMPOSER,
        "Run composer when any adapter supplies a replacement",
        ReplaceWithAll,
        Client(ClientPoint::Composer),
    ),
    entry(
        COMPOSER_BAND,
        "Between the transcript and composer",
        Ordered,
        Compat,
    ),
    entry(COMPOSER_ANSWER, "Run composer reply handler", First, Compat),
    entry(
        COMPOSER_HINT,
        "Project composer prompt and Tab suggestion",
        First,
        Compat,
    ),
    entry(
        ISSUES,
        "Project issue books and their actions",
        Ordered,
        Compat,
    ),
    entry(
        PROJECT_MENU,
        "Project navigation menu entries",
        Ordered,
        Compat,
    ),
    entry(
        PROJECT_ACTIONS,
        "Reserved repository header actions",
        Ordered,
        Unmounted,
    ),
    entry(
        ACTIVITY,
        "Reserved desktop status bar items",
        Ordered,
        Unmounted,
    ),
    entry(
        SETUP,
        "Desktop setup steps grouped by setup position, built-in Luau only",
        Ordered,
        Compat,
    ),
    entry(PANE, "Run transcript panes", Ordered, Compat),
];

const CLIENT: &[(ClientPoint, &str)] = &[
    (ClientPoint::RunStatus, "run_status"),
    (ClientPoint::ProjectPage, "project_page"),
    (ClientPoint::Composer, "composer"),
    (ClientPoint::Root, "root"),
];

const CALLBACKS: &[(&str, &str)] = &[
    (
        "Pages",
        "Owned page, title and named actions registered by the provider.",
    ),
    (
        "Settings",
        "Provider-owned settings panes on the Plugins screen and in the run inspector.",
    ),
    (
        "Commands",
        "Declared slash commands and their dispatch handlers.",
    ),
    (
        "Listed commands",
        "Commands generated from plugin data for the current context.",
    ),
    (
        "Status",
        "The independent app status callback and app data registration. Run plugin rows are also accounted for under the legacy run status point.",
    ),
    (
        "Keys",
        "Declared and data-dependent bindings dispatched to their registered owner.",
    ),
];

/// Generated author reference, including non-point registration paths.
pub fn markdown() -> String {
    let mut out = String::from(concat!(
        "# Client extension point inventory\n\n",
        "Run `cargo run -q -p heiko-ui-plugin --example client-point-inventory` to regenerate this reference. ",
        "Pass `-- --luau` to generate the corresponding Luau metadata types.\n\n",
        "Legacy contributions retain their registered provider as action owner. ",
        "Rune orders collected contributions by declared order, registry order and declaration order within a provider. ",
        "A reserved point has no mounted placement.\n\n",
        "| Legacy point | Rust context | Rust output | Cardinality | Placement | Reach |\n",
        "| --- | --- | --- | --- | --- | --- |\n",
    ));
    for row in LEGACY {
        let (context, output) = (row.types)();
        writeln!(
            out,
            "| `{}` | `{context}` | `{output}` | {} | {} | {} |",
            row.name,
            row.cardinality.label(),
            row.use_at,
            row.reach.label()
        )
        .unwrap();
    }

    out.push_str(concat!(
        "\n## Client descriptors\n\n",
        "Client actions retain the package and contribution ID of the mounted owner. ",
        "Additive contributions follow installed package order. ",
        "For a single contribution, selection follows the explicit override, selected package and bundled default. ",
        "The client composer descriptor has its own native composer mount and selection rules.\n\n",
        "| Name | Context | Output | Cardinality | Parent events | Mapping |\n",
        "| --- | --- | --- | --- | --- | --- |\n",
    ));
    for &(point, name) in CLIENT {
        let descriptor = point.descriptor();
        let parent_events = descriptor
            .parent_events
            .iter()
            .map(|event| format!("{event:?}"))
            .collect::<Vec<_>>()
            .join(", ");
        let mapping = match point {
            ClientPoint::RunStatus => STATUS.name,
            ClientPoint::Composer => COMPOSER.name,
            ClientPoint::ProjectPage | ClientPoint::Root => "Client-only",
        };
        let cardinality = match descriptor.placement {
            Placement::Additive => "additive",
            Placement::Single => "single",
        };
        writeln!(
            out,
            "| `{name}` | `{:?}` | `{:?}` | {cardinality} | {parent_events} | {mapping} |",
            descriptor.props, descriptor.output,
        ).unwrap();
    }

    out.push_str("\n## Registration paths outside the legacy point list\n\n");
    for &(name, description) in CALLBACKS {
        writeln!(out, "- **{name}**. {description}").unwrap();
    }
    out
}

/// Static Luau types for the inventory metadata. They don't register contributions.
pub fn luau_types() -> String {
    let mut out =
        String::from("--!strict\nexport type LegacyPointInventory = {\n");
    for row in LEGACY {
        let (context, output) = (row.types)();
        let cardinality = row.cardinality.name();
        let reach = match row.reach {
            Compat => "compatibility",
            Client(_) => "client_descriptor",
            Native => "native_only",
            HostProjection => "host_projection",
            EmptyReader => "empty_reader",
            Unmounted => "unmounted",
        };
        writeln!(out, "    read [{:?}]: {{ read context: {context:?}, read output: {output:?}, read cardinality: {cardinality:?}, read reach: {reach:?} }},", row.name).unwrap();
    }
    out.push_str("}\nreturn {}\n");
    out
}

/// Whether a legacy point has a registered Luau compatibility provider.
pub fn has_luau_adapter(name: &str) -> Option<bool> {
    LEGACY
        .iter()
        .find(|entry| entry.name == name)
        .map(|entry| matches!(entry.reach, Compat | Client(_) | HostProjection))
}

/// Legacy declarations for which the built-in registry has no provider.
pub fn unpopulated() -> impl Iterator<Item = &'static str> {
    LEGACY.iter().filter_map(|entry| {
        matches!(entry.reach, EmptyReader | Unmounted).then_some(entry.name)
    })
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use super::*;

    fn compare<'a>(
        names: impl IntoIterator<Item = &'a str>,
        candidate: impl IntoIterator<Item = (&'a str, (&'a str, &'a str, &'a str))>,
        expected: &BTreeMap<&str, (&str, &str, &str)>,
    ) -> Result<(), String> {
        let mut required = BTreeSet::new();
        for name in names {
            if !required.insert(name) {
                return Err(format!("{name}: duplicate live point"));
            }
        }

        let mut seen = BTreeSet::new();
        for (name, (context, output, cardinality)) in candidate {
            if !seen.insert(name) {
                return Err(format!("{name}: duplicate inventory point"));
            }
            if !required.contains(name) {
                return Err(format!(
                    "{name}: inventory point has no declaration"
                ));
            }
            let Some(&(want_context, want_output, want_cardinality)) =
                expected.get(name)
            else {
                return Err(format!(
                    "{name}: missing from the generated reference"
                ));
            };
            for (field, actual, want) in [
                ("context", context, want_context),
                ("output", output, want_output),
                ("cardinality", cardinality, want_cardinality),
            ] {
                if actual != want {
                    return Err(format!(
                        "{name}: {field} is {actual}, expected {want}"
                    ));
                }
            }
        }
        if let Some(name) = required.difference(&seen).next() {
            return Err(format!("{name}: missing inventory point"));
        }
        if let Some(name) =
            expected.keys().find(|name| !required.contains(*name))
        {
            return Err(format!("{name}: reference point has no declaration"));
        }
        Ok(())
    }

    fn shape(
        entry: &Entry,
    ) -> (&'static str, (&'static str, &'static str, &'static str)) {
        let (context, output) = (entry.types)();
        (entry.name, (context, output, entry.cardinality.label()))
    }

    const REFERENCE: &str =
        include_str!("../../../docs/reference/client-extension-points.md");

    fn reference()
    -> BTreeMap<&'static str, (&'static str, &'static str, &'static str)> {
        REFERENCE
            .lines()
            .filter(|line| line.starts_with("| `heiko."))
            .map(|line| {
                let mut columns = line.split('|').skip(1).map(str::trim);
                let name = columns.next().unwrap().trim_matches('`');
                let context = columns.next().unwrap().trim_matches('`');
                let output = columns.next().unwrap().trim_matches('`');
                (name, (context, output, columns.next().unwrap()))
            })
            .collect()
    }

    #[test]
    fn client_point_inventory_covers_exact_declarations_and_reference() {
        compare(ALL, LEGACY.iter().map(shape), &reference()).unwrap();
        assert_eq!(markdown(), REFERENCE);
        assert_eq!(
            unpopulated().collect::<BTreeSet<_>>(),
            [
                CHANGES.name,
                CONTEXT.name,
                CONTEXT_TRIGGER.name,
                SEARCH.name,
                PROJECT_ACTIONS.name,
                ACTIVITY.name
            ]
            .into()
        );
    }

    #[test]
    fn client_point_inventory_rejects_missing_duplicate_context_and_cardinality()
     {
        let golden = reference();
        let valid = LEGACY.iter().map(shape).collect::<Vec<_>>();
        let missing = valid[1..].iter().copied();
        assert_eq!(
            compare(ALL, missing, &golden),
            Err(format!("{}: missing inventory point", CARD.name))
        );

        let mut duplicated = valid.clone();
        duplicated[1] = duplicated[0];
        assert_eq!(
            compare(ALL, duplicated, &golden),
            Err(format!("{}: duplicate inventory point", CARD.name))
        );

        let mut incorrect_context = valid.clone();
        incorrect_context[0].1.0 = "AtRun";
        assert_eq!(
            compare(ALL, incorrect_context, &golden),
            Err(format!("{}: context is AtRun, expected AtCard", CARD.name))
        );

        let mut incorrect_cardinality = valid;
        incorrect_cardinality[0].1.2 = Ordered.label();
        assert_eq!(
            compare(ALL, incorrect_cardinality, &golden),
            Err(format!(
                "{}: cardinality is ordered contributions, expected first available",
                CARD.name
            ))
        );
    }

    #[test]
    fn client_point_inventory_keeps_ordered_replacement_and_host_types_distinct()
     {
        fn ordered<Cx, Out>(
            point: Point<Cx, Out>,
            expected: Cardinality,
        ) -> Entry {
            let row = LEGACY
                .iter()
                .find(|candidate| candidate.name == point.name)
                .unwrap();
            assert_eq!(
                (row.types)(),
                (short_type::<Cx>(), short_type::<Out>()),
                "{}",
                point.name
            );
            assert_eq!(row.cardinality, expected, "{}", point.name);
            *row
        }

        let band: Point<AtRun, crate::tree::Node> = COMPOSER_BAND;
        assert_eq!(ordered(band, Ordered).reach, Compat);
        let composer: Point<AtRun, crate::tree::Node> = COMPOSER;
        let Reach::Client(point) = ordered(composer, ReplaceWithAll).reach
        else {
            panic!("{}: missing client descriptor", composer.name);
        };
        assert_eq!(point.descriptor().placement, Placement::Single);
        assert_eq!(
            point.descriptor().props,
            heiko_ui_client::points::Props::Composer
        );
        let waiting: Point<AtApp, crate::view::Waiting> = WAITING;
        assert_eq!(ordered(waiting, Catalog).reach, HostProjection);
    }

    #[test]
    fn client_point_inventory_generated_luau_types_check_context_and_cardinality()
     {
        use std::{fs, process::Command};

        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("inventory.luau"), luau_types()).unwrap();
        let source = r#"--!strict
local inventory = require("./inventory")
return function(points: inventory.LegacyPointInventory)
    local ordered: "ordered" = points["heiko.run.composer.band"].cardinality
    local replacement: "replace_with_all" = points["heiko.run.composer"].cardinality
    local host: "host_projection" = points["heiko.app.waiting"].reach
    local context: "AtApp" = points["heiko.app.waiting"].context
    local output: "Waiting" = points["heiko.app.waiting"].output
    return ordered, replacement, host, context, output
end
"#;
        let program = std::env::var_os("HEIKO_LUAU_ANALYZE")
            .unwrap_or_else(|| "luau-analyze".into());
        let analyze = |candidate: &str| {
            fs::write(dir.path().join("fixture.luau"), candidate).unwrap();
            Command::new(&program).arg("--mode=strict").arg("fixture.luau")
                .current_dir(dir.path()).output()
                .expect("luau-analyze from the development shell or HEIKO_LUAU_ANALYZE")
        };
        let good = analyze(source);
        assert!(
            good.status.success(),
            "{}",
            String::from_utf8_lossy(&good.stderr)
        );
        for (actual, invalid) in [
            ("AtApp", "AtRun"),
            ("replace_with_all", "first"),
            ("host_projection", "compatibility"),
        ] {
            let rejected = analyze(&source.replace(actual, invalid));
            let message = String::from_utf8_lossy(&rejected.stderr);
            assert!(
                !rejected.status.success()
                    && message.contains(actual)
                    && message.contains(invalid),
                "{message}"
            );
        }
    }
}
