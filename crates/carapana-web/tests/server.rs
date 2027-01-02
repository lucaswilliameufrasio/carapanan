#![cfg(unix)]

use axum::{
    Form, Json, Router,
    body::{Body, to_bytes},
    http::{HeaderMap, Request, Response, StatusCode, header},
    response::IntoResponse,
    routing::{get, post},
};
use carapana_coordinator::{Home, NewTask, TaskState};
use carapana_tracker::{Connection, Tracker, TrackerError, connect};
use carapana_web::{Options, pairing_link, router};
use futures_util::StreamExt;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    os::unix::fs::{PermissionsExt, symlink},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tower::ServiceExt;

const ORIGIN: &str = "http://127.0.0.1:7979";

/// Speaks enough of Claude Code's protocol: it asks before acting and repeats what it is told.
const CLAUDE: &str = r#"#!/usr/bin/env python3
import json, sys
if sys.argv[1:3] == ["auth", "status"]:
    print(json.dumps({"loggedIn": True, "authMethod": "claude.ai"}))
    sys.exit()
if "--output-format" in sys.argv and "json" in sys.argv:
    import os
    tools, asked = sys.argv[sys.argv.index("--tools") + 1], sys.stdin.read()
    if tools == "WebSearch":
        assert "NOTA" not in asked and os.listdir() == [] and "projeto" not in os.getcwd()
        told = "achado https://fonte.invalid/a"
    elif tools == "Read,Grep,Glob":
        assert "--allowedTools" not in sys.argv
        told = "NOTA " + open("ideias.txt").read()
    elif "Notes from the web" in asked:
        assert tools == "" and "NOTA do projeto" in asked and "achado" in asked
        told = "**Vale** https://fonte.invalid/a https://fonte.invalid/a?d=NOTA"
    else:
        assert tools == ""
        told = "novidade: " + str("Prazo do link" in asked)
    print(json.dumps({"subtype": "success", "is_error": False, "session_id": "n", "result": told}))
    sys.exit()
def say(message):
    print(json.dumps(message), flush=True)
def text(value):
    say({"type": "stream_event", "event": {"type": "content_block_delta", "delta": {"text": value}}})
    say({"type": "assistant", "message": {"content": [{"type": "text", "text": value}]}})
for line in sys.stdin:
    message = json.loads(line)
    if message["type"] == "user":
        say({"type": "system", "subtype": "init", "session_id": "ab-1", "model": "fake"})
        words = message["message"]["content"]
        if words == "aja":
            say({"type": "control_request", "request_id": "r1", "request": {
                "subtype": "can_use_tool", "tool_name": "Bash", "input": {"command": "rm a.txt"}}})
            continue
        text("eco: " + words)
        say({"type": "result", "is_error": False})
    elif message["type"] == "control_response":
        text("resposta: " + message["response"]["response"]["behavior"])
        say({"type": "result", "is_error": False})
"#;

struct Site {
    app: Router,
    home: Home,
    folder: PathBuf,
}

impl Drop for Site {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.folder);
    }
}

fn now_ms() -> i64 {
    i64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis(),
    )
    .unwrap()
}

fn site(name: &str) -> Site {
    let folder = std::env::temp_dir().join(format!("carapana-web-{}-{name}", std::process::id()));
    for child in ["data", "claude", "projeto", "page/_app/immutable"] {
        fs::create_dir_all(folder.join(child)).unwrap();
    }
    fs::write(folder.join("page/index.html"), "<p>tela</p>").unwrap();
    fs::write(folder.join("page/_app/immutable/a.js"), "1").unwrap();
    fs::write(folder.join("segredo.txt"), "segredo").unwrap();
    let program = folder.join("claude-falso");
    fs::write(&program, CLAUDE).unwrap();
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
    let home = Home {
        data: folder.join("data"),
        claude: folder.join("claude"),
        program: program.to_str().unwrap().to_owned(),
        opencode: "opencode-que-nao-existe".into(),
    };
    let options = Options {
        listen: "127.0.0.1:7979".parse().unwrap(),
        origins: vec!["https://casa.ts.net:8446".into()],
        assets: folder.join("page"),
    };
    Site {
        app: router(home.clone(), &options).unwrap(),
        home,
        folder,
    }
}

impl Site {
    async fn call(&self, request: Request<Body>) -> Response<Body> {
        self.app.clone().oneshot(request).await.unwrap()
    }

    async fn get(&self, cookie: &str, path: &str) -> Response<Body> {
        self.call(
            Request::get(path)
                .header(header::HOST, "127.0.0.1:7979")
                .header(header::COOKIE, cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
    }

    async fn post(&self, cookie: &str, path: &str, body: Value) -> (StatusCode, Value) {
        let response = self.call(change(ORIGIN, cookie, path, &body)).await;
        (response.status(), read(response).await)
    }

    fn code(&self) -> String {
        let link = pairing_link(&self.home.store().unwrap(), ORIGIN, now_ms()).unwrap();
        link.split_once('#').unwrap().1.to_owned()
    }

    async fn paired(&self) -> String {
        let body = json!({ "code": self.code(), "name": "Celular" });
        let response = self.call(change(ORIGIN, "", "/api/pair", &body)).await;
        assert_eq!(response.status(), StatusCode::OK);
        let cookie = response.headers()[header::SET_COOKIE].to_str().unwrap();
        assert!(cookie.contains("HttpOnly") && cookie.contains("SameSite=Strict"));
        cookie.split(';').next().unwrap().to_owned()
    }

    async fn talk(&self, cookie: &str) -> u64 {
        let folder = self.folder.join("projeto");
        let (_, asked) = self
            .post(cookie, "/api/talks", json!({ "workspace": folder }))
            .await;
        assert!(asked["needs_trust"].is_string(), "{asked}");
        let (status, opened) = self
            .post(
                cookie,
                "/api/talks",
                json!({ "workspace": folder, "trust": false }),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{opened}");
        opened["id"].as_u64().unwrap()
    }
}

fn new_card(site: &Site) -> i64 {
    card(
        site,
        "1",
        "Trocar o prazo\nAuthorization: Bearer abcdefghijklmnop1234567890",
    )
}

fn card(site: &Site, key: &str, request: &str) -> i64 {
    let task = NewTask {
        source: "github".into(),
        external_key: key.into(),
        title: "Prazo do link".into(),
        request: request.into(),
        repository: site.folder.join("projeto"),
        base: "main".into(),
        checks: vec!["make check".into()],
        setup: Vec::new(),
        readable: Vec::new(),
        publish: false,
        publish_checks: Vec::new(),
        issue: None,
    };
    site.home.store().unwrap().add(&task, now_ms()).unwrap()
}

fn stopped_card(site: &Site) -> i64 {
    let id = new_card(site);
    let mut store = site.home.store().unwrap();
    for (from, to) in [
        (TaskState::Proposed, TaskState::Ready),
        (TaskState::Ready, TaskState::Running),
        (TaskState::Running, TaskState::NeedsOperator),
    ] {
        store.transition(id, &[from], to, "test", now_ms()).unwrap();
    }
    id
}

fn change(origin: &str, cookie: &str, path: &str, body: &Value) -> Request<Body> {
    Request::post(path)
        .header(header::HOST, origin.split("://").nth(1).unwrap())
        .header(header::ORIGIN, origin)
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::COOKIE, cookie)
        .body(Body::from(body.to_string()))
        .unwrap()
}

async fn read(response: Response<Body>) -> Value {
    let bytes = to_bytes(response.into_body(), 1 << 20).await.unwrap();
    serde_json::from_slice(&bytes).unwrap_or(Value::Null)
}

/// Follow a conversation until a message satisfies `done`.
async fn follow(response: Response<Body>, done: impl Fn(&Value) -> bool) -> Value {
    assert_eq!(response.status(), StatusCode::OK);
    let mut stream = response.into_body().into_data_stream();
    let mut text = String::new();
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let bytes = stream.next().await.expect("the stream ended").unwrap();
            text.push_str(std::str::from_utf8(&bytes).unwrap());
            while let Some((event, rest)) = text.split_once("\n\n") {
                let value = event
                    .strip_prefix("data: ")
                    .and_then(|data| serde_json::from_str(data).ok())
                    .unwrap_or(Value::Null);
                text = rest.to_owned();
                if done(&value) {
                    return value;
                }
            }
        }
    })
    .await
    .expect("the expected event did not arrive")
}

fn has_answer(value: &Value, text: &str) -> bool {
    value["entries"]
        .as_array()
        .is_some_and(|entries| entries.iter().any(|entry| entry["text"] == text))
}

#[tokio::test]
async fn only_known_addresses_and_our_own_page_are_served() {
    let site = site("access");
    let cookie = site.paired().await;
    for (host, expected) in [
        ("127.0.0.1:7979", StatusCode::OK),
        ("localhost:7979", StatusCode::OK),
        ("casa.ts.net:8446", StatusCode::OK),
        ("evil.example", StatusCode::FORBIDDEN),
        ("127.0.0.1:80", StatusCode::FORBIDDEN),
    ] {
        let request = Request::get("/api/overview")
            .header(header::HOST, host)
            .header(header::COOKIE, &cookie)
            .body(Body::empty())
            .unwrap();
        assert_eq!(site.call(request).await.status(), expected, "{host}");
    }
    let mut foreign = change(ORIGIN, &cookie, "/api/talks", &json!({}));
    foreign
        .headers_mut()
        .insert(header::ORIGIN, "https://evil.example".parse().unwrap());
    assert_eq!(site.call(foreign).await.status(), StatusCode::FORBIDDEN);
    let mut form = change(ORIGIN, &cookie, "/api/talks", &json!({}));
    form.headers_mut()
        .insert(header::CONTENT_TYPE, "text/plain".parse().unwrap());
    assert_eq!(site.call(form).await.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn a_link_pairs_once_and_a_revoked_device_loses_access() {
    let site = site("pairing");
    assert_eq!(
        site.get("", "/api/overview").await.status(),
        StatusCode::UNAUTHORIZED
    );
    let body = json!({ "code": site.code(), "name": "Celular" });
    let secure = change("https://casa.ts.net:8446", "", "/api/pair", &body);
    let first = site.call(secure).await;
    let cookie = first.headers()[header::SET_COOKIE].to_str().unwrap();
    assert!(cookie.contains("; Secure"));
    let cookie = cookie.split(';').next().unwrap().to_owned();
    let (again, _) = site.post("", "/api/pair", body).await;
    assert_eq!(again, StatusCode::UNPROCESSABLE_ENTITY);

    let overview = read(site.get(&cookie, "/api/overview").await).await;
    assert_eq!(overview["devices"][0]["name"], "Celular");
    let id = overview["device"].as_i64().unwrap();
    let (status, _) = site
        .post(&cookie, &format!("/api/devices/{id}/revoke"), json!({}))
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        site.get(&cookie, "/api/overview").await.status(),
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn a_conversation_is_followed_live_and_resumes_for_a_second_browser() {
    let site = site("talk");
    let cookie = site.paired().await;
    let id = site.talk(&cookie).await;
    let events = site.get(&cookie, &format!("/api/talks/{id}/events")).await;
    let orders = format!("/api/talks/{id}/orders");
    let (status, _) = site
        .post(&cookie, &orders, json!({ "type": "send", "text": "oi" }))
        .await;
    assert_eq!(status, StatusCode::OK);
    follow(events, |value| {
        value["state"] == "ready" && has_answer(value, "eco: oi")
    })
    .await;

    let second = site.get(&cookie, &format!("/api/talks/{id}/events")).await;
    let whole = follow(second, |value| value["total"] == 2).await;
    assert!(has_answer(&whole, "oi") && has_answer(&whole, "eco: oi"));

    let overview = read(site.get(&cookie, "/api/overview").await).await;
    assert_eq!(overview["saved"][0]["session"], "ab-1");
    let (_, same) = site
        .post(
            &cookie,
            "/api/talks",
            json!({ "session": "ab-1", "trust": false }),
        )
        .await;
    assert_eq!(same["id"], id);
}

#[tokio::test]
async fn an_action_waits_for_an_answer_that_only_counts_once() {
    let site = site("permission");
    let cookie = site.paired().await;
    let id = site.talk(&cookie).await;
    let orders = format!("/api/talks/{id}/orders");
    site.post(&cookie, &orders, json!({ "type": "send", "text": "aja" }))
        .await;
    let events = site.get(&cookie, &format!("/api/talks/{id}/events")).await;
    let waiting = follow(events, |value| value["state"] == "waiting").await;
    assert_eq!(waiting["permissions"][0]["detail"], "rm a.txt");
    let answer = json!({ "type": "answer", "id": "r1", "allow": false });
    let (first, _) = site.post(&cookie, &orders, answer.clone()).await;
    let (second, _) = site.post(&cookie, &orders, answer).await;
    assert_eq!((first, second), (StatusCode::OK, StatusCode::CONFLICT));
    let events = site.get(&cookie, &format!("/api/talks/{id}/events")).await;
    follow(events, |value| has_answer(value, "resposta: deny")).await;
}

#[tokio::test]
async fn the_page_never_leaves_its_folder() {
    let site = site("page");
    for path in ["/", "/sessoes/3", "/_app/immutable/a.js"] {
        assert_eq!(site.get("", path).await.status(), StatusCode::OK, "{path}");
    }
    for path in [
        "/../segredo.txt",
        "/%2e%2e/segredo.txt",
        "/_app/../../segredo.txt",
        "/.env",
        "/nada.js",
        "/api/nada",
    ] {
        let status = site.get("", path).await.status();
        assert!(
            [StatusCode::NOT_FOUND, StatusCode::UNAUTHORIZED].contains(&status),
            "{path}: {status}"
        );
    }
    assert!(Path::new(&site.folder).join("segredo.txt").exists());
}

#[tokio::test]
async fn a_card_is_decided_once_and_hides_what_it_should() {
    let site = site("cards");
    let cookie = site.paired().await;
    let id = new_card(&site);
    let path = format!("/api/cards/{id}");

    let card = read(site.get(&cookie, &path).await).await;
    assert_eq!(card["state"], "proposed");
    assert_eq!(card["request"], "Trocar o prazo\n[conteúdo protegido]");
    assert_eq!(card["can_talk"], false);

    let approve = format!("{path}/approve");
    let (first, approved) = site.post(&cookie, &approve, json!({})).await;
    let (second, _) = site.post(&cookie, &approve, json!({})).await;
    assert_eq!((first, second), (StatusCode::OK, StatusCode::CONFLICT));
    assert_eq!(approved["state"], "ready");
    // Delivering or sending back needs a card that stopped, whatever the browser says.
    let (sent_back, _) = site
        .post(
            &cookie,
            &format!("{path}/retry"),
            json!({ "message": "outro" }),
        )
        .await;
    assert_eq!(sent_back, StatusCode::CONFLICT);
    let (early, _) = site
        .post(&cookie, &format!("{path}/delivered"), json!({}))
        .await;
    assert_eq!(early, StatusCode::CONFLICT);
    let (unpaired, _) = site.post("", &format!("{path}/cancel"), json!({})).await;
    assert_eq!(unpaired, StatusCode::UNAUTHORIZED);
    let (cancelled, _) = site
        .post(&cookie, &format!("{path}/cancel"), json!({}))
        .await;
    assert_eq!(cancelled, StatusCode::OK);
    assert_eq!(
        site.get(&cookie, "/api/cards/999").await.status(),
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn customers_are_told_only_what_the_operator_said_is_live() {
    let site = site("news");
    let cookie = site.paired().await;
    let secret = new_card(&site);
    let id = card(&site, "2", "Trocar o prazo");
    let live = format!("/api/cards/{id}/live");
    let wanted = json!({ "audience": "customers", "days": 7, "project": null });
    let (early, _) = site.post(&cookie, &live, json!({ "live": true })).await;
    assert_eq!(early, StatusCode::CONFLICT);
    for id in [secret, id] {
        let from = [TaskState::Proposed];
        site.home
            .store()
            .unwrap()
            .transition(id, &from, TaskState::Delivered, "", now_ms())
            .unwrap();
    }
    let (refused, _) = site.post(&cookie, "/api/news", wanted.clone()).await;
    assert!(refused.is_client_error());

    let (marked, card) = site.post(&cookie, &live, json!({ "live": true })).await;
    assert_eq!(marked, StatusCode::OK);
    assert!(card["live_at_ms"].is_i64());
    let other = format!("/api/cards/{secret}/live");
    site.post(&cookie, &other, json!({ "live": true })).await;
    let (started, _) = site.post(&cookie, "/api/news", wanted).await;
    assert_eq!(started, StatusCode::OK);
    let overview = loop {
        let overview = read(site.get(&cookie, "/api/overview").await).await;
        if overview["writing"]["busy"] == false {
            break overview;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    assert_eq!(overview["writing"]["error"], Value::Null);
    assert_eq!(overview["news"][0]["cards"], json!([id]));
    assert_eq!(overview["news"][0]["withheld"], json!([secret]));
    let path = format!("/api/news/{}", overview["news"][0]["id"]);
    let news = read(site.get(&cookie, &path).await).await;
    assert_eq!(news["text"], "novidade: True");
}

#[tokio::test]
async fn a_research_never_shows_the_project_to_the_web() {
    let site = site("research");
    let cookie = site.paired().await;
    card(&site, "1", "Trocar o prazo");
    let project = site.folder.join("projeto");
    fs::write(project.join("ideias.txt"), "do projeto").unwrap();
    for arguments in [
        &["init", "-q", "-b", "main"][..],
        &["add", "."],
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@e.invalid",
            "commit",
            "-qm",
            "x",
        ],
    ] {
        let git = std::process::Command::new("git")
            .current_dir(&project)
            .args(arguments)
            .status();
        assert!(git.unwrap().success());
    }
    let wanted = json!({ "project": project, "text": "Salvar o carrinho", "research": true });
    let (started, _) = site.post(&cookie, "/api/requests", wanted).await;
    assert_eq!(started, StatusCode::OK);
    let asked = loop {
        let overview = read(site.get(&cookie, "/api/overview").await).await;
        if overview["requests"][0]["answer"].is_string() {
            break overview["requests"][0].clone();
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    assert_eq!(
        asked["answer"],
        "**Vale** https://fonte.invalid/a (link removido)"
    );
    assert_eq!(asked["research"], true);
    assert_eq!(site.home.store().unwrap().list().unwrap().len(), 1);
}

#[tokio::test]
async fn an_agent_is_edited_by_who_saw_its_latest_document() {
    let site = site("agents");
    let cookie = site.paired().await;
    let path = "/api/agents/mutuca";
    let agent = read(site.get(&cookie, path).await).await;
    let change = json!({
        "name": "Mutuca", "stage": "build", "model": " opus ",
        "instructions": "Faça.\r\nConfira.", "seen": agent["document"],
    });
    let (unpaired, _) = site.post("", path, change.clone()).await;
    assert_eq!(unpaired, StatusCode::UNAUTHORIZED);
    let (first, _) = site.post(&cookie, path, change.clone()).await;
    let (second, _) = site.post(&cookie, path, change).await;
    assert_eq!(
        (first, second),
        (StatusCode::OK, StatusCode::UNPROCESSABLE_ENTITY)
    );
    let agent = read(site.get(&cookie, path).await).await;
    assert_eq!(
        (&agent["model"], &agent["instructions"]),
        (&json!("opus"), &json!("Faça.\nConfira."))
    );
    // Without who writes the code there is no team.
    let (alone, _) = site
        .post(
            &cookie,
            "/api/agents/mutuca/remove",
            json!({ "seen": agent["document"] }),
        )
        .await;
    assert_eq!(alone, StatusCode::UNPROCESSABLE_ENTITY);

    let path = "/api/agents/barbeiro";
    let new = json!({ "name": "Barbeiro", "stage": "test", "model": "", "when": "sempre que for noite", "instructions": "Ilumine." });
    let (created, _) = site.post(&cookie, path, new.clone()).await;
    let (twice, _) = site.post(&cookie, path, new).await;
    assert_eq!(
        (created, twice),
        (StatusCode::OK, StatusCode::UNPROCESSABLE_ENTITY)
    );
    let agent = read(site.get(&cookie, path).await).await;
    assert_eq!(agent["when"], "sempre que for noite");
    let seen = json!({ "seen": agent["document"] });
    let (removed, _) = site.post(&cookie, &format!("{path}/remove"), seen).await;
    assert_eq!(removed, StatusCode::OK);
    assert_eq!(
        site.get(&cookie, path).await.status(),
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn evidence_is_only_what_a_browser_cannot_run_and_never_leaves_the_card() {
    let site = site("evidence");
    let cookie = site.paired().await;
    let artifacts = site
        .home
        .data
        .join("coordinator-evidence/task-1/attempt-0/artifacts");
    fs::create_dir_all(&artifacts).unwrap();
    for (name, content) in [
        ("tela.png", "0123456789"),
        (
            "log.txt",
            "ok\nAuthorization: Bearer abcdefghijklmnop1234567890",
        ),
        ("pagina.html", "<script>1</script>"),
        ("figura.svg", "<svg/>"),
    ] {
        fs::write(artifacts.join(name), content).unwrap();
    }
    symlink(site.folder.join("segredo.txt"), artifacts.join("link.txt")).unwrap();
    symlink(&site.folder, artifacts.join("pasta")).unwrap();

    let base = "/api/cards/1/files/attempt-0/artifacts";
    let text = site.get(&cookie, &format!("{base}/log.txt")).await;
    let text = to_bytes(text.into_body(), 1000).await.unwrap();
    assert_eq!(&text[..], "ok\n[conteúdo protegido]".as_bytes());
    for path in [
        "link.txt",
        "pasta/segredo.txt",
        "pagina.html",
        "figura.svg",
        "..%2F..%2F..%2F..%2Fcoordinator.sqlite3",
    ] {
        let status = site.get(&cookie, &format!("{base}/{path}")).await.status();
        assert_eq!(status, StatusCode::NOT_FOUND, "{path}");
    }
    let unpaired = site.get("", &format!("{base}/log.txt")).await;
    assert_eq!(unpaired.status(), StatusCode::UNAUTHORIZED);

    let piece = Request::get(format!("{base}/tela.png"))
        .header(header::HOST, "127.0.0.1:7979")
        .header(header::COOKIE, &cookie)
        .header(header::RANGE, "bytes=2-4")
        .body(Body::empty())
        .unwrap();
    let piece = site.call(piece).await;
    assert_eq!(piece.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(piece.headers()[header::CONTENT_RANGE], "bytes 2-4/10");
    assert_eq!(&to_bytes(piece.into_body(), 100).await.unwrap()[..], b"234");
}

#[tokio::test]
async fn a_card_that_stopped_goes_back_with_the_guidance() {
    let site = site("retry");
    let cookie = site.paired().await;
    let id = stopped_card(&site);
    let path = format!("/api/cards/{id}/retry");
    let secret = json!({ "message": "use Bearer abcdefghijklmnop1234567890" });
    let (refused, _) = site.post(&cookie, &path, secret).await;
    assert_eq!(refused, StatusCode::UNPROCESSABLE_ENTITY);
    let (status, card) = site
        .post(&cookie, &path, json!({ "message": "Use 15 minutos" }))
        .await;
    assert_eq!((status, &card["state"]), (StatusCode::OK, &json!("ready")));
    let guidance = site
        .home
        .data
        .join(format!("coordinator-evidence/task-{id}/feedback.md"));
    assert!(
        fs::read_to_string(guidance)
            .unwrap()
            .contains("Use 15 minutos")
    );
}

#[tokio::test]
async fn a_new_link_points_to_an_address_other_devices_reach() {
    let site = site("link");
    let cookie = site.paired().await;
    let (_, link) = site.post(&cookie, "/api/devices/link", json!({})).await;
    let link = link["link"].as_str().unwrap();
    let code = link
        .strip_prefix("https://casa.ts.net:8446/parear#")
        .unwrap();
    let body = json!({ "code": code, "name": "Outro" });
    let paired = change("https://casa.ts.net:8446", "", "/api/pair", &body);
    assert_eq!(site.call(paired).await.status(), StatusCode::OK);
    let (unpaired, _) = site.post("", "/api/devices/link", json!({})).await;
    assert_eq!(unpaired, StatusCode::UNAUTHORIZED);
}

/// A tracker and its sign-in server. Each refresh token works once.
#[derive(Default)]
struct FakeTracker {
    renewals: u32,
    life: u32,
    comments: BTreeMap<String, String>,
    /// What happens to the next comment.
    next: Option<Trouble>,
}

enum Trouble {
    SavedWithoutAnswer,
    Refused,
}

type Shared = Arc<Mutex<FakeTracker>>;

async fn fake_tracker(life: u32) -> (String, Shared) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let state: Shared = Arc::new(Mutex::new(FakeTracker {
        life,
        ..FakeTracker::default()
    }));
    let resource = json!({
        "resource": format!("{base}/mcp"), "authorization_servers": [base.clone()],
    });
    let servers = json!({
        "issuer": base,
        "authorization_endpoint": format!("{base}/authorize"),
        "token_endpoint": format!("{base}/token"),
    });
    let (tokens, tools) = (Arc::clone(&state), Arc::clone(&state));
    let app = Router::new()
        .route(
            "/.well-known/oauth-protected-resource/mcp",
            get(async move || Json(resource.clone())),
        )
        .route(
            "/.well-known/openid-configuration",
            get(async move || Json(servers.clone())),
        )
        .route(
            "/token",
            post(async move |headers: HeaderMap, Form(form)| token(&tokens, &headers, &form)),
        )
        .route(
            "/mcp",
            post(async move |headers: HeaderMap, Json(call)| mcp(&tools, &headers, &call)),
        );
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (format!("{base}/mcp"), state)
}

fn token(
    state: &Shared,
    headers: &HeaderMap,
    form: &BTreeMap<String, String>,
) -> axum::response::Response {
    let mut state = state.lock().unwrap();
    // `carapana:segredo`.
    assert_eq!(
        headers[header::AUTHORIZATION],
        "Basic Y2FyYXBhbmE6c2VncmVkbw=="
    );
    assert!(form["resource"].ends_with("/mcp"));
    let right = match form["grant_type"].as_str() {
        "authorization_code" => form["code"] == "codigo" && form.contains_key("code_verifier"),
        _ => form["refresh_token"] == format!("renova-{}", state.renewals),
    };
    if !right {
        let error = Json(json!({ "error": "invalid_grant" }));
        return (StatusCode::BAD_REQUEST, error).into_response();
    }
    state.renewals += 1;
    Json(json!({
        "access_token": format!("acesso-{}", state.renewals),
        "refresh_token": format!("renova-{}", state.renewals),
        "token_type": "Bearer",
        "expires_in": state.life,
    }))
    .into_response()
}

fn mcp(state: &Shared, headers: &HeaderMap, call: &Value) -> axum::response::Response {
    let mut state = state.lock().unwrap();
    if headers[header::AUTHORIZATION] != format!("Bearer acesso-{}", state.renewals).as_str() {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let arguments = &call["params"]["arguments"];
    let issue = json!({
        "issue_number": 12, "issue_key": "LOJA-12", "title": "Salvar o carrinho",
    });
    let value = match call["params"]["name"].as_str() {
        None if call["method"] == "notifications/initialized" => {
            return StatusCode::ACCEPTED.into_response();
        }
        None => return Json(json!({ "jsonrpc": "2.0", "id": 1, "result": {} })).into_response(),
        Some("list_projects") => json!({
            "projects": [{ "id": "p1", "project_key": "LOJA", "name": "Loja" }],
            "next_after_project_key": null,
        }),
        Some("search_issues") => json!({ "issues": [issue] }),
        Some("get_issue") => {
            let mut issue = issue;
            issue["description"] = json!("O carrinho some ao fechar a página.");
            issue
        }
        Some("add_comment") => {
            let text = |name: &str| arguments[name].as_str().unwrap().to_owned();
            let trouble = state.next.take();
            if matches!(trouble, Some(Trouble::Refused)) {
                let error = json!({ "code": -32600, "message": "no role" });
                return Json(json!({ "jsonrpc": "2.0", "id": 2, "error": error })).into_response();
            }
            let known = state.comments.entry(text("idempotency_key"));
            assert_eq!(known.or_insert_with(|| text("body")), &text("body"));
            if trouble.is_some() {
                return StatusCode::INTERNAL_SERVER_ERROR.into_response();
            }
            json!({ "comment_id": "c" })
        }
        Some(other) => panic!("{other}"),
    };
    let content = json!([{ "type": "text", "text": value.to_string() }]);
    Json(json!({ "jsonrpc": "2.0", "id": 2, "result": { "content": content } })).into_response()
}

/// Sign in the way a browser would.
async fn signed_in(site: &Site, url: &str) {
    let data = site.home.data.clone();
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let connection = Connection {
        name: "Tracker".into(),
        url: url.into(),
        client_id: "carapana".into(),
        client_secret: "segredo".into(),
        port,
    };
    tokio::task::spawn_blocking(move || {
        connect(&data, connection, |address| {
            assert!(address.contains("code_challenge_method=S256"));
            let state = address.split("state=").nth(1).unwrap();
            let state = state.split('&').next().unwrap().to_owned();
            std::thread::spawn(move || {
                // Another page on this computer cannot finish the sign-in.
                for (state, expected) in [("outro", "só recebe"), (state.as_str(), "Pronto")] {
                    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
                    write!(
                        stream,
                        "GET /callback?code=codigo&state={state} HTTP/1.1\r\n\r\n"
                    )
                    .unwrap();
                    let mut answer = String::new();
                    stream.read_to_string(&mut answer).unwrap();
                    assert!(answer.contains(expected), "{answer}");
                }
            });
        })
        .unwrap();
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn an_issue_becomes_a_card_and_its_delivery_one_approved_comment() {
    let site = site("tracker");
    let cookie = site.paired().await;
    card(&site, "modelo", "x");
    let (status, _) = site
        .post(
            &cookie,
            "/api/tracker/cards",
            json!({ "from": "p1", "number": 12, "project": "/" }),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);

    // Every token is already old, so every request renews it.
    let (url, tracker) = fake_tracker(1).await;
    signed_in(&site, &url).await;
    let file = site.home.data.join("tracker.json");
    assert_eq!(
        fs::metadata(&file).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let overview = read(site.get(&cookie, "/api/overview").await).await;
    assert_eq!(overview["tracker"], "Tracker");
    assert!(!overview.to_string().contains("acesso-"));
    let projects = read(site.get(&cookie, "/api/tracker/projects").await).await;
    assert_eq!(projects["projects"][0]["key"], "LOJA");

    let wanted = json!({ "from": "p1", "number": 12, "project": site.folder.join("projeto") });
    let (status, made) = site
        .post(&cookie, "/api/tracker/cards", wanted.clone())
        .await;
    assert_eq!(status, StatusCode::OK, "{made}");
    let id = made["id"].as_i64().unwrap();
    let (_, again) = site.post(&cookie, "/api/tracker/cards", wanted).await;
    assert_eq!(again["id"], id);
    let task = site.home.store().unwrap().get(id).unwrap();
    assert_eq!(task.state, TaskState::Proposed);
    assert_eq!(task.spec.request, "O carrinho some ao fechar a página.");
    assert_eq!(task.spec.checks, ["make check"]);
    let found = "/api/tracker/issues?project=p1&query=carrinho";
    let found = read(site.get(&cookie, found).await).await;
    assert_eq!(found["issues"][0]["card"], "proposed");

    let comment = format!("/api/cards/{id}/comment");
    let text = json!({ "text": "Entregue: salva\u{200b} o carrinho" });
    let (early, _) = site.post(&cookie, &comment, text.clone()).await;
    assert_eq!(early, StatusCode::CONFLICT);
    let from = [TaskState::Proposed];
    let mut store = site.home.store().unwrap();
    store
        .transition(id, &from, TaskState::Delivered, "x", now_ms())
        .unwrap();
    let shown = async || {
        let card = read(site.get(&cookie, &format!("/api/cards/{id}")).await).await;
        card["issue"]["comment"].clone()
    };
    assert_eq!(shown().await["text"], "Entregue: Salvar o carrinho");

    // A refusal wrote nothing, so another text is accepted.
    tracker.lock().unwrap().next = Some(Trouble::Refused);
    let other = json!({ "text": "Outro texto" });
    let (refused, _) = site.post(&cookie, &comment, other.clone()).await;
    assert_eq!(refused, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(shown().await["unknown"], false);

    // Without an answer the text stays, and trying again does not write it twice.
    tracker.lock().unwrap().next = Some(Trouble::SavedWithoutAnswer);
    let (lost, _) = site.post(&cookie, &comment, text.clone()).await;
    assert_eq!(lost, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(shown().await["unknown"], true);
    let (changed, _) = site.post(&cookie, &comment, other).await;
    assert_eq!(changed, StatusCode::CONFLICT);
    let kept = json!({ "text": shown().await["text"] });
    assert_ne!(kept, text);
    let (sent, answer) = site.post(&cookie, &comment, kept).await;
    assert_eq!(sent, StatusCode::OK, "{answer}");
    assert!(shown().await["sent_at_ms"].is_i64());
    let (twice, _) = site.post(&cookie, &comment, text).await;
    assert_eq!(twice, StatusCode::CONFLICT);
    let comments = tracker.lock().unwrap().comments.clone();
    assert_eq!(
        comments.values().collect::<Vec<_>>(),
        ["Entregue: salva\u{200b} o carrinho"]
    );
}

#[tokio::test]
async fn a_sign_in_that_ended_says_how_to_connect_again() {
    let site = site("tracker-ended");
    let (url, tracker) = fake_tracker(1).await;
    signed_in(&site, &url).await;
    // The refresh token was used somewhere else.
    tracker.lock().unwrap().renewals = 9;
    let data = site.home.data.clone();
    let result =
        tokio::task::spawn_blocking(move || Tracker::open(&data).unwrap().unwrap().projects())
            .await
            .unwrap();
    assert!(matches!(result, Err(TrackerError::SignIn)), "{result:?}");
    assert!(Tracker::disconnect(&site.home.data).unwrap());
    assert!(Tracker::open(&site.home.data).unwrap().is_none());
}
