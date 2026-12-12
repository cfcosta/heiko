//! The seam table (ADR 0045, step 10): every seam, slot, point and
//! service the kernel has is one a Luau plugin reaches, through a hook
//! the skill teaches, or one left out, with why.

use std::collections::BTreeSet;

use heiko_luau_plugins_host::parity::{self, Luau};
use heiko_ui_plugin::{Seam, UiPlugin, points, services::names, slots};

const SKILL: &str = include_str!("../skill/SKILL.md");

/// Each is reached by a hook the skill names, or left out with a reason.
fn holds(what: &str, luau: Luau) {
    match luau {
        Luau::Hook(field) | Luau::BuiltInHook(field) => assert!(
            SKILL.contains(&format!("`{field}`")),
            "{what}: the skill never names `{field}`"
        ),
        Luau::Derived(fields) => {
            assert!(!fields.is_empty(), "{what}: missing placement source");
            for field in fields {
                assert!(
                    SKILL.contains(&format!("`{field}`")),
                    "{what}: the skill never names `{field}`"
                );
            }
        }
        Luau::Excluded(why) => {
            assert!(!why.trim().is_empty(), "{what}: left out with no reason")
        }
    }
}

#[test]
fn every_seam_is_a_hook_the_plugin_declares_or_left_out() {
    let declared = heiko_luau_plugins::ui::LuauPluginsUi.declaration().reach;
    for seam in Seam::ALL {
        let luau = parity::seam(seam);
        holds(seam.label(), luau);
        if let Luau::Hook(_) = luau {
            assert!(
                declared.seams.contains(&seam),
                "{}: Luau has it, heiko-luau-plugins never declares it",
                seam.label()
            );
        }
    }
}

#[test]
fn every_slot_is_filled_from_luau_or_left_out() {
    let fills = heiko_luau_plugins::ui::LuauPluginsUi
        .declaration()
        .reach
        .fills;
    for slot in slots::ALL {
        let luau = parity::slot(slot)
            .unwrap_or_else(|| panic!("{slot}: not in Luau's table"));
        holds(slot, luau);
        if let Luau::Hook(_) = luau {
            assert!(fills.iter().any(|f| f == slot), "{slot}: not declared");
        }
    }
}

#[test]
fn every_point_is_drawn_from_luau_or_left_out() {
    for point in points::ALL {
        let luau = parity::point(point)
            .unwrap_or_else(|| panic!("{point}: not in Luau's table"));
        holds(point, luau);
    }
}

#[test]
fn legacy_point_reach_matches_the_live_luau_provider_set() {
    let registry = heiko_plugins::plugins();
    let live = points::ALL
        .iter()
        .copied()
        .filter(|name| {
            registry
                .plugins_for_point(name)
                .any(|(_, provider)| provider.name() == "heiko-luau-plugins")
        })
        .collect::<BTreeSet<_>>();
    let described = points::ALL
        .iter()
        .copied()
        .filter(|name| {
            matches!(
                parity::point(name),
                Some(Luau::Hook(_) | Luau::Derived(_) | Luau::BuiltInHook(_))
            )
        })
        .collect::<BTreeSet<_>>();
    let missing = live.difference(&described).copied().collect::<Vec<_>>();
    let unregistered = described.difference(&live).copied().collect::<Vec<_>>();
    assert_eq!(
        live, described,
        "live Luau points missing from parity {missing:?}, unregistered points described as reachable {unregistered:?}"
    );
    assert_eq!(
        parity::point(points::MODELS.name),
        Some(Luau::Derived(&["models"]))
    );
    assert_eq!(
        parity::point(points::SETUP.name),
        Some(Luau::BuiltInHook("setup"))
    );
    assert_eq!(
        parity::point(points::SIDEBAR_PROJECT.name),
        Some(Luau::Derived(&["project_nav"]))
    );
    assert_eq!(
        parity::point(points::PROJECT_MENU.name),
        Some(Luau::Derived(&["project_menu", "menu"]))
    );
    for point in [points::EVERYWHERE.name, points::CHANGES.name] {
        assert!(
            matches!(parity::point(point), Some(Luau::Excluded(_))),
            "{point}"
        );
    }
}

#[test]
fn client_point_inventory_accounts_for_live_providers_and_empty_points() {
    use heiko_ui_plugin::point_inventory;

    let registry = heiko_plugins::plugins();
    let unpopulated = point_inventory::unpopulated().collect::<BTreeSet<_>>();
    for name in points::ALL {
        let providers = registry
            .plugins_for_point(name)
            .map(|(_, plugin)| plugin.name())
            .collect::<BTreeSet<_>>();
        assert_eq!(
            point_inventory::has_luau_adapter(name),
            Some(providers.contains("heiko-luau-plugins")),
            "{name}: Luau compatibility registration changed"
        );
        assert_eq!(
            providers.is_empty(),
            unpopulated.contains(name),
            "{name}: built-in provider set {providers:?}"
        );
    }
}

/// The host's services and every one a plugin provides or is given.
#[test]
fn every_service_is_given_to_luau_or_left_out() {
    let registry = heiko_plugins::plugins();
    let mut services: BTreeSet<String> =
        names::ALL.iter().map(|name| (*name).to_owned()).collect();
    for plugin in registry.plugins() {
        let reach = &plugin.declaration().reach;
        services.extend(reach.services.iter().cloned());
        services.extend(reach.provides.iter().cloned());
    }
    for service in &services {
        let luau = parity::service(service)
            .unwrap_or_else(|| panic!("{service}: not in Luau's table"));
        holds(service, luau);
    }
}
