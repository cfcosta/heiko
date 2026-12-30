//! Shared toolkit-free view DTOs used by both `heiko-ui-state` and plugin
//! [`crate::client_surface::ClientSurface`] implementations.

use std::{collections::BTreeMap, sync::Arc};

pub use heiko_ui_data::view::ToolState;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    CallData,
    Dropped,
    OutputCut,
    OwnerId,
    agents::AgentId,
    summarize_args,
};

mod cbor_arc {
    use std::sync::Arc;

    use minicbor::{Decode, Decoder, Encode, Encoder};

    pub fn encode<T: Encode<C>, C, W: minicbor::encode::Write>(
        value: &Arc<T>,
        e: &mut Encoder<W>,
        ctx: &mut C,
    ) -> Result<(), minicbor::encode::Error<W::Error>> {
        T::encode(value.as_ref(), e, ctx)
    }

    pub fn decode<'b, T: Decode<'b, C>, C>(
        d: &mut Decoder<'b>,
        ctx: &mut C,
    ) -> Result<Arc<T>, minicbor::decode::Error> {
        T::decode(d, ctx).map(Arc::new)
    }
}

/// A tool call card in a run transcript.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct ToolCard {
    #[n(0)]
    pub call_id: String,
    #[n(1)]
    pub tool: String,
    /// The argument worth reading at a glance: a path, a command, a
    /// pattern.
    #[n(2)]
    pub summary: String,
    #[n(3)]
    pub state: ToolState,
    /// What the call sent and returned, for the tool's plugin to draw.
    /// Shared: cloning a card, and handing it to plugins, is cheap.
    #[cbor(n(4), with = "cbor_arc")]
    pub data: Arc<CallData>,
    /// What a context rewrite left of the call, when it dropped some.
    #[n(5)]
    pub dropped: Option<Dropped>,
    /// What a plugin cut from the call's result, when it did.
    /// Boxed: most cards have none, and it is the card's largest part.
    #[n(6)]
    pub cut: Option<Box<OutputCut>>,
    /// Characters the call's arguments and result take in the context.
    #[n(7)]
    pub size: usize,
    /// Plugins' anchors on the card, as `(plugin, key)`, in the order
    /// they came: what a plugin draws at the card's points.
    #[n(8)]
    #[serde(default)]
    pub anchors: Vec<(String, String)>,
}

impl ToolCard {
    /// A running call's card, before it reports or finishes.
    pub fn new(
        call_id: impl Into<String>,
        tool: impl Into<String>,
        args: Value,
    ) -> Self {
        let summary = summarize_args(&args);
        Self {
            call_id: call_id.into(),
            tool: tool.into(),
            summary,
            state: ToolState::Running,
            data: Arc::new(CallData {
                args,
                ..CallData::default()
            }),
            dropped: None,
            cut: None,
            size: 0,
            anchors: Vec::new(),
        }
    }

    /// The arguments the model sent.
    pub fn args(&self) -> &Value {
        &self.data.args
    }

    /// The card of a call another call made (a script's), as its step
    /// lists it: drawn as a top-level call of its tool is.
    pub fn inner(call: &crate::step::Call) -> Self {
        use crate::step::Went;
        let state = match &call.went {
            Went::Running => ToolState::Running,
            Went::Done => ToolState::Done { summary: None },
            Went::Failed { error } => ToolState::Failed(error.clone()),
            Went::Stopped => ToolState::Failed("cancelled".into()),
            Went::Refused { by, reason } => ToolState::Blocked {
                plugin: by.clone(),
                reason: reason.clone(),
            },
            Went::Flagged { by } => ToolState::Flagged { plugin: by.clone() },
        };
        Self {
            call_id: call.id.clone(),
            tool: call.tool.clone(),
            summary: call.subject.clone(),
            state,
            data: Arc::new(CallData {
                args: call.args.clone(),
                result: call.result.clone(),
                later: call.later.clone(),
                ..CallData::default()
            }),
            dropped: None,
            cut: None,
            size: 0,
            anchors: Vec::new(),
        }
    }
}

/// Display name and plugin data always travel under the same owner key.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct OwnerInfo {
    #[n(0)]
    pub name: String,
    #[cbor(n(1), with = "cbor_arc")]
    pub data: Arc<crate::luau::catalog::OwnerValues>,
}

impl OwnerInfo {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            data: Arc::default(),
        }
    }
}

/// Every connected host has exactly one personal workspace. Agent names may
/// change, but only their stable IDs address their data.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct OwnerCatalog {
    #[n(0)]
    pub personal: OwnerInfo,
    #[n(1)]
    pub agents: BTreeMap<AgentId, OwnerInfo>,
}

impl OwnerCatalog {
    pub fn new<S: Into<String>>(
        names: impl IntoIterator<Item = (OwnerId, S)>,
    ) -> Self {
        let mut personal = OwnerInfo::new(OwnerId::PERSONAL_LABEL);
        let mut agents = BTreeMap::new();
        for (id, name) in names {
            match id {
                OwnerId::Personal => personal.name = name.into(),
                OwnerId::Agent(agent) => {
                    agents.insert(agent, OwnerInfo::new(name));
                }
            }
        }
        Self { personal, agents }
    }

    pub fn get(&self, id: OwnerId) -> Option<&OwnerInfo> {
        match id {
            OwnerId::Personal => Some(&self.personal),
            OwnerId::Agent(agent) => self.agents.get(&agent),
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = (OwnerId, &OwnerInfo)> {
        std::iter::once((OwnerId::Personal, &self.personal))
            .chain(self.agents.iter().map(|(id, info)| (id.scope(), info)))
    }

    pub fn iter_mut(
        &mut self,
    ) -> impl Iterator<Item = (OwnerId, &mut OwnerInfo)> {
        std::iter::once((OwnerId::Personal, &mut self.personal))
            .chain(self.agents.iter_mut().map(|(id, info)| (id.scope(), info)))
    }

    /// The default workspace owner: the lead agent (`ceo` if present,
    /// otherwise the first registered agent), falling back to `Personal`
    /// only when no agents exist on the host.
    /// The default owner for a workspace: prefers the provisioned `ceo` lead
    /// agent, falling back to `OwnerId::Personal` when no `ceo` lead exists
    /// (e.g., legacy or synthetic test catalogs).
    pub fn default_owner(&self) -> OwnerId {
        self.agents
            .iter()
            .find(|(_, info)| info.name.eq_ignore_ascii_case("ceo"))
            .map(|(id, _)| id.scope())
            .unwrap_or(OwnerId::Personal)
    }

    /// Owners displayed in the Team navigation rail. When a `ceo` lead agent
    /// is present, it replaces the redundant `Personal` entry; otherwise
    /// `Personal` remains listed.
    pub fn team_owners(&self) -> impl Iterator<Item = (OwnerId, &OwnerInfo)> {
        let has_ceo = self
            .agents
            .iter()
            .any(|(_, info)| info.name.eq_ignore_ascii_case("ceo"));
        let show_personal = !has_ceo;
        show_personal
            .then_some((OwnerId::Personal, &self.personal))
            .into_iter()
            .chain(self.agents.iter().map(|(id, info)| (id.scope(), info)))
    }
}

/// The two letters a name's square shows.
pub fn letters_of(name: &str) -> String {
    let mut letters: String = name
        .chars()
        .filter(|c| c.is_alphanumeric())
        .take(2)
        .collect();
    if let Some(first) = letters.get_mut(..1) {
        first.make_ascii_uppercase();
    }
    letters
}

#[cfg(test)]
mod owner_tests {
    use super::*;

    #[test]
    fn one_personal_workspace_and_one_record_per_agent_survive_both_transports()
    {
        let agent = AgentId::allocate();
        let mut owners = OwnerCatalog::new([
            (agent.scope(), "triage"),
            (agent.scope(), "review"),
        ]);
        Arc::make_mut(&mut owners.personal.data)
            .0
            .insert("tracker".into(), serde_json::json!({"title":"private"}));
        assert!(Arc::ptr_eq(
            &owners.personal.data,
            &owners.clone().personal.data
        ));
        let json = serde_json::to_value(&owners).unwrap();
        let wire = minicbor::to_vec(&owners).unwrap();
        for decoded in [
            serde_json::from_value::<OwnerCatalog>(json.clone()).unwrap(),
            minicbor::decode(&wire).unwrap(),
        ] {
            assert!(
                decoded
                    .iter()
                    .map(|(id, _)| id)
                    .eq([OwnerId::Personal, agent.scope()])
            );
            let peer = decoded.get(agent.scope()).unwrap();
            assert_eq!(peer.name, "review");
            assert!(peer.data.0.is_empty());
            assert_eq!(
                decoded.get(OwnerId::Personal).unwrap().data.0["tracker"]["title"],
                "private"
            );
        }

        let mut missing = json.clone();
        missing.as_object_mut().unwrap().remove("personal");
        assert!(serde_json::from_value::<OwnerCatalog>(missing).is_err());
        let mut invalid = json;
        invalid["agents"]["personal"] = invalid["personal"].clone();
        assert!(serde_json::from_value::<OwnerCatalog>(invalid).is_err());
    }

    #[test]
    fn default_owner_and_team_rail_prefer_ceo_and_hide_personal_when_agents_exist()
     {
        let empty = OwnerCatalog::new([(OwnerId::Personal, "Personal")]);
        assert_eq!(empty.default_owner(), OwnerId::Personal);
        assert!(
            empty
                .team_owners()
                .map(|(id, _)| id)
                .eq([OwnerId::Personal])
        );

        let billing = AgentId::allocate();
        let ceo = AgentId::allocate();
        let team = OwnerCatalog::new([
            (OwnerId::Personal, "Personal"),
            (billing.scope(), "billing"),
            (ceo.scope(), "ceo"),
        ]);
        assert_eq!(team.default_owner(), ceo.scope());
        assert!(
            team.team_owners().all(|(id, _)| id != OwnerId::Personal),
            "Personal must not appear in Team rail when agents exist"
        );
        assert_eq!(team.team_owners().count(), 2);
        // Persisted Personal data remains readable via get().
        assert!(team.get(OwnerId::Personal).is_some());
    }
}
