//! A table of answers instead of a server, for the tests of the adapters and of the words of the program.

use std::collections::HashMap;
use t3th3r_adapters::{Failure, Http, Reply};

#[derive(Clone, Default)]
pub struct Table {
    answers: HashMap<&'static str, Result<(u16, String), Failure>>,
    /// Every path that somebody asked, in this order.
    pub asked: Vec<String>,
}

impl Table {
    /// An Ollama of this version with these answers to `/api/ps` and `/api/tags`.
    pub fn ollama(version: &str, loaded: &str, on_disk: &str) -> Self {
        let version = format!("{{\"version\":\"{version}\"}}");
        Self::default()
            .with("/", 200, "Ollama is running")
            .with("/api/version", 200, &version)
            .with("/api/ps", 200, loaded)
            .with("/api/tags", 200, on_disk)
            .with("/api/v1/models", 404, "404 page not found")
    }

    /// An LM Studio with this answer to `/api/v1/models`. It gives 200 for paths that it does not know.
    pub fn lm_studio(list: &str) -> Self {
        let unknown = r#"{"error":"Unexpected endpoint or method. (GET /)"}"#;
        Self::default()
            .with("/", 200, unknown)
            .with("/api/v1/models", 200, list)
    }

    /// The same with another answer to this path.
    pub fn with(mut self, path: &'static str, status: u16, body: &str) -> Self {
        self.answers.insert(path, Ok((status, body.into())));
        self
    }

    /// The same without an answer to this path.
    pub fn failing(mut self, path: &'static str, failure: Failure) -> Self {
        self.answers.insert(path, Err(failure));
        self
    }
}

impl Http for Table {
    fn get(&mut self, path: &str) -> Result<Reply, Failure> {
        self.asked.push(path.into());
        let answer = self.answers.get(path).ok_or(Failure::NotAllowed)?.clone();
        answer.map(|(status, body)| Reply {
            status,
            body: body.into(),
        })
    }
}
