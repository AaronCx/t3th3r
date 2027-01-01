//! LM Studio, from version 0.4.0 on. One address lists its models, and which of them are loaded. It says no version,
//! no speed and no memory.

use crate::{
    Allowed, Failure, Found, Http, InferenceAdapter, LoadedModel, MAX_LOADED, NoSize, OnDisk, ask,
    each, each_of, read_whole, shown_name,
};
use serde::Deserialize;
use serde_json::value::RawValue;
use std::borrow::Cow;
use t3th3r_proto::v2::ServerKind;

const LIST: &str = "/api/v1/models";

/// This should load no model and keep none loaded, because its documentation speaks only of requests to a model. That
/// has not been checked with a real one.
const ALLOWED: &[Allowed] = &[Allowed {
    path: LIST,
    most: 1024 * 1024,
}];

pub struct LmStudio;

/// A model that it has, loaded or not. No other program is known to have both fields.
#[derive(Deserialize)]
struct Model<'a> {
    #[serde(borrow)]
    key: Cow<'a, str>,
    #[serde(borrow)]
    loaded_instances: &'a RawValue,
}

#[derive(Deserialize)]
struct Instance<'a> {
    #[serde(borrow)]
    id: Cow<'a, str>,
    config: Option<Config>,
}

#[derive(Deserialize)]
struct Config {
    #[serde(default, deserialize_with = "read_whole")]
    context_length: Option<u64>,
}

impl InferenceAdapter for LmStudio {
    fn kind(&self) -> ServerKind {
        ServerKind::LM_STUDIO
    }

    fn name(&self) -> &'static str {
        "LM Studio"
    }

    fn ports(&self) -> &'static [u16] {
        // QEMU has the same one for gdb, and its virtual machine stops with the first connection. See the README.
        &[1234]
    }

    fn in_home(&self) -> &'static [&'static str] {
        // The second one is not in the documentation. The public code of LM Studio writes it (`findLMStudioHome` in
        // lmstudio-js): it says where the folder is, which can be an older or another place.
        &[".lmstudio", ".lmstudio-home-pointer"]
    }

    fn allowed(&self) -> &'static [Allowed] {
        ALLOWED
    }

    fn discover(&self, http: &mut dyn Http) -> Result<Option<Found>, Failure> {
        let body = match ask(http, LIST) {
            Err(Failure::BadReply) => return Ok(None),
            body => body?,
        };
        // The first model decides. An LM Studio with another one that nobody can read is still an LM Studio. An
        // empty list could come from any program.
        let mut is_it = false;
        let _ = each(&body, |model: Model| {
            is_it |= model.loaded_instances.get().starts_with('[');
            is_it.then_some(())
        });
        Ok(is_it.then_some(Found { version: None }))
    }

    fn models(&self, http: &mut dyn Http, _: &Found) -> Result<Vec<LoadedModel>, Failure> {
        let body = ask(http, LIST)?;
        let mut models = Vec::new();
        each(&body, |model: Model| {
            let instances = each_of(model.loaded_instances, |one: Instance| {
                if models.len() == MAX_LOADED {
                    return None;
                }
                models.push(LoadedModel {
                    // Two instances of a model have the same key, but each has an id of its own.
                    name: shown_name(&one.id)?,
                    // `size_bytes` is the size on the disk.
                    memory_bytes: Err(NoSize::NotReported),
                    context: one.config.and_then(|config| config.context_length),
                });
                Some(())
            });
            instances.ok()
        })?;
        Ok(models)
    }

    fn on_disk(&self, http: &mut dyn Http) -> Result<OnDisk, Failure> {
        let body = ask(http, LIST)?;
        let mut models = 0;
        each(&body, |model: Model| {
            shown_name(&model.key)?;
            models += 1;
            Some(())
        })?;
        Ok(OnDisk { models, cloud: 0 })
    }
}
