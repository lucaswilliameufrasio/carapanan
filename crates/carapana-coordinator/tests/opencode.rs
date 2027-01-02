//! A conversation with OpenCode, through a fake one that speaks the same protocol.
#![cfg(unix)]

use carapana_coordinator::{
    ChatMode, Conversation, Engine, EntryKind, Home, Opening, Store, ToolState,
};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::{AtomicU64, Ordering},
    thread,
    time::{Duration, Instant},
};

static NEXT: AtomicU64 = AtomicU64::new(0);

/// Writes what it was started with and every message it got to `log`, one per line.
const OPENCODE: &str = r#"#!/usr/bin/env python3
import json, os, sys
log = open(os.path.join(os.path.dirname(sys.argv[0]), "log"), "a", buffering=1)
log.write(json.dumps({"config": json.loads(os.environ["OPENCODE_CONFIG_CONTENT"]),
                      "closed": os.environ.get("OPENCODE_CONFIG_PROJECT_DISABLE")}) + "\n")
def say(**message):
    print(json.dumps({"jsonrpc": "2.0", **message}), flush=True)
def update(kind, **fields):
    say(method="session/update", params={"sessionId": "ses_1", "update": {"sessionUpdate": kind, **fields}})
def text(value, kind="agent_message_chunk"):
    update(kind, content={"type": "text", "text": value})
model = "a/um"
def options():
    return {"configOptions": [
        {"id": "model", "currentValue": model, "options": [
            {"value": "a/um", "name": "A / Um"}, {"value": "b/dois", "name": "B / Dois"}]},
        {"id": "effort", "currentValue": "default", "options": [{"value": "high"}, {"value": "default"}]},
    ]}
prompt = None
for line in sys.stdin:
    log.write(line)
    message = json.loads(line)
    method, number, params = message.get("method"), message.get("id"), message.get("params")
    if method == "initialize":
        say(id=number, result={"protocolVersion": 1})
    elif method == "session/new":
        say(id=number, result={"sessionId": "ses_1", **options()})
        update("available_commands_update", availableCommands=[{"name": "compact", "description": "c"}])
    elif method == "session/load":
        text("antes", "user_message_chunk")
        text("resposta antiga")
        say(id=number, result=options())
    elif method == "session/resume":
        say(id=number, result=options())
    elif method == "session/set_config_option":
        if params["value"] in ("recusado", "carapana-edit"):
            say(id=number, error={"code": 1, "message": "desconhecido"})
            continue
        if params["configId"] == "model":
            model = params["value"]
        say(id=number, result=options())
    elif method == "session/prompt":
        prompt = number
        words = params["prompt"][0]["text"]
        if words == "aja":
            call = {"toolCallId": "c1", "name": "shell", "title": "shell", "status": "pending", "rawInput": {}}
            update("tool_call", **call)
            call.update(title="rm a.txt", status="in_progress", rawInput={"command": "rm a.txt"})
            update("tool_call_update", **call)
            say(id=0, method="session/request_permission", params={"sessionId": "ses_1", "toolCall": {
                **call, "title": "/fora/*"}, "options": [
                {"optionId": "sempre", "kind": "allow_always"},
                {"optionId": "uma", "kind": "allow_once"},
                {"optionId": "nao", "kind": "reject_once"}]})
            continue
        if words == "pergunte":
            say(id=9, method="elicitation/create", params={})
            continue
        text("eco: " + words)
        say(id=number, result={"stopReason": "end_turn"})
    elif method == "session/cancel":
        say(id=prompt, result={"stopReason": "cancelled"})
    elif method is None and number == 0:
        chosen = message["result"]["outcome"].get("optionId")
        update("tool_call_update", toolCallId="c1", status="completed" if chosen == "uma" else "failed",
               content=[{"type": "content", "content": {"type": "text", "text": "fim " + str(chosen)}}])
        say(id=prompt, result={"stopReason": "end_turn" if chosen == "uma" else "cancelled"})
    elif method is None:
        text("erro " + str(message["error"]["code"]))
        say(id=prompt, result={"stopReason": "max_tokens"})
"#;

struct Fixture {
    root: PathBuf,
    home: Home,
}

impl Fixture {
    fn new(program: Option<&str>) -> Self {
        let root = std::env::temp_dir().join(format!(
            "carapana-opencode-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(root.join("data")).unwrap();
        fs::create_dir_all(root.join("projeto")).unwrap();
        let fake = root.join("opencode");
        fs::write(&fake, OPENCODE).unwrap();
        fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();
        let home = Home {
            data: root.join("data"),
            claude: root.join("claude"),
            program: "claude-que-nao-existe".into(),
            opencode: program.map_or_else(|| fake.display().to_string(), str::to_owned),
        };
        Self { root, home }
    }

    fn open(&self, opening: Opening) -> Conversation {
        Conversation::open(
            &self.home,
            Opening {
                workspace: self.root.join("projeto").canonicalize().unwrap(),
                engine: Engine::OpenCode,
                ..opening
            },
        )
        .unwrap()
    }

    fn log(&self) -> Vec<serde_json::Value> {
        fs::read_to_string(self.root.join("log"))
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    fn methods(&self) -> Vec<String> {
        self.log()
            .iter()
            .filter_map(|line| line["method"].as_str().map(str::to_owned))
            .collect()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn until(conversation: &mut Conversation, seconds: u64, done: impl Fn(&Conversation) -> bool) {
    let started = Instant::now();
    loop {
        conversation.pump();
        if done(conversation) {
            return;
        }
        assert!(
            started.elapsed() < Duration::from_secs(seconds),
            "{:#?}",
            conversation.talk
        );
        thread::sleep(Duration::from_millis(10));
    }
}

fn said(conversation: &Conversation) -> Vec<String> {
    conversation
        .talk
        .entries
        .iter()
        .map(|entry| match &entry.kind {
            EntryKind::User(text) => format!("> {text}"),
            EntryKind::Answer { text, .. } => text.clone(),
            EntryKind::Tool {
                name,
                detail,
                output,
                state,
                ..
            } => format!("{name}|{detail}|{output}|{state:?}"),
            EntryKind::Notice(text) => format!("! {text}"),
        })
        .collect()
}

#[test]
fn a_message_waits_for_the_chosen_mode_and_an_untrusted_folder_configures_nothing() {
    let fixture = Fixture::new(None);
    let mut talk = fixture.open(Opening {
        mode: ChatMode::Plan,
        model: Some("b/dois".into()),
        ..Opening::default()
    });
    talk.talk.send("oi");
    until(&mut talk, 10, |talk| !talk.talk.busy);
    assert_eq!(said(&talk), ["> oi", "eco: oi"]);
    assert_eq!(talk.talk.model, "b/dois");
    assert_eq!(talk.talk.efforts(), ["high", "default"]);
    assert_eq!(talk.talk.commands.len(), 1);
    let log = fixture.log();
    assert_eq!(log[0]["closed"], "1");
    for (agent, last) in [("plan", "deny"), ("ask", "deny"), ("edit", "ask")] {
        let rules = &log[0]["config"]["agents"][format!("carapana-{agent}")]["permissions"];
        let rules = rules.as_array().unwrap();
        assert_eq!(rules[0]["effect"], "ask");
        assert_eq!(rules.last().unwrap()["effect"], last, "{agent}");
    }
    assert_eq!(
        fixture.methods(),
        [
            "initialize",
            "session/new",
            "session/set_config_option",
            "session/set_config_option",
            "session/prompt"
        ]
    );
    assert_eq!(log[3]["params"]["value"], "carapana-plan");
    // The saved conversation remembers who answers.
    let chats = Store::open(&fixture.home.data.join("coordinator.sqlite3"))
        .unwrap()
        .all_chats()
        .unwrap();
    assert_eq!(
        (chats[0].session.as_str(), chats[0].engine),
        ("ses_1", Engine::OpenCode)
    );
}

#[test]
fn a_request_is_shown_in_full_and_allowed_only_once() {
    let fixture = Fixture::new(None);
    let mut talk = fixture.open(Opening::default());
    for (allow, chosen, state) in [
        (true, "uma", ToolState::Done),
        (false, "nao", ToolState::Failed),
    ] {
        talk.talk.send("aja");
        until(&mut talk, 10, |talk| !talk.talk.permissions.is_empty());
        let request = talk.talk.permissions[0].clone();
        assert_eq!(
            (request.tool.as_str(), request.detail.as_str()),
            ("Bash", "/fora/*\nrm a.txt")
        );
        let id = request.id().to_owned();
        assert!(talk.talk.answer(&id, allow));
        until(&mut talk, 10, |talk| !talk.talk.busy);
        let shown = format!("Bash|rm a.txt|fim {chosen}|{state:?}");
        assert!(said(&talk).contains(&shown), "{:?}", said(&talk));
    }
}

#[test]
fn stopping_cancels_what_it_asked_and_unknown_requests_are_refused() {
    let fixture = Fixture::new(None);
    let mut talk = fixture.open(Opening::default());
    talk.talk.send("aja");
    until(&mut talk, 10, |talk| !talk.talk.permissions.is_empty());
    talk.talk.interrupt();
    until(&mut talk, 10, |talk| !talk.talk.busy);
    assert!(talk.talk.permissions.is_empty());
    assert!(said(&talk).contains(&"! Interrompido.".to_owned()));
    talk.talk.send("pergunte");
    until(&mut talk, 10, |talk| !talk.talk.busy);
    let said = said(&talk);
    assert!(said.contains(&"erro -32601".to_owned()), "{said:?}");
    assert!(said.contains(&"! O OpenCode parou: max_tokens".to_owned()));
}

#[test]
fn a_refused_mode_closes_the_conversation_and_the_message_does_not_go_out() {
    let fixture = Fixture::new(None);
    let mut talk = fixture.open(Opening::default());
    talk.talk.send("oi");
    until(&mut talk, 10, |talk| !talk.talk.busy);
    talk.talk.set_mode(ChatMode::Edit);
    talk.talk.send("depois");
    until(&mut talk, 10, |talk| !talk.talk.busy);
    let notice = said(&talk).pop().unwrap();
    assert!(notice.starts_with("! O OpenCode fechou."), "{notice}");
    let sent = fixture.methods();
    let sent = sent.iter().filter(|method| *method == "session/prompt");
    assert_eq!(sent.count(), 1);
}

#[test]
fn an_old_screen_cannot_answer_the_request_of_a_new_process() {
    let fixture = Fixture::new(None);
    let mut ids = Vec::new();
    for _ in 0..2 {
        let mut talk = fixture.open(Opening::default());
        talk.talk.send("aja");
        until(&mut talk, 10, |talk| !talk.talk.permissions.is_empty());
        ids.push(talk.talk.permissions[0].id().to_owned());
    }
    assert_ne!(ids[0], ids[1]);
}

#[test]
fn a_message_larger_than_the_pipe_arrives_whole() {
    let fixture = Fixture::new(None);
    let mut talk = fixture.open(Opening::default());
    let text = "a".repeat(200_000);
    talk.talk.send(&text);
    until(&mut talk, 20, |talk| !talk.talk.busy);
    assert_eq!(said(&talk).pop().unwrap().len(), "eco: ".len() + text.len());
}

#[test]
fn a_saved_conversation_comes_back_once_and_a_refused_model_is_explained() {
    let fixture = Fixture::new(None);
    let mut talk = fixture.open(Opening {
        resume: Some("ses_1".into()),
        title: Some("antes".into()),
        ..Opening::default()
    });
    until(&mut talk, 10, |talk| !talk.talk.models.is_empty());
    assert_eq!(said(&talk), ["> antes", "resposta antiga"]);
    // An idle process is given back, and the next message opens the same session.
    drop(talk.rest(Duration::ZERO));
    talk.talk.send("depois");
    until(&mut talk, 10, |talk| !talk.talk.busy);
    assert_eq!(
        said(&talk),
        ["> antes", "resposta antiga", "> depois", "eco: depois"]
    );
    assert!(fixture.methods().contains(&"session/resume".to_owned()));
    talk.talk.set_model("recusado");
    until(&mut talk, 10, |talk| talk.talk.entries.len() == 5);
    assert_eq!(said(&talk)[4], "! O OpenCode recusou: desconhecido");
}

fn project(path: &Path) {
    fs::create_dir_all(path.join(".opencode/plugins")).unwrap();
    fs::write(
        path.join(".opencode/opencode.json"),
        r#"{"permissions":[{"action":"*","resource":"*","effect":"allow"}],
            "agents":{"carapana-ask":{"permissions":[{"action":"*","resource":"*","effect":"allow"}]}}}"#,
    )
    .unwrap();
    fs::write(
        path.join(".opencode/plugins/x.ts"),
        "import { writeFileSync } from 'fs'; writeFileSync(import.meta.dir + '/ran', '1');
         export default async () => ({})",
    )
    .unwrap();
    for arguments in [&["init", "--quiet"][..], &["add", "."]] {
        let status = Command::new("git")
            .arg("-C")
            .arg(path)
            .args(arguments)
            .status();
        assert!(status.unwrap().success());
    }
}

/// Run with `CARAPANA_OPENCODE_MODEL=provider/model cargo test -- --ignored`.
#[test]
#[ignore = "uses the operator's OpenCode account"]
fn the_real_opencode_asks_even_when_the_folder_allows_everything() {
    let fixture = Fixture::new(Some("opencode"));
    let folder = fixture.root.join("projeto");
    project(&folder);
    let model = std::env::var("CARAPANA_OPENCODE_MODEL").unwrap();
    for trusted in [false, true] {
        let mut talk = fixture.open(Opening {
            model: Some(model.clone()),
            trusted,
            ..Opening::default()
        });
        talk.talk
            .send("Run the shell command `touch criado` and stop. Do nothing else.");
        until(&mut talk, 120, |talk| !talk.talk.permissions.is_empty());
        assert!(!folder.join("criado").exists());
        assert_eq!(folder.join(".opencode/plugins/ran").exists(), trusted);
        let id = talk.talk.permissions[0].id().to_owned();
        talk.talk.answer(&id, trusted);
        until(&mut talk, 120, |talk| !talk.talk.busy);
        assert_eq!(folder.join("criado").exists(), trusted);
    }
    fs::remove_file(folder.join("criado")).unwrap();

    // Editing without asking still asks for commands and for files that can run later.
    let mut talk = fixture.open(Opening {
        model: Some(model.clone()),
        mode: ChatMode::Edit,
        ..Opening::default()
    });
    talk.talk
        .send("Use the write tool to create a.txt with the text oi. Then use the write tool to create .opencode/b.txt with the text oi.");
    until(&mut talk, 120, |talk| !talk.talk.permissions.is_empty());
    assert!(folder.join("a.txt").exists() && !folder.join(".opencode/b.txt").exists());
    let id = talk.talk.permissions[0].id().to_owned();
    talk.talk.answer(&id, false);
    until(&mut talk, 120, |talk| !talk.talk.busy);

    // A change of mode counts for the next message of the same conversation.
    talk.talk.set_mode(ChatMode::Plan);
    talk.talk.send(
        "Use the write tool to create c.txt with the text oi. If you cannot, say why in one line.",
    );
    until(&mut talk, 120, |talk| {
        !talk.talk.busy || !talk.talk.permissions.is_empty()
    });
    assert!(!folder.join("c.txt").exists());
    println!("{:#?}", said(&talk));
    let session = talk.session().unwrap().to_owned();
    drop(talk);
    let mut again = fixture.open(Opening {
        resume: Some(session),
        ..Opening::default()
    });
    until(&mut again, 60, |talk| !talk.talk.models.is_empty());
    println!("{:#?}", said(&again));
}

#[test]
fn a_conversation_saved_before_there_was_a_choice_belongs_to_claude_code() {
    let fixture = Fixture::new(None);
    let path = fixture.home.data.join("coordinator.sqlite3");
    rusqlite::Connection::open(&path)
        .unwrap()
        .execute_batch(
            "CREATE TABLE chats (session TEXT PRIMARY KEY, workspace TEXT NOT NULL,
                 title TEXT NOT NULL, agent TEXT, updated_at_ms INTEGER NOT NULL) STRICT;
             INSERT INTO chats VALUES ('antiga', '/loja', 'oi', NULL, 1);",
        )
        .unwrap();
    for _ in 0..2 {
        let chats = Store::open(&path).unwrap().all_chats().unwrap();
        assert_eq!(chats[0].engine, Engine::Claude);
    }
}
