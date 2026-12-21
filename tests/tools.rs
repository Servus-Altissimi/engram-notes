use std::path::Path;

use engram::{
    server::Server,
    session::{Session, State},
    store::{Draft, Store},
};
use rmcp::{
    RoleClient, ServiceExt,
    model::{CallToolRequestParams, CallToolResult},
    service::RunningService,
};
use serde_json::{Value, json};
use tempfile::TempDir;

const TESTED: [&str; 5] = ["forget", "recall", "remember", "review", "status"];

struct Rig {
    dir: TempDir,
    client: RunningService<RoleClient, ()>,
}

fn store(dir: &Path) -> Store {
    Store::open(dir.join("data"), "personal").unwrap()
}

fn session(dir: &Path) -> Session {
    Session::new(&dir.join("sessions"), "s1").unwrap()
}

impl Rig {
    async fn new() -> Self {
        let dir = TempDir::new().unwrap();
        let (server_io, client_io) = tokio::io::duplex(1 << 16);
        let server = Server::new(store(dir.path()), Some(session(dir.path())));
        tokio::spawn(async move {
            if let Ok(running) = server.serve(server_io).await {
                let _ = running.waiting().await;
            }
        });
        Self { client: ().serve(client_io).await.unwrap(), dir }
    }

    /// The prompt hook records this for each message of the user.
    fn user_asked(&self, asked: bool) {
        session(self.dir.path()).save(&State { asked, ..State::default() }).unwrap();
    }

    async fn raw(&self, name: &'static str, args: Value) -> CallToolResult {
        let params = CallToolRequestParams::new(name).with_arguments(args.as_object().unwrap().clone());
        self.client.call_tool(params).await.unwrap()
    }

    async fn call(&self, name: &'static str, args: Value) -> Value {
        let result = self.raw(name, args).await;
        assert_ne!(result.is_error, Some(true), "{result:?}");
        result.structured_content.unwrap()
    }

    async fn error(&self, name: &'static str, args: Value) -> String {
        let result = self.raw(name, args).await;
        assert_eq!(result.is_error, Some(true), "{result:?}");
        format!("{:?}", result.content)
    }
}

fn note(name: &str, text: &str) -> Value {
    json!({ "name": name, "about": format!("The {name} colours"), "topics": ["hud", name], "kind": "rule", "text": text })
}

#[tokio::test]
async fn lists_every_tool() {
    let rig = Rig::new().await;
    let mut tools = rig.client.list_all_tools().await.unwrap();
    tools.sort_by(|a, b| a.name.cmp(&b.name));
    assert_eq!(tools.iter().map(|t| t.name.as_ref()).collect::<Vec<_>>(), TESTED);
    assert!(tools.iter().all(|t| t.annotations.is_some() && t.output_schema.is_some()));
    assert_eq!(rig.client.peer_info().unwrap().server_info.as_ref().map(|i| i.name.as_str()), Some("engram"));
}

#[tokio::test]
async fn saves_only_when_the_user_asked() {
    let rig = Rig::new().await;
    let out = rig.call("remember", note("palette", "No blue.")).await;
    assert_eq!((&out["saved"], &out["name"]), (&json!(false), &json!("palette")));
    rig.user_asked(true);
    assert_eq!(rig.call("remember", note("banner", "Big letters.")).await["saved"], true);
    // The next message was about something else.
    rig.user_asked(false);
    assert_eq!(rig.call("forget", json!({ "names": ["banner"] })).await["results"][0]["result"], "proposed");
    let notes = store(rig.dir.path()).notes().unwrap();
    assert_eq!(notes.iter().map(|e| e.note.name.as_str()).collect::<Vec<_>>(), ["banner"]);
}

#[tokio::test]
async fn leaves_the_inbox_to_the_user() {
    let rig = Rig::new().await;
    for name in ["one", "two"] {
        rig.call("remember", note(name, "x")).await;
    }
    assert!(rig.error("review", json!({ "keep": ["one"] })).await.contains("only the user decides"));
    assert_eq!(rig.call("review", json!({})).await["inbox"].as_array().unwrap().len(), 2);
    rig.user_asked(true);
    let out = rig.call("review", json!({ "keep": ["one", "none"], "drop": ["two"] })).await;
    let results: Vec<_> = out["results"].as_array().unwrap().iter().map(|r| r["result"].as_str().unwrap()).collect();
    assert_eq!(results, ["kept", "failed", "dropped"]);
    assert_eq!(out["inbox"], json!([]));
    assert!(rig.error("review", json!({ "keep": ["none"] })).await.contains("in the inbox"));
}

#[tokio::test]
async fn recalls_by_words_and_name() {
    let rig = Rig::new().await;
    rig.user_asked(true);
    for name in ["palette", "banner"] {
        rig.call("remember", note(name, "Body text.")).await;
    }
    let out = rig.call("recall", json!({ "query": "palette", "names": ["Banner", "gone"] })).await;
    let names: Vec<_> = out["notes"].as_array().unwrap().iter().map(|n| n["name"].as_str().unwrap()).collect();
    assert_eq!((names, &out["missing"]), (vec!["banner", "palette"], &json!(["gone"])));
    let out = rig.call("recall", json!({ "query": "hud", "limit": 0 })).await;
    assert_eq!((out["notes"].as_array().unwrap().len(), out["more"].as_array().unwrap().len()), (1, 1));
    assert!(rig.error("recall", json!({ "query": " " })).await.contains("query or names"));
    assert!(rig.error("recall", json!({ "quarry": "x" })).await.contains("unknown field"));
}

#[tokio::test]
async fn points_at_similar_notes() {
    let rig = Rig::new().await;
    rig.user_asked(true);
    rig.call("remember", note("palette", "x")).await;
    let out = rig
        .call(
            "remember",
            json!({ "name": "hud-look", "about": "HUD palette", "topics": ["hud"], "kind": "rule", "text": "y" }),
        )
        .await;
    assert_eq!(out["similar"], json!(["palette"]));
    let mut change = note("palette", "z");
    change["replaces"] = json!("palette");
    assert!(!rig.call("remember", change).await["similar"].as_array().unwrap().contains(&json!("palette")));
}

#[tokio::test]
async fn reports_status() {
    let rig = Rig::new().await;
    let shared = Draft {
        space: engram::store::Space::Shared,
        name: "s".into(),
        about: "a".into(),
        topics: vec!["hud".into()],
        text: "x".into(),
        ..Draft::default()
    };
    store(rig.dir.path()).remember(shared, true).unwrap();
    rig.call("remember", note("palette", "x")).await;
    let out = rig.call("status", json!({})).await;
    assert_eq!((&out["own"], &out["shared"], &out["inbox"]), (&json!(0), &json!(1), &json!(1)));
    assert_eq!(out["topics"], json!([{ "topic": "hud", "notes": 1 }]));
}
