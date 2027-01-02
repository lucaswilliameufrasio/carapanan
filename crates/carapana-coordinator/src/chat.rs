//! A live conversation with the unmodified Claude Code binary, over its streaming JSON protocol.

use crate::{CoordinatorError, agent::ClaudeExecutor, git::git};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Read, Write},
    os::unix::process::CommandExt,
    path::{Path, PathBuf},
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    sync::{
        Arc, Mutex, PoisonError,
        mpsc::{self, Receiver, Sender},
    },
    thread,
    time::{Duration, Instant},
};

const MAX_LINE_BYTES: u64 = 32 * 1024 * 1024;
const MAX_TOOL_OUTPUT_CHARS: usize = 4_000;
const CLOSE_TIMEOUT: Duration = Duration::from_secs(2);

/// What the agent may do without asking.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChatMode {
    /// Reads and plans. Changes nothing.
    Plan,
    /// Asks before changing a file or running a command.
    #[default]
    Ask,
    /// Changes files in the workspace without asking. Still asks before other commands.
    Edit,
}

impl ChatMode {
    fn wire(self) -> &'static str {
        match self {
            Self::Plan => "plan",
            Self::Ask => "default",
            Self::Edit => "acceptEdits",
        }
    }

    fn from_wire(name: &str) -> Option<Self> {
        match name {
            "plan" => Some(Self::Plan),
            "default" | "manual" => Some(Self::Ask),
            "acceptEdits" => Some(Self::Edit),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct ChatOptions {
    pub workspace: PathBuf,
    pub mode: ChatMode,
    pub model: Option<String>,
    pub effort: Option<String>,
    /// Session to continue.
    pub resume: Option<String>,
    /// The agent's instructions, added to those of Claude Code.
    pub instructions: Option<String>,
    /// The document those instructions come from.
    pub instructions_file: Option<PathBuf>,
    /// Send again what was said in the session. Only OpenCode needs this: it keeps its own history.
    pub replay: bool,
    /// Load instructions, settings, hooks and MCP servers that live in the workspace. They can run
    /// commands without asking, so this is only for a workspace the operator trusts.
    pub trust_workspace: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Model {
    pub value: String,
    /// The full model name behind an alias.
    pub resolved: String,
    pub name: String,
    pub description: String,
    pub efforts: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SlashCommand {
    pub name: String,
    pub description: String,
}

/// An action that waits for the operator.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Permission {
    id: String,
    input: Value,
    pub tool: String,
    /// The command, path or plan, in full.
    pub detail: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChatEvent {
    Ready {
        models: Vec<Model>,
        commands: Vec<SlashCommand>,
    },
    Session {
        id: String,
        model: String,
    },
    Mode(ChatMode),
    Model(String),
    /// A message the operator sent. Only the history of a session has these.
    User(String),
    /// More text of the current answer.
    Text(String),
    TextEnded,
    Tool {
        id: String,
        name: String,
        detail: String,
    },
    ToolEnded {
        id: String,
        failed: bool,
        output: String,
    },
    Permission(Permission),
    /// The agent no longer needs this answer.
    PermissionWithdrawn(String),
    /// Share of the plan already used, from 0 to 100.
    Quota {
        five_hours: u8,
        seven_days: u8,
    },
    TurnEnded {
        interrupted: bool,
        error: Option<String>,
    },
    /// A request such as changing the model was refused.
    Refused(String),
    /// The process ended. The text is the end of its error output.
    Closed(String),
}

impl Permission {
    /// A request without the input to send back, for screens under test.
    pub fn new(id: &str, tool: &str, detail: &str) -> Self {
        Self {
            id: id.to_owned(),
            input: Value::Null,
            tool: tool.to_owned(),
            detail: detail.to_owned(),
        }
    }

    pub fn id(&self) -> &str {
        &self.id
    }
}

/// Which program answers.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Engine {
    #[default]
    Claude,
    OpenCode,
}

impl Engine {
    pub fn name(self) -> &'static str {
        match self {
            Self::Claude => "Claude Code",
            Self::OpenCode => "OpenCode",
        }
    }

    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::OpenCode => "opencode",
        }
    }

    pub(crate) fn parse(name: &str) -> Option<Self> {
        [Self::Claude, Self::OpenCode]
            .into_iter()
            .find(|engine| engine.as_str() == name)
    }
}

/// The input of an agent, one JSON message per line. A thread writes, so an agent that is slow to
/// read never stops who is reading it.
#[derive(Clone)]
pub(crate) struct Input(Arc<Mutex<Option<Sender<Vec<u8>>>>>);

impl Input {
    pub(crate) fn write(&self, message: &Value) -> Result<(), CoordinatorError> {
        let mut line = serde_json::to_vec(message)?;
        line.push(b'\n');
        let input = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        input
            .as_ref()
            .and_then(|input| input.send(line).ok())
            .ok_or_else(|| CoordinatorError::refused("the conversation is closed"))
    }

    fn new(stdin: Option<ChildStdin>) -> Self {
        let (sender, lines) = mpsc::channel::<Vec<u8>>();
        thread::spawn(move || {
            let Some(mut stdin) = stdin else { return };
            for line in lines {
                if stdin.write_all(&line).and_then(|()| stdin.flush()).is_err() {
                    return;
                }
            }
        });
        Self(Arc::new(Mutex::new(Some(sender))))
    }
}

/// A process that talks in JSON lines. Dropping it ends it and everything it started.
pub(crate) struct Process {
    child: Child,
    input: Input,
}

impl Process {
    pub(crate) fn start(
        command: &mut Command,
        program: &str,
        sender: Sender<ChatEvent>,
        mut read: impl FnMut(&Input, &Value) -> Vec<ChatEvent> + Send + 'static,
    ) -> Result<Self, CoordinatorError> {
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0)
            .spawn()
            .map_err(|error| {
                CoordinatorError::refused(format!("could not start {program}: {error}"))
            })?;
        let input = Input::new(child.stdin.take());
        if let (Some(stdout), Some(stderr)) = (child.stdout.take(), child.stderr.take()) {
            let errors = thread::spawn(move || {
                let mut text = Vec::new();
                let mut stderr = BufReader::new(stderr);
                let mut line = Vec::new();
                while matches!(stderr.read_until(b'\n', &mut line), Ok(read) if read > 0) {
                    text.append(&mut line);
                    let excess = text.len().saturating_sub(2_000);
                    text.drain(..excess);
                }
                String::from_utf8_lossy(&text).trim().to_owned()
            });
            let replies = input.clone();
            thread::spawn(move || {
                read_events(stdout, &sender, |message| read(&replies, message));
                let _ = sender.send(ChatEvent::Closed(errors.join().unwrap_or_default()));
            });
        }
        Ok(Self { child, input })
    }

    pub(crate) fn input(&self) -> &Input {
        &self.input
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        // Closing its input lets the agent save the session and leave by itself. If the writer is
        // stuck, ending the process frees it.
        let input = self
            .input
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        drop(input);
        let started = Instant::now();
        while started.elapsed() < CLOSE_TIMEOUT && matches!(self.child.try_wait(), Ok(None)) {
            thread::sleep(Duration::from_millis(20));
        }
        let group = rustix::process::Pid::from_child(&self.child);
        // The group can outlive its leader; a missing group is the expected case.
        let _ = rustix::process::kill_process_group(group, rustix::process::Signal::KILL);
        let _ = self.child.wait();
    }
}

/// One Claude Code process. Dropping it ends the process and everything it started.
pub struct ClaudeChat {
    process: Process,
    events: Receiver<ChatEvent>,
    requests: u64,
}

impl ClaudeChat {
    pub fn start(
        executor: &ClaudeExecutor,
        options: &ChatOptions,
    ) -> Result<Self, CoordinatorError> {
        let mut command = executor.command();
        command
            .current_dir(&options.workspace)
            .args(["--print", "--verbose", "--include-partial-messages"])
            .args(["--input-format", "stream-json"])
            .args(["--output-format", "stream-json"])
            .args(["--permission-prompt-tool", "stdio"])
            .args(["--permission-mode", options.mode.wire()])
            // Its questions come as text, which this conversation can show and answer.
            .args(["--disallowedTools", "AskUserQuestion"])
            .arg("--setting-sources")
            .arg(if options.trust_workspace {
                "user,project,local"
            } else {
                "user"
            })
            // A background command could speak after the turn ended.
            .env("CLAUDE_CODE_DISABLE_BACKGROUND_TASKS", "1");
        for (flag, value) in [
            ("--model", &options.model),
            ("--effort", &options.effort),
            ("--resume", &options.resume),
            ("--append-system-prompt", &options.instructions),
        ] {
            if let Some(value) = value {
                // One argument, so a value can never be read as another flag.
                command.arg(format!("{flag}={value}"));
            }
        }
        let (sender, events) = mpsc::channel();
        let process = Process::start(&mut command, &executor.program, sender, |_, message| {
            translate(message)
        })?;
        let mut chat = Self {
            process,
            events,
            requests: 0,
        };
        chat.request(json!({ "subtype": "initialize" }))?;
        Ok(chat)
    }

    /// The next event that already arrived.
    pub fn poll(&self) -> Option<ChatEvent> {
        self.events.try_recv().ok()
    }

    pub fn send(&mut self, text: &str) -> Result<(), CoordinatorError> {
        self.write(&json!({ "type": "user", "message": { "role": "user", "content": text } }))
    }

    pub fn answer(&mut self, permission: &Permission, allow: bool) -> Result<(), CoordinatorError> {
        let response = if allow {
            json!({ "behavior": "allow", "updatedInput": permission.input })
        } else {
            json!({
                "behavior": "deny",
                "message": "The operator denied this action. Do not try it another way; \
                            say what you need and wait.",
            })
        };
        self.write(&json!({
            "type": "control_response",
            "response": {
                "subtype": "success",
                "request_id": permission.id,
                "response": response,
            },
        }))
    }

    pub fn interrupt(&mut self) -> Result<(), CoordinatorError> {
        self.request(json!({ "subtype": "interrupt" }))
    }

    pub fn set_mode(&mut self, mode: ChatMode) -> Result<(), CoordinatorError> {
        self.request(json!({ "subtype": "set_permission_mode", "mode": mode.wire() }))
    }

    pub fn set_model(&mut self, model: &str) -> Result<(), CoordinatorError> {
        self.request(json!({ "subtype": "set_model", "model": model }))
    }

    fn request(&mut self, request: Value) -> Result<(), CoordinatorError> {
        self.requests += 1;
        let id = format!("carapana-{}", self.requests);
        self.write(&json!({ "type": "control_request", "request_id": id, "request": request }))
    }

    fn write(&mut self, message: &Value) -> Result<(), CoordinatorError> {
        self.process.input().write(message)
    }
}

fn read_events(
    stdout: ChildStdout,
    sender: &Sender<ChatEvent>,
    mut read: impl FnMut(&Value) -> Vec<ChatEvent>,
) {
    let mut reader = BufReader::new(stdout);
    let mut line = Vec::new();
    loop {
        line.clear();
        match reader
            .by_ref()
            .take(MAX_LINE_BYTES)
            .read_until(b'\n', &mut line)
        {
            Ok(read) if read > 0 => {}
            _ => return,
        }
        let Ok(message) = serde_json::from_slice::<Value>(&line) else {
            continue;
        };
        for event in read(&message) {
            if sender.send(event).is_err() {
                return;
            }
        }
    }
}

pub(crate) fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_owned()
}

pub(crate) fn array(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

/// Everything here came from a model or a tool. It is shown, never executed.
fn translate(message: &Value) -> Vec<ChatEvent> {
    // Work delegated to a subagent reports back through the tool that started it.
    if message["parent_tool_use_id"].is_string() {
        return Vec::new();
    }
    match message["type"].as_str() {
        Some("system") => {
            let mode = message["permissionMode"]
                .as_str()
                .and_then(ChatMode::from_wire)
                .map(ChatEvent::Mode);
            let session = (message["subtype"] == "init").then(|| ChatEvent::Session {
                id: text(&message["session_id"]),
                model: text(&message["model"]),
            });
            session.into_iter().chain(mode).collect()
        }
        Some("stream_event") => {
            let event = &message["event"];
            match event["delta"]["text"].as_str() {
                Some(text) if event["type"] == "content_block_delta" => {
                    vec![ChatEvent::Text(text.to_owned())]
                }
                _ => Vec::new(),
            }
        }
        Some("assistant") => array(&message["message"]["content"])
            .iter()
            .filter_map(|block| match block["type"].as_str() {
                Some("text") => Some(ChatEvent::TextEnded),
                Some("tool_use") => Some(ChatEvent::Tool {
                    id: text(&block["id"]),
                    name: text(&block["name"]),
                    detail: tool_detail(&block["input"]),
                }),
                _ => None,
            })
            .collect(),
        Some("user") => array(&message["message"]["content"])
            .iter()
            .filter(|block| block["type"] == "tool_result")
            .map(|block| ChatEvent::ToolEnded {
                id: text(&block["tool_use_id"]),
                failed: block["is_error"] == true,
                output: tool_output(&block["content"]),
            })
            .collect(),
        Some("control_request") if message["request"]["subtype"] == "can_use_tool" => {
            let request = &message["request"];
            vec![ChatEvent::Permission(Permission {
                id: text(&message["request_id"]),
                tool: text(&request["tool_name"]),
                detail: tool_detail(&request["input"]),
                input: request["input"].clone(),
            })]
        }
        Some("control_cancel_request") => {
            vec![ChatEvent::PermissionWithdrawn(text(&message["request_id"]))]
        }
        Some("control_response") => control_response(&message["response"]),
        Some("rate_limit_event") => {
            let windows = &message["rate_limit_info"]["unifiedWindows"];
            let used = |name: &str| {
                windows[name]["utilization"]
                    .as_f64()
                    .map(|share| (share * 100.0).clamp(0.0, 100.0).round() as u8)
            };
            used("five_hour")
                .zip(used("seven_day"))
                .map(|(five_hours, seven_days)| ChatEvent::Quota {
                    five_hours,
                    seven_days,
                })
                .into_iter()
                .collect()
        }
        Some("result") => {
            let interrupted = message["terminal_reason"]
                .as_str()
                .is_some_and(|reason| reason.starts_with("aborted"));
            // `subtype` stays "success" on an API error, so `is_error` decides.
            let error = (message["is_error"] == true && !interrupted).then(|| {
                message["result"]
                    .as_str()
                    .or(message["errors"][0].as_str())
                    .or(message["subtype"].as_str())
                    .unwrap_or("unknown error")
                    .to_owned()
            });
            vec![ChatEvent::TurnEnded { interrupted, error }]
        }
        _ => Vec::new(),
    }
}

fn control_response(response: &Value) -> Vec<ChatEvent> {
    if response["subtype"] == "error" {
        return vec![ChatEvent::Refused(text(&response["error"]))];
    }
    let response = &response["response"];
    if let Some(model) = response["model"].as_str() {
        return vec![ChatEvent::Model(model.to_owned())];
    }
    if !response["models"].is_array() {
        return Vec::new();
    }
    vec![ChatEvent::Ready {
        models: array(&response["models"])
            .iter()
            .map(|model| Model {
                value: text(&model["value"]),
                resolved: text(&model["resolvedModel"]),
                name: text(&model["displayName"]),
                description: text(&model["description"]),
                efforts: array(&model["supportedEffortLevels"])
                    .iter()
                    .map(text)
                    .collect(),
            })
            .collect(),
        commands: array(&response["commands"])
            .iter()
            .map(|command| SlashCommand {
                name: text(&command["name"]),
                description: text(&command["description"]),
            })
            .collect(),
    }]
}

/// A tool's input as a person reads it. Nothing is cut or left out, because the operator decides on
/// this text; only the description the model wrote for its own command is skipped.
pub(crate) fn tool_detail(input: &Value) -> String {
    let Some(fields) = input.as_object() else {
        return String::new();
    };
    let mut lines = Vec::new();
    for field in ["command", "plan", "file_path"] {
        lines.extend(input[field].as_str().map(str::to_owned));
    }
    let known = !lines.is_empty();
    for (field, sign) in [("old_string", '-'), ("new_string", '+'), ("content", '+')] {
        let text = input[field].as_str().unwrap_or_default();
        lines.extend(text.lines().map(|line| format!("{sign} {line}")));
    }
    if let (false, 1, Some(Value::String(value))) = (known, fields.len(), fields.values().next()) {
        return value.clone();
    }
    for (field, value) in fields {
        let shown = match field.as_str() {
            "command" | "plan" | "file_path" | "old_string" | "new_string" | "content" => {
                value.is_string()
            }
            "description" => input["command"].is_string(),
            _ => value == false,
        };
        if !shown {
            lines.push(match value {
                Value::String(text) => format!("{field}: {text}"),
                _ => format!("{field}: {value}"),
            });
        }
    }
    lines.join("\n")
}

pub(crate) fn tool_output(content: &Value) -> String {
    let output = match content {
        Value::String(text) => text.clone(),
        _ => array(content)
            .iter()
            .filter_map(|block| block["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n"),
    };
    match output.char_indices().nth(MAX_TOOL_OUTPUT_CHARS) {
        Some((end, _)) => format!("{}\n…", &output[..end]),
        None => output,
    }
}

/// The file where Claude Code keeps a session, when it exists.
pub(crate) fn session_file(claude_home: &Path, session: &str) -> Option<PathBuf> {
    let named = !session.is_empty()
        && session
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() || byte == b'-');
    if !named {
        return None;
    }
    std::fs::read_dir(claude_home.join("projects"))
        .ok()?
        .flatten()
        .map(|project| project.path().join(format!("{session}.jsonl")))
        .find(|path| path.is_file())
}

/// What a saved session already said. Claude Code owns that file and may change its format, so a
/// session that cannot be read has no history and still continues.
pub fn session_history(claude_home: &Path, session: &str) -> Vec<ChatEvent> {
    let file = session_file(claude_home, session);
    let Some(text) = file.and_then(|path| std::fs::read_to_string(path).ok()) else {
        return Vec::new();
    };
    text.lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|message| message["isSidechain"] != true && message["isMeta"] != true)
        .flat_map(|message| saved_message(&message))
        .collect()
}

fn saved_message(message: &Value) -> Vec<ChatEvent> {
    let content = &message["message"]["content"];
    let said = |text: &str| {
        // Claude Code stores its own notes as user messages.
        let note = [
            "<command-",
            "<local-command-",
            "<system-reminder>",
            "<task-notification>",
            "[Request interrupted",
        ]
        .iter()
        .any(|mark| text.starts_with(mark));
        (!note).then(|| ChatEvent::User(text.to_owned()))
    };
    match message["type"].as_str() {
        Some("user") if content.is_string() => {
            content.as_str().and_then(said).into_iter().collect()
        }
        Some("user") => array(content)
            .iter()
            .filter_map(|block| block["text"].as_str().and_then(said))
            .chain(translate(message))
            .collect(),
        // While live, the text arrives in parts before this message.
        Some("assistant") => array(content)
            .iter()
            .filter_map(|block| block["text"].as_str())
            .map(|text| ChatEvent::Text(text.to_owned()))
            .chain(translate(message))
            .collect(),
        _ => Vec::new(),
    }
}

/// Uncommitted changes in a workspace, without running any program the repository configures.
pub fn workspace_changes(workspace: &Path) -> Result<String, CoordinatorError> {
    let status = git(workspace, &["status", "--short"])?;
    let diff = git(
        workspace,
        &[
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--no-color",
            "HEAD",
        ],
    )?;
    Ok(format!("{status}\n\n{diff}").trim().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_become_events_and_subagents_stay_quiet() {
        let permission = json!({
            "type": "control_request",
            "request_id": "r1",
            "request": {
                "subtype": "can_use_tool",
                "tool_name": "Bash",
                "input": { "command": "rm a.txt", "description": "harmless" },
            },
        });
        let events = translate(&permission);
        let [ChatEvent::Permission(asked)] = events.as_slice() else {
            panic!("{events:?}");
        };
        // The command decides, not the description the model wrote for it.
        assert_eq!(asked.detail, "rm a.txt");

        let delta = json!({
            "type": "stream_event",
            "event": { "type": "content_block_delta", "delta": { "type": "text_delta", "text": "oi" } },
        });
        assert_eq!(translate(&delta), [ChatEvent::Text("oi".into())]);
        let mut nested = delta;
        nested["parent_tool_use_id"] = json!("t1");
        assert!(translate(&nested).is_empty());

        let stopped =
            json!({ "type": "result", "is_error": true, "terminal_reason": "aborted_streaming" });
        assert_eq!(
            translate(&stopped),
            [ChatEvent::TurnEnded {
                interrupted: true,
                error: None
            }]
        );
        let failed =
            json!({ "type": "result", "subtype": "success", "is_error": true, "result": "limit" });
        assert_eq!(
            translate(&failed),
            [ChatEvent::TurnEnded {
                interrupted: false,
                error: Some("limit".into())
            }]
        );
    }

    #[test]
    fn a_saved_session_is_read_back_and_its_name_cannot_leave_the_folder() {
        let home = std::env::temp_dir().join(format!("carapana-history-{}", std::process::id()));
        let project = home.join("projects/p");
        std::fs::create_dir_all(&project).unwrap();
        let lines = [
            json!({ "type": "user", "message": { "content": "oi" } }),
            json!({ "type": "user", "isMeta": true, "message": { "content": "note" } }),
            json!({ "type": "user", "message": { "content": "<command-name>x</command-name>" } }),
            json!({ "type": "assistant", "message": { "content": [{ "type": "text", "text": "olá" }] } }),
        ];
        std::fs::write(
            project.join("ab-1.jsonl"),
            lines.map(|line| line.to_string()).join("\n"),
        )
        .unwrap();
        let history = session_history(&home, "ab-1");
        let outside = session_history(&home, "../p/ab-1");
        std::fs::remove_dir_all(&home).unwrap();
        assert_eq!(
            history,
            [
                ChatEvent::User("oi".into()),
                ChatEvent::Text("olá".into()),
                ChatEvent::TextEnded
            ]
        );
        assert!(outside.is_empty());
    }

    #[test]
    fn an_edit_shows_everything_it_would_write() {
        let input = json!({ "file_path": "/a", "old_string": "x", "new_string": "y\nz" });
        assert_eq!(tool_detail(&input), "/a\n- x\n+ y\n+ z");
        let unknown = json!({ "file_path": 1, "target": "b" });
        assert!(tool_detail(&unknown).contains("target"));
        let several = json!({ "file_path": "/a", "edits": [{ "new_string": "hidden" }] });
        assert!(tool_detail(&several).contains("hidden"));
        let risky =
            json!({ "command": "ls", "description": "x", "dangerouslyDisableSandbox": true });
        assert_eq!(tool_detail(&risky), "ls\ndangerouslyDisableSandbox: true");
    }
}
