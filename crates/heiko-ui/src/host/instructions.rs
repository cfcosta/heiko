//! Context strings attached by host plugins before a run's first message.
//!
//! Repository `AGENTS.md` instruction loading moved to the built-in Luau
//! plugin `plugins/heiko-agents-file` (ADR 0070).

use super::*;

/// Puts what plugins add before a run's first message
/// (`Prompt::context`) there as it starts, in the registry's order.
pub(super) struct PluginContext(pub(super) Vec<String>);

#[async_trait]
impl Plugin for PluginContext {
    fn name(&self) -> &str {
        "heiko-plugin-context"
    }

    async fn start(
        &self,
        plan: &mut RunPlan,
        _ctx: &PluginCtx,
    ) -> Result<Box<dyn PluginRun>, PluginError> {
        plan.context.extend(self.0.iter().cloned());
        Ok(Box::new(Quiet))
    }
}

/// Appends host-level system instructions (such as mounted repository
/// layout under ADR 0076) without polluting user messages.
pub(super) struct ExtraInstructions(pub(super) String);

#[async_trait]
impl Plugin for ExtraInstructions {
    fn name(&self) -> &str {
        "heiko-extra-instructions"
    }

    async fn start(
        &self,
        plan: &mut RunPlan,
        _ctx: &PluginCtx,
    ) -> Result<Box<dyn PluginRun>, PluginError> {
        let instructions = plan.instructions.get_or_insert_with(String::new);
        if !instructions.is_empty() {
            instructions.push_str("\n\n");
        }
        instructions.push_str(&self.0);
        Ok(Box::new(Quiet))
    }
}

/// A plugin run that does nothing after its start.
struct Quiet;

impl PluginRun for Quiet {}
