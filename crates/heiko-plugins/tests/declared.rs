//! What heiko's plugins declare of themselves holds together (ADR 0045):
//! the plugins they come after or before are heiko's, and the registry
//! keeps those orders.

use std::collections::BTreeSet;

#[test]
fn every_plugin_a_declaration_orders_against_is_one_of_heikos() {
    let registry = heiko_plugins::plugins();
    let names: BTreeSet<&str> =
        registry.plugins().map(|plugin| plugin.name()).collect();
    for plugin in registry.plugins() {
        let declaration = plugin.declaration();
        for other in declaration.after.iter().chain(&declaration.before) {
            assert!(
                names.contains(other),
                "{} orders itself against {other}, which heiko does not have",
                plugin.name()
            );
        }
    }
}

#[test]
fn the_registry_keeps_every_declared_order() {
    let registry = heiko_plugins::plugins();
    let order: Vec<&str> =
        registry.plugins().map(|plugin| plugin.name()).collect();
    let place = |name: &str| {
        order
            .iter()
            .position(|was| *was == name)
            .unwrap_or_else(|| panic!("{name} is registered"))
    };
    for plugin in registry.plugins() {
        let declaration = plugin.declaration();
        for first in &declaration.after {
            assert!(place(first) < place(plugin.name()), "{order:?}");
        }
        for then in &declaration.before {
            assert!(place(plugin.name()) < place(then), "{order:?}");
        }
    }
}

// Registering the Claude Code and Antigravity CLI providers put
// `heiko-antigravity` first by name: setup opened on its step, not on
// ChatGPT's sign-in (ADR 0045).
#[test]
fn the_providers_come_in_setup_with_chatgpt_s_sign_in_first() {
    let registry = heiko_plugins::plugins();
    let providers: Vec<&str> = registry
        .plugins()
        .filter(|plugin| {
            plugin
                .declaration()
                .reach
                .fills
                .iter()
                .any(|slot| slot == heiko_ui_plugin::provider::PROVIDER.name())
        })
        .map(|plugin| plugin.name())
        .collect();
    assert_eq!(
        providers,
        [
            heiko_chatgpt::NAME,
            heiko_openrouter::NAME,
            heiko_antigravity::NAME,
            heiko_claude_code::NAME,
            heiko_google::NAME,
        ]
    );
}

#[test]
fn the_kernels_slots_are_ones_a_plugin_declares_it_fills() {
    let registry = heiko_plugins::plugins();
    let filled: BTreeSet<&str> = registry
        .plugins()
        .flat_map(|plugin| plugin.declaration().reach.fills.iter())
        .map(String::as_str)
        .collect();
    // `heiko.loop` has heiko-agent's own loop when nothing fills it.
    let kernel_default = [heiko_ui_plugin::loop_::LOOP.name()];
    for slot in heiko_ui_plugin::slots::ALL
        .into_iter()
        .filter(|slot| !kernel_default.contains(slot))
    {
        assert!(filled.contains(slot), "nobody declares it fills {slot}");
    }
}
