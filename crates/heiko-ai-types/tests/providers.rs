//! The shipped table of providers that take a key (ADR 0098).

use std::collections::HashSet;

use heiko_ai_types::{
    providers::{self, Tier, providers, seller},
    request::ReasoningEffort,
};

#[test]
fn every_provider_can_be_offered_and_used() {
    let mut ids = HashSet::new();
    assert!(providers().len() >= 40);
    for provider in providers() {
        let name = &provider.name;
        assert!(ids.insert(&provider.id), "{name} is there twice");
        assert!(provider.id.bytes().all(|b| b.is_ascii_lowercase()
            || b.is_ascii_digit()
            || b == b'-'));
        assert!(provider.url.starts_with("https://"), "{name}");
        assert!(!provider.url.ends_with('/'), "{name}");
        assert!(!provider.env.is_empty(), "{name}");
        // Every blank of the address is asked for, and nothing else is.
        let mut url = provider.url.clone();
        for field in &provider.fields {
            let blank = format!("${{{}}}", field.name);
            assert!(url.contains(&blank), "{name}");
            url = url.replace(&blank, "x");
        }
        assert!(!url.contains('$'), "{name}: {url}");
        let mut models = HashSet::new();
        for model in &provider.models {
            assert!(models.insert(&model.id), "{name}: {}", model.id);
            assert!(model.context > 0 && model.output > 0);
            let full = format!("{}:{}", provider.id, model.id);
            assert_eq!(seller(&full), provider.id);
            assert_eq!(
                providers::split(&full),
                Some((provider.id.as_str(), model.id.as_str()))
            );
        }
        for tier in [Tier::Fast, Tier::Balanced, Tier::Deep] {
            let of = provider.models.iter().filter(|m| m.tier == Some(tier));
            assert!(of.count() <= 1, "{name} has two models for {tier:?}");
        }
        assert!(
            provider.models.iter().any(|m| m.tier.is_some()),
            "{name} has no model to start with"
        );
    }
}

#[test]
fn a_model_is_known_by_who_sells_it() {
    for (model, expected) in [
        ("gpt-6.2-sol", "chatgpt"),
        ("gemini-4-neon", "google-plan"),
        ("anthropic/claude-opus-4.6", "openrouter"),
        ("deepseek/deepseek-r1:free", "openrouter"),
        ("anthropic:claude-opus-5-6", "anthropic"),
        ("groq:openai/gpt-oss-20b", "groq"),
        ("ollama:qwen3:8b", "ollama"),
    ] {
        assert_eq!(seller(model), expected, "{model}");
    }
}

#[test]
fn an_effort_a_model_lacks_becomes_the_nearest() {
    let deepseek = providers::provider("deepseek").unwrap();
    let model = &deepseek.models[0];
    use ReasoningEffort::*;
    assert_eq!(model.efforts, [Low, High, Max]);
    for (asked, given) in [
        (None, Low),
        (Low, Low),
        (Medium, Low),
        (High, High),
        (Xhigh, High),
        (Max, Max),
    ] {
        assert_eq!(model.effort(asked), Some(given), "{asked:?}");
    }
}
