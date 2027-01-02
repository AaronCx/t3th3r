//! Compares `docs/openapi.json` with the code. `UPDATE_OPENAPI=1` writes the file anew.

use super::Hub;
use super::routes::{
    __path_device, __path_devices, __path_history, __path_stream, __path_usage_days, Caller, routes,
};
use crate::database::in_file;
use crate::fleet::known;
use crate::pairing::{Pairing, new_code, new_viewer_code, pair, pair_viewer};
use axum::body::Body;
use axum::http::Request;
use hyper::service::Service;
use hyper_util::service::TowerToHyperService;
use serde_json::{Value, json};
use std::fs;
use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;
use t3th3r_proto::v2::{PairRequest, unix_ms};
use utoipa::openapi::security::{Http, HttpAuthScheme, SecurityScheme};
use utoipa::{Modify, OpenApi};

/// The version and the title do not follow the program, because every release would change the file.
#[derive(OpenApi)]
#[openapi(
    info(
        title = "T3TH3R hub",
        version = "1.0.0-unstable",
        description = "What browsers and other programs can read from the hub.\n\n\
            - **It can still change in any way** until the version has no `unstable` in it.\n\
            - New fields and new words can come at any time. Ignore a field that you do not know, and \
            accept a word that you do not know.\n\
            - `null` means that there is no answer right now. A field that is not there means that \
            this hub does not know the question.\n\
            - An error says in one word what is wrong, also with a status that is not listed here. \
            Only a request that is not valid HTTP, or has too many or too long headers, gets an \
            error without a body.",
        license(name = "MIT"),
    ),
    paths(devices, device, history, stream, usage_days),
    security(("token" = [])),
    modifiers(&Token),
)]
struct Api;

struct Token;

impl Modify for Token {
    fn modify(&self, api: &mut utoipa::openapi::OpenApi) {
        let mut bearer = Http::new(HttpAuthScheme::Bearer);
        bearer.description = Some(
            "The token of a paired browser. The page itself sends it as a cookie, to the same paths \
             below `/t3th3r`. It works only from the address that paired."
                .into(),
        );
        let components = api.components.get_or_insert_default();
        components.add_security_scheme("token", SecurityScheme::Http(bearer));
    }
}

fn api() -> Value {
    json!(Api::openapi())
}

#[test]
fn the_file_for_other_programs_is_current() {
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/openapi.json");
    if std::env::var_os("UPDATE_OPENAPI").is_some() {
        fs::write(&file, format!("{:#}\n", api())).unwrap();
    }
    let text = fs::read_to_string(&file).unwrap();
    let written: Value = serde_json::from_str(&text).unwrap();
    assert!(
        written == api(),
        "docs/openapi.json is old. Run this test once with UPDATE_OPENAPI=1."
    );
}

#[test]
fn the_hub_has_every_path_of_the_file() {
    const ID: &str = "00000000000000000000000000000001";
    let peer = SocketAddr::from(([127, 0, 0, 1], 1));
    let (ip, now) = (peer.ip(), unix_ms());
    let (mut db, history, _file) = in_file();
    let request = PairRequest {
        code: new_code(&mut db, false, now).unwrap(),
        node_id: ID.into(),
        name: "Example PC".into(),
    };
    pair(&mut db, &request, ip, now).unwrap();
    let code = new_viewer_code(&mut db, "Browser", now).unwrap();
    let Pairing::Done(viewer) = pair_viewer(&mut db, &code, &[], ip, now).unwrap() else {
        panic!("the code is good");
    };
    let machines = known(&db).unwrap();
    let hub = Arc::new(Hub::new(db, history, || 0, |_| ()));
    hub.with_fleet(|fleet| fleet.look(hub.now(), machines));
    let local = peer;
    let line = Arc::default();
    let app = TowerToHyperService::new(routes(Caller {
        hub,
        local,
        peer,
        line,
    }));

    let mut runtime = tokio::runtime::Builder::new_current_thread();
    let runtime = runtime.enable_time().build().unwrap();
    let ask = |method: &str, path: &str| {
        let request = Request::builder()
            .method(&*method.to_uppercase())
            .uri(path)
            .header("Host", peer.to_string())
            .header("Authorization", format!("Bearer {}", viewer.token))
            .body(Body::empty());
        let answer = runtime.block_on(app.call(request.unwrap())).unwrap();
        let kind = answer.headers()["content-type"].to_str().unwrap();
        (answer.status().as_u16(), kind.to_string())
    };
    let api = api();
    let mut asked = 0;
    for (path, methods) in api["paths"].as_object().unwrap() {
        for (method, about) in methods.as_object().unwrap() {
            asked += 1;
            // The standard wants a description of every answer.
            for (status, answer) in about["responses"].as_object().unwrap() {
                let text = answer["description"].as_str().unwrap_or_default();
                assert!(!text.is_empty(), "{method} {path} {status}");
            }
            let device = &[json!("device"), json!("id")];
            let parameters = about["parameters"].as_array().into_iter().flatten();
            let names = parameters.clone().map(|one| &one["name"]);
            let has_device = names.clone().any(|name| device.contains(name));
            for id in [ID, "unknown"] {
                let mut path = path.replace("{id}", id);
                // The examples of the file must work.
                for one in parameters.clone().filter(|one| one["in"] == "query") {
                    let name = one["name"].as_str().unwrap();
                    let example = &one["example"];
                    let value = example.as_str().or(example[0].as_str()).unwrap();
                    let value = if name == "device" { id } else { value };
                    path += if path.contains('?') { "&" } else { "?" };
                    path += &format!("{name}={value}");
                }
                let known = id == ID || !has_device;
                let expected = if known { "200" } else { "404" };
                let (status, kind) = ask(method, &path);
                assert_eq!(status.to_string(), expected, "{method} {path}");
                let kinds = about["responses"][expected]["content"].as_object();
                assert!(kinds.unwrap().keys().eq([&kind]), "{method} {path} {kind}");
            }
        }
    }
    assert_eq!(asked, 5);
}
