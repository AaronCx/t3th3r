//! The model servers of a machine and what they have loaded. The names of models are private, so no error
//! here repeats a text.

use super::{
    MAX_WHOLE, Reason, ServerKind, ServerState, clean_name, is_hidden, read_items, read_number,
    read_short_object, read_status,
};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::value::RawValue;
use std::fmt;
use utoipa::ToSchema;

/// The most servers in a list.
pub const MAX_SERVERS: usize = 16;
/// The most models of all servers together.
pub const MAX_MODELS: usize = 32;
/// The longest name of a model, in bytes.
const MAX_NAME: usize = 128;

/// The model servers that the agent found, or the reason why there is no list.
#[derive(Clone, Debug, PartialEq, Serialize, ToSchema)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum Servers {
    /// An empty list means that the agent looked and found none.
    Measured {
        /// The servers, 16 at most. Together they have 32 models at most.
        #[schema(max_items = 16)]
        list: Vec<Server>,
    },
    Unavailable {
        reason: Reason,
    },
}

/// A model server on one port of this machine. No other one in the list has the same kind and port.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct Server {
    pub kind: ServerKind,
    #[serde(deserialize_with = "read_number")]
    pub port: u16,
    pub state: ServerState,
    /// Whether somebody added this port, so that the entry stays also while nobody answers. Absent if not. A usual
    /// port can be added too.
    // It is no number, but it needs the same limit for a long text.
    #[serde(
        default,
        deserialize_with = "read_number",
        skip_serializing_if = "std::ops::Not::not"
    )]
    pub is_added: bool,
    /// It has 64 characters at most. Absent if the server does not say it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub version: Option<String>,
    /// How many models are on the disk, without those in the cloud. Absent if nobody knows it.
    #[serde(
        default,
        deserialize_with = "read_number",
        skip_serializing_if = "Option::is_none"
    )]
    #[schema(nullable = false)]
    pub on_disk: Option<u32>,
    /// When the server last said which models are loaded. Absent if it has not said it yet.
    #[serde(
        default,
        deserialize_with = "read_number",
        skip_serializing_if = "Option::is_none"
    )]
    #[schema(nullable = false)]
    pub observed_at_unix_ms: Option<u64>,
    /// The models that were loaded at that time. An empty list means "none" only with the state `up`. With
    /// any other state it can also mean that nobody knows. If all servers together have 32 models here, more
    /// can be loaded.
    #[serde(deserialize_with = "read_models")]
    #[schema(max_items = 32)]
    pub models: Vec<LoadedModel>,
}

/// A model in the memory of a server. No other one of this server has the same name.
// Its own `Debug` leaves the name out, so that it cannot get into a log.
#[derive(Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct LoadedModel {
    /// It has 1 to 128 bytes, without characters that nobody can see. Of a path it is only the last part.
    pub name: String,
    /// Absent if the server does not say it, or if this version of it does not say it reliably.
    #[serde(
        default,
        deserialize_with = "read_number",
        skip_serializing_if = "Option::is_none"
    )]
    #[schema(nullable = false)]
    pub memory_bytes: Option<u64>,
    /// The most tokens that fit in, not those that are in use. Absent if the server does not say it.
    #[serde(
        default,
        deserialize_with = "read_number",
        skip_serializing_if = "Option::is_none"
    )]
    #[schema(nullable = false)]
    pub context: Option<u64>,
}

impl fmt::Debug for LoadedModel {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.debug_struct("LoadedModel")
            .field("memory_bytes", &self.memory_bytes)
            .field("context", &self.context)
            .finish_non_exhaustive()
    }
}

impl Servers {
    /// The list without what breaks a rule of the format or does not fit in. The reader has the same rules,
    /// so an agent that uses this shows exactly what a hub keeps.
    pub fn of(servers: impl IntoIterator<Item = Server>) -> Self {
        let mut list = Vec::new();
        for server in servers {
            add_server(&mut list, server);
        }
        Self::Measured { list }
    }
}

/// Never gives an error, like the reader of the programs.
pub(super) fn read<'de, D: Deserializer<'de>>(json: D) -> Result<Option<Servers>, D::Error> {
    let servers = <&RawValue>::deserialize(json)?.get();
    Ok(read_servers(servers.as_bytes()))
}

fn read_servers(json: &[u8]) -> Option<Servers> {
    #[derive(Deserialize)]
    struct Measured {
        #[serde(deserialize_with = "read_list")]
        list: Vec<Server>,
    }
    #[derive(Deserialize)]
    struct Unavailable {
        reason: Reason,
    }
    match read_status(json)? {
        r#""measured""# => {
            let Measured { list } = read_short_object(json).ok()?;
            Some(Servers::Measured { list })
        }
        r#""unavailable""# => {
            let Unavailable { reason } = read_short_object(json).ok()?;
            Some(Servers::Unavailable { reason })
        }
        _ => None,
    }
}

fn read_list<'de, D: Deserializer<'de>>(json: D) -> Result<Vec<Server>, D::Error> {
    let mut list = Vec::new();
    read_items(json, |server| {
        if let Ok(server) = read_short_object(server) {
            add_server(&mut list, server);
        }
    })?;
    Ok(list)
}

fn read_models<'de, D: Deserializer<'de>>(json: D) -> Result<Vec<LoadedModel>, D::Error> {
    let mut models = Vec::new();
    read_items(json, |model| {
        if let Ok(model) = read_short_object(model) {
            add_model(&mut models, model, MAX_MODELS);
        }
    })?;
    Ok(models)
}

/// Leaves out a server that breaks a rule, and each one that comes after enough good ones.
fn add_server(list: &mut Vec<Server>, server: Server) {
    let is_time = |unix_ms| unix_ms <= MAX_WHOLE;
    let is_good = server.port > 0
        && is_word(&server.kind.0)
        && is_word(&server.state.0)
        && server.observed_at_unix_ms.is_none_or(is_time);
    let is_same = |one: &Server| one.kind == server.kind && one.port == server.port;
    if list.len() == MAX_SERVERS || !is_good || list.iter().any(is_same) {
        return;
    }
    let room = MAX_MODELS - list.iter().map(|one| one.models.len()).sum::<usize>();
    let mut models = Vec::new();
    for model in server.models {
        add_model(&mut models, model, room);
    }
    list.push(Server {
        version: server.version.as_deref().and_then(clean_name),
        models,
        ..server
    });
}

/// The same for a model. `most` is the number of models that fit in.
fn add_model(models: &mut Vec<LoadedModel>, model: LoadedModel, most: usize) {
    let numbers = [model.memory_bytes, model.context];
    let is_good = numbers.iter().flatten().all(|number| *number <= MAX_WHOLE);
    if models.len() < most
        && is_good
        && let Some(name) = clean_model(&model.name)
        && models.iter().all(|one| one.name != name)
    {
        models.push(LoadedModel { name, ..model });
    }
}

/// Whether a later version of the format could have this word.
fn is_word(text: &str) -> bool {
    let is_letter = |byte| matches!(byte, b'a'..=b'z' | b'0'..=b'9' | b'_');
    (1..=32).contains(&text.len()) && text.bytes().all(is_letter)
}

/// The name of a model without characters that nobody can see and without spaces around it, and with 128
/// bytes at most. None if nothing is left.
pub fn clean_model(name: &str) -> Option<String> {
    let name: String = name.chars().filter(|letter| !is_hidden(*letter)).collect();
    let name = name.trim();
    if name.len() <= MAX_NAME {
        return (!name.is_empty()).then(|| name.into());
    }
    let end = name.floor_char_boundary(MAX_NAME - '…'.len_utf8());
    Some(format!("{}…", &name[..end]))
}
