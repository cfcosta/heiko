//! Identity shared by local workspaces, agents, storage and transports.
//! Only stable IDs address durable data. A human-readable name can change.

use serde::{Deserialize, Serialize};

/// A sender assigns one ID to a submission and reuses it on retransmission.
#[derive(
    Clone,
    Copy,
    Debug,
    Eq,
    PartialEq,
    Ord,
    PartialOrd,
    Hash,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[serde(from = "uuid::Uuid", into = "uuid::Uuid")]
#[cbor(transparent)]
pub struct RequestId(#[cbor(n(0), with = "minicbor::bytes")] [u8; 16]);

impl RequestId {
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }

    pub fn fresh() -> Self {
        uuid::Uuid::new_v4().into()
    }
}

impl From<uuid::Uuid> for RequestId {
    fn from(value: uuid::Uuid) -> Self {
        Self(value.into_bytes())
    }
}

impl From<RequestId> for uuid::Uuid {
    fn from(value: RequestId) -> Self {
        Self::from_bytes(value.0)
    }
}

impl std::fmt::Display for RequestId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        uuid::Uuid::from(*self).fmt(f)
    }
}

/// The stable key assigned when a repository enters Heiko's catalog.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Default,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[serde(transparent)]
#[cbor(transparent)]
pub struct RepoId(#[n(0)] pub String);

impl std::fmt::Display for RepoId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// A request keeps the exact permission it started with. Editing another
/// permission does not invalidate it. Removing and regranting it does.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[serde(transparent)]
#[cbor(transparent)]
pub struct RepositoryGrantId(#[n(0)] RequestId);

impl From<RequestId> for RepositoryGrantId {
    fn from(id: RequestId) -> Self {
        Self(id)
    }
}

/// The recipient must return a local id before the host can acknowledge work.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct IssueId(String);

impl TryFrom<String> for IssueId {
    type Error = &'static str;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        if value.trim().is_empty() || value.trim() != value {
            return Err("Tracker did not return an issue id");
        }
        Ok(Self(value))
    }
}

impl IssueId {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl From<IssueId> for String {
    fn from(value: IssueId) -> Self {
        value.0
    }
}

/// Only a checkout requested by the agent's Inbox carries authority
/// from the original assignment. Neither field can outlive the other.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Delegation {
    pub issue: IssueId,
    pub grant: RepositoryGrantId,
}

/// Established before a session takes input and immutable afterwards.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum SessionOrigin {
    Inbox {
        agent: AgentId,
    },
    Checkout {
        agent: AgentId,
        checkout: RepoId,
        delegation: Delegation,
    },
    /// The agent's seat in the chat of an app (ADR 0096).
    App {
        agent: AgentId,
        app: AppId,
    },
}

impl SessionOrigin {
    pub fn owner(&self) -> OwnerId {
        match self {
            Self::Inbox { agent }
            | Self::Checkout { agent, .. }
            | Self::App { agent, .. } => agent.scope(),
        }
    }

    pub fn checkout(&self) -> Option<&RepoId> {
        match self {
            Self::Checkout { checkout, .. } => Some(checkout),
            Self::Inbox { .. } | Self::App { .. } => None,
        }
    }

    /// The seat in an app's chat.
    pub fn app(&self) -> Option<(AgentId, &AppId)> {
        match self {
            Self::App { agent, app } => Some((*agent, app)),
            _ => None,
        }
    }

    /// The agent, when heiko delivers events to this session: its Inbox,
    /// or its seat in the chat of an app.
    pub fn hears(&self) -> Option<AgentId> {
        match self {
            Self::Inbox { agent } | Self::App { agent, .. } => Some(*agent),
            Self::Checkout { .. } => None,
        }
    }

    pub fn inbox(&self) -> Option<AgentId> {
        match self {
            Self::Inbox { agent } => Some(*agent),
            _ => None,
        }
    }

    pub fn delegation(&self) -> Option<&Delegation> {
        match self {
            Self::Checkout { delegation, .. } => Some(delegation),
            _ => None,
        }
    }

    pub fn delegated_checkout(
        &self,
        owner: AgentId,
        issue: &IssueId,
    ) -> Option<(&RepoId, RepositoryGrantId)> {
        match self {
            Self::Checkout {
                agent,
                checkout,
                delegation: work,
            } if *agent == owner && work.issue == *issue => {
                Some((checkout, work.grant))
            }
            _ => None,
        }
    }
}

/// Every session, tracker, file and preference belongs to one registered
/// agent. Labels and checkout paths carry no authority. JSON keys, stored
/// records and phone messages all use the same canonical spelling.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Default,
    Serialize,
    Deserialize,
)]
#[serde(try_from = "String", into = "String")]
pub enum OwnerId {
    /// No agent in particular, such as before an interface knows the team.
    /// It owns nothing: no catalog lists it and no store opens for it.
    #[default]
    Nobody,
    Agent(AgentId),
}

impl OwnerId {
    pub fn agent(self) -> Option<AgentId> {
        match self {
            Self::Nobody => None,
            Self::Agent(id) => Some(id),
        }
    }
}

impl std::fmt::Display for OwnerId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Nobody => f.write_str("nobody"),
            Self::Agent(id) => write!(f, "agent-{id}"),
        }
    }
}

impl std::str::FromStr for OwnerId {
    type Err = &'static str;

    fn from_str(key: &str) -> Result<Self, Self::Err> {
        match key {
            "nobody" => Ok(Self::Nobody),
            _ => key
                .strip_prefix("agent-")
                .ok_or("invalid owner")?
                .parse()
                .map(Self::Agent),
        }
    }
}

// Both wire formats use the canonical Display / FromStr representation.
// Keep the CBOR keys of agent maps as strict as the JSON keys.
macro_rules! wire_key {
    ($key:ty) => {
        impl TryFrom<String> for $key {
            type Error = &'static str;

            fn try_from(value: String) -> Result<Self, Self::Error> {
                value.parse()
            }
        }

        impl From<$key> for String {
            fn from(id: $key) -> Self {
                id.to_string()
            }
        }

        impl<C> minicbor::Encode<C> for $key {
            fn encode<W: minicbor::encode::Write>(
                &self,
                e: &mut minicbor::Encoder<W>,
                _: &mut C,
            ) -> Result<(), minicbor::encode::Error<W::Error>> {
                e.str(&self.to_string())?;
                Ok(())
            }
        }

        impl<'b, C> minicbor::Decode<'b, C> for $key {
            fn decode(
                d: &mut minicbor::Decoder<'b>,
                _: &mut C,
            ) -> Result<Self, minicbor::decode::Error> {
                d.str()?.parse().map_err(minicbor::decode::Error::message)
            }
        }
    };
}
wire_key!(OwnerId);

macro_rules! allocated_id {
    ($(#[$meta:meta])* $key:ident, $error:literal) => {
        $(#[$meta])*
        #[derive(
            Debug,
            Clone,
            Copy,
            PartialEq,
            Eq,
            Hash,
            Ord,
            PartialOrd,
            Serialize,
            Deserialize,
        )]
        #[serde(try_from = "String", into = "String")]
        pub struct $key(uuid::Uuid);

        impl $key {
            pub fn allocate() -> Self {
                Self(uuid::Uuid::now_v7())
            }
        }

        impl std::fmt::Display for $key {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                self.0.fmt(f)
            }
        }

        wire_key!($key);

        impl std::str::FromStr for $key {
            type Err = &'static str;

            fn from_str(value: &str) -> Result<Self, Self::Err> {
                let id = uuid::Uuid::parse_str(value).map_err(|_| $error)?;
                if id.get_version_num() != 7
                    || id.get_variant() != uuid::Variant::RFC4122
                    || id.to_string() != value
                {
                    return Err($error);
                }
                Ok(Self(id))
            }
        }
    };
}
allocated_id!(
    /// Stable across name, purpose and capability changes.
    AgentId, "invalid agent id"
);
allocated_id!(
    /// Repeating ticks retain this ID. Replacing a timer allocates a new one.
    ScheduleId, "invalid schedule id"
);

allocated_id!(
    /// A single question or note, independent of its author's name.
    NoticeId, "invalid notice id"
);

/// A durable answer can use its notice as the idempotency key.
impl NoticeId {
    pub fn request_id(self) -> RequestId {
        self.0.into()
    }
}

/// The agent that demos and tests work as.
pub mod sample {
    use super::{AgentId, OwnerId};

    pub const CEO_AGENT: AgentId = AgentId(uuid::Uuid::from_u128(
        0x0199b283_f06a_722b_8c75_476700ee1000,
    ));
    pub const CEO: OwnerId = OwnerId::Agent(CEO_AGENT);
}

impl AgentId {
    pub fn scope(self) -> OwnerId {
        OwnerId::Agent(self)
    }
}

/// The public name of an HTTP credential. Its value stays on the host.
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(try_from = "String")]
pub struct SecretName(String);

impl SecretName {
    pub const MAX_BYTES: usize = 64;

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

wire_key!(SecretName);

impl std::fmt::Display for SecretName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl std::str::FromStr for SecretName {
    type Err = &'static str;

    fn from_str(name: &str) -> Result<Self, Self::Err> {
        if (1..=Self::MAX_BYTES).contains(&name.len())
            && name.bytes().all(|c| {
                c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'.')
            })
        {
            Ok(Self(name.to_owned()))
        } else {
            Err(
                "Use 1 to 64 letters, digits, dots, dashes or underscores for a key name.",
            )
        }
    }
}

// Two namespaces share a grammar, never a key type.
macro_rules! named_key {
    ($(#[$meta:meta])* $name:ident, $noun:literal) => {
        $(#[$meta])*
        #[derive(Debug,Clone,PartialEq,Eq,PartialOrd,Ord,Hash,Serialize,Deserialize)]
        #[serde(try_from="String")]
        pub struct $name(String);

        impl $name {
            pub fn as_str(&self) -> &str { &self.0 }
        }
        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(&self.0)
            }
        }
        impl TryFrom<String> for $name {
            type Error = &'static str;
            fn try_from(name:String)->Result<Self,Self::Error>{
                if name.len()<=40 && name.starts_with(|c:char|c.is_ascii_lowercase())
                    && name.bytes().all(|c|c.is_ascii_lowercase()||c.is_ascii_digit()||c==b'-') {
                    Ok(Self(name))
                }else{
                    Err(concat!($noun, " starts with a letter and uses up to 40 lowercase letters, digits or dashes"))
                }
            }
        }
    }
}

named_key!(
    /// A mutable roster label, never a storage key.
    AgentName, "An agent name"
);
named_key!(
    /// One app in the whole of heiko. It never looks like an agent's ID,
    /// which starts with a digit.
    AppId, "An app id"
);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct Purpose(String);

impl TryFrom<String> for Purpose {
    type Error = &'static str;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        let value = value.trim();
        if value.is_empty() {
            return Err("Say what it is for");
        }
        Ok(Self(value.to_owned()))
    }
}

impl Purpose {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// A peer message has already taken one through eight hops. The host
/// advances the count. Zero, overflow and malformed saved events fail at
/// the storage boundary.
#[derive(
    Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize,
)]
#[serde(try_from = "u8")]
pub struct Hop(u8);

impl Hop {
    pub const LIMIT: u8 = 8;
    pub const FIRST: Self = Self(1);

    pub fn get(self) -> u8 {
        self.0
    }
}

impl TryFrom<u8> for Hop {
    type Error = &'static str;

    fn try_from(n: u8) -> Result<Self, Self::Error> {
        match n {
            1..=Self::LIMIT => Ok(Self(n)),
            _ => Err("invalid peer message depth"),
        }
    }
}

/// Authority for commands issued during one turn. Never decoded from Luau.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Actor {
    pub id: AgentId,
    pub via: Option<Hop>,
}

impl Actor {
    pub fn direct(id: AgentId) -> Self {
        Self { id, via: None }
    }

    pub fn forward(self) -> Result<Hop, String> {
        let Some(previous) = self.via else {
            return Ok(Hop::FIRST);
        };
        Hop::try_from(previous.0 + 1).map_err(|_| format!(
            "Chain limit of {} messages reached. Finish the work or notify the person.",
            Hop::LIMIT
        ))
    }
}

#[cfg(test)]
mod identity_tests {
    use super::*;

    #[test]
    fn secret_names_share_one_alphabet_and_length_limit() {
        for key in ["API.key-5_a".to_owned(), "z".repeat(64)] {
            let parsed: SecretName =
                serde_json::from_value(serde_json::json!(key)).unwrap();
            assert_eq!(parsed.as_str(), key);
            let wire = minicbor::to_vec(&parsed).unwrap();
            assert_eq!(minicbor::decode::<&str>(&wire).unwrap(), key);
            assert_eq!(minicbor::decode::<SecretName>(&wire).unwrap(), parsed);
        }
        for key in ["", "a b", "a/x", "not:ok", "ñ", "aa\r", &"a".repeat(65)] {
            assert!(
                minicbor::decode::<SecretName>(&minicbor::to_vec(key).unwrap())
                    .is_err()
            );
            assert!(
                serde_json::from_value::<SecretName>(serde_json::json!(key))
                    .is_err()
            );
        }
    }

    #[test]
    fn only_an_agent_checkout_can_carry_a_complete_delegation() {
        use serde_json::json;
        let agent = AgentId::allocate();
        let grant = RequestId::fresh();
        for invalid in [
            json!({"kind":"inbox", "agent":agent, "checkout":"work"}),
            json!({"kind":"chat", "agent":agent, "delegation":{"issue":"task","grant":grant}}),
            json!({"kind":"checkout", "agent":agent, "checkout":"work", "delegation":{"issue":"task"}}),
            json!({"kind":"checkout", "agent":agent, "checkout":"work", "delegation":{"grant":grant}}),
        ] {
            assert!(serde_json::from_value::<SessionOrigin>(invalid).is_err());
        }
    }

    #[test]
    fn every_transport_uses_the_same_owner_key() {
        let agent = AgentId::allocate().scope();
        for owner in [OwnerId::Nobody, agent] {
            let key = owner.to_string();
            assert_eq!(key.parse::<OwnerId>(), Ok(owner));
            assert_eq!(
                serde_json::to_value(owner).unwrap(),
                serde_json::json!(key)
            );
            let bytes = minicbor::to_vec(owner).unwrap();
            assert_eq!(minicbor::decode::<&str>(&bytes).unwrap(), key);
            assert_eq!(minicbor::decode::<OwnerId>(&bytes).unwrap(), owner);
        }
        for invalid in [
            "",
            ".app",
            "../other",
            "triage",
            "agent-triage",
            "personal",
            "nobody/..",
        ] {
            assert!(invalid.parse::<OwnerId>().is_err());
            assert!(
                minicbor::decode::<OwnerId>(
                    &minicbor::to_vec(invalid).unwrap()
                )
                .is_err()
            );
        }
    }

    #[test]
    fn persisted_owners_are_canonical_and_opaque() {
        let id = AgentId::allocate();
        assert_eq!(AgentId::try_from(id.to_string()), Ok(id));
        assert_eq!(
            serde_json::from_value::<AgentId>(serde_json::json!(id)).unwrap(),
            id
        );
        let wire = minicbor::to_vec(id).unwrap();
        assert_eq!(minicbor::decode::<&str>(&wire).unwrap(), id.to_string());
        assert_eq!(minicbor::decode::<AgentId>(&wire).unwrap(), id);
        for bad in [
            "personal",
            "",
            "triage",
            "../secret",
            "0199b283-f06a-722b-0c75-476700ee3488",
            "0199b283-f06a-422b-8c75-476700ee3488",
            "0199B283-F06A-722B-8C75-476700EE3488",
        ] {
            assert!(
                minicbor::decode::<AgentId>(&minicbor::to_vec(bad).unwrap())
                    .is_err()
            );
            assert!(
                serde_json::from_value::<AgentId>(serde_json::json!(bad))
                    .is_err()
            );
        }
        assert!(Purpose::try_from("     ".to_owned()).is_err());
        assert_eq!(
            Purpose::try_from("  Check tests  ".to_owned())
                .unwrap()
                .as_str(),
            "Check tests"
        );
    }
}
