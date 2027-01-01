//! Ollama. It says which models are loaded and how many are on the disk, but until version 0.41 nothing about its
//! speed.

use crate::{
    Allowed, Failure, Found, Http, InferenceAdapter, LoadedModel, MAX_LOADED, NoSize, OnDisk, ask,
    each, read_whole, shown_name,
};
use serde::Deserialize;
use serde::de::IgnoredAny;
use std::borrow::Cow;
use t3th3r_proto::v2::{ServerKind, clean_name, read_object};

/// None of these loads a model, or keeps one loaded.
const ALLOWED: &[Allowed] = &[
    Allowed {
        path: "/",
        most: 4 * 1024,
    },
    Allowed {
        path: "/api/version",
        most: 4 * 1024,
    },
    Allowed {
        path: "/api/ps",
        most: 1024 * 1024,
    },
    Allowed {
        path: "/api/tags",
        most: 1024 * 1024,
    },
];

pub struct Ollama;

impl InferenceAdapter for Ollama {
    fn kind(&self) -> ServerKind {
        ServerKind::OLLAMA
    }

    fn name(&self) -> &'static str {
        "Ollama"
    }

    fn ports(&self) -> &'static [u16] {
        &[11434]
    }

    fn allowed(&self) -> &'static [Allowed] {
        ALLOWED
    }

    fn discover(&self, http: &mut dyn Http) -> Result<Option<Found>, Failure> {
        match recognize(http) {
            Ok(found) => Ok(Some(found)),
            Err(Failure::BadReply) => Ok(None),
            Err(failure) => Err(failure),
        }
    }

    fn models(&self, http: &mut dyn Http, server: &Found) -> Result<Vec<LoadedModel>, Failure> {
        #[derive(Deserialize)]
        struct Loaded<'a> {
            #[serde(borrow)]
            name: Cow<'a, str>,
            #[serde(default, deserialize_with = "read_whole")]
            size: Option<u64>,
            #[serde(default, deserialize_with = "read_whole")]
            context_length: Option<u64>,
            details: Option<Details>,
        }
        #[derive(Deserialize)]
        struct Details {
            format: Option<String>,
        }
        let body = ask(http, "/api/ps")?;
        let version = server.version.as_deref();
        let mut models = Vec::new();
        each(&body, |model: Loaded| {
            if models.len() == MAX_LOADED {
                return None;
            }
            let format = model.details.and_then(|details| details.format);
            let is_mlx = format.as_deref() == Some("safetensors");
            models.push(LoadedModel {
                name: shown_name(&model.name)?,
                memory_bytes: if version.is_some_and(|version| measures(version, is_mlx)) {
                    model.size.ok_or(NoSize::NotReported)
                } else {
                    Err(NoSize::Unreliable)
                },
                context: model.context_length,
            });
            Some(())
        })?;
        Ok(models)
    }

    fn on_disk(&self, http: &mut dyn Http) -> Result<OnDisk, Failure> {
        #[derive(Deserialize)]
        struct Stored<'a> {
            #[serde(borrow)]
            name: Cow<'a, str>,
            // Only a model in the cloud has these two.
            remote_model: Option<IgnoredAny>,
            remote_host: Option<IgnoredAny>,
        }
        let body = ask(http, "/api/tags")?;
        let (mut models, mut cloud) = (0, 0);
        each(&body, |model: Stored| {
            shown_name(&model.name)?;
            if model.remote_model.is_some() || model.remote_host.is_some() {
                cloud += 1;
            } else {
                models += 1;
            }
            Some(())
        })?;
        Ok(OnDisk { models, cloud })
    }
}

/// `BadReply` if this is another program.
fn recognize(http: &mut dyn Http) -> Result<Found, Failure> {
    #[derive(Deserialize)]
    struct Version<'a> {
        #[serde(borrow)]
        version: Cow<'a, str>,
    }
    // KoboldCpp has the other paths too, but not this text.
    if ask(http, "/")? != b"Ollama is running" {
        return Err(Failure::BadReply);
    }
    let body = ask(http, "/api/version")?;
    let version: Version = read_object(&body).map_err(|_| Failure::BadReply)?;
    let version = clean_name(&version.version).ok_or(Failure::BadReply)?;
    Ok(Found {
        version: Some(version),
    })
}

/// Whether this version measures how much memory a model takes. For many models in the format GGUF it is only an
/// estimate before 0.30, and from 0.30 to 0.40 most of the memory is missing. For MLX models that make images it is a
/// fixed number before 0.33. 0.0.0 is a build without a number. `more_from` in `crates/hub/src/fleet/servers.rs` has
/// the number 0.41 too.
fn measures(version: &str, is_mlx: bool) -> bool {
    let mut parts = version.split('.').map(str::parse::<u32>);
    let (Some(Ok(major)), Some(Ok(minor))) = (parts.next(), parts.next()) else {
        return false;
    };
    major > 0 || minor >= if is_mlx { 33 } else { 41 }
}
