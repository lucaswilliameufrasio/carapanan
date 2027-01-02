//! A live conversation with the unmodified OpenCode binary, over the Agent Client Protocol.
//!
//! OpenCode allows every tool by default, so each process gets its own rules. They come after the
//! ones of the operator and of the folder, and a folder that is not trusted configures nothing.

use crate::{
    CoordinatorError,
    chat::{
        ChatEvent, ChatMode, ChatOptions, Input, Model, Permission, Process, SlashCommand, array,
        text, tool_detail, tool_output,
    },
};
use serde_json::{Map, Value, json};
use std::{
    collections::{HashMap, VecDeque},
    path::PathBuf,
    process::Command,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicU64, Ordering},
        mpsc::{self, Receiver, Sender},
    },
};

static REQUESTS: AtomicU64 = AtomicU64::new(0);

/// Writing here can run code later without asking, so it is always asked.
const ALWAYS_ASKED: [&str; 9] = [
    ".git/*",
    ".opencode/*",
    "opencode.json*",
    ".claude/*",
    ".codex/*",
    ".cursor/*",
    ".vscode/*",
    ".mcp.json",
    ".envrc",
];

/// One OpenCode process. Dropping it ends the process and everything it started.
pub struct OpenCodeChat {
    process: Process,
    state: Arc<Mutex<State>>,
    sender: Sender<ChatEvent>,
    events: Receiver<ChatEvent>,
}

#[derive(Clone, Copy, Debug)]
enum Asked {
    Initialize,
    Open,
    Prompt,
    Mode(ChatMode),
    Model,
    Effort,
}

#[derive(Default)]
struct Call {
    name: String,
    input: Value,
    shown: bool,
}

#[derive(Default)]
struct State {
    workspace: PathBuf,
    resume: Option<String>,
    /// Bring back what was said, which OpenCode sends again when it loads a session.
    replay: bool,
    last: u64,
    waiting: HashMap<u64, Asked>,
    session: Option<String>,
    /// What to choose before the first message goes out.
    choices: VecDeque<(Asked, String)>,
    ready: bool,
    unsent: VecDeque<String>,
    calls: HashMap<String, Call>,
    /// Requests without an answer, by the ID shown to the operator.
    permissions: HashMap<String, Value>,
    models: Vec<Model>,
    commands: Vec<SlashCommand>,
}

fn rule(action: &str, resource: &str, effect: &str) -> Value {
    json!({ "action": action, "resource": resource, "effect": effect })
}

fn rules(mode: ChatMode) -> Vec<Value> {
    let mut rules = vec![rule("*", "*", "ask")];
    for action in ["read", "glob", "grep", "skill"] {
        rules.push(rule(action, "*", "allow"));
    }
    rules.push(rule("read", "*.env", "ask"));
    rules.push(rule("read", "*.env.*", "ask"));
    rules.push(rule("external_directory", "*", "ask"));
    // A subagent follows its own rules, not the ones of who called it.
    rules.push(rule("subagent", "*", "deny"));
    match mode {
        ChatMode::Plan => rules.push(rule("edit", "*", "deny")),
        ChatMode::Ask => {}
        ChatMode::Edit => {
            rules.push(rule("edit", "*", "allow"));
            for path in ALWAYS_ASKED {
                rules.push(rule("edit", path, "ask"));
                rules.push(rule("edit", &format!("*/{path}"), "ask"));
            }
        }
    }
    rules
}

fn agent(mode: ChatMode) -> &'static str {
    match mode {
        ChatMode::Plan => "carapana-plan",
        ChatMode::Ask => "carapana-ask",
        ChatMode::Edit => "carapana-edit",
    }
}

fn configuration(options: &ChatOptions) -> Value {
    let agents: Map<String, Value> = [ChatMode::Plan, ChatMode::Ask, ChatMode::Edit]
        .into_iter()
        .map(|mode| {
            let value = json!({ "mode": "primary", "permissions": rules(mode) });
            (agent(mode).to_owned(), value)
        })
        .collect();
    let mut configuration = json!({
        "permissions": rules(ChatMode::Ask),
        "default_agent": agent(options.mode),
        "agents": agents,
    });
    if let Some(document) = &options.instructions_file {
        configuration["instructions"] = json!([document]);
    }
    configuration
}

fn lock(state: &Mutex<State>) -> MutexGuard<'_, State> {
    state.lock().unwrap_or_else(PoisonError::into_inner)
}

impl OpenCodeChat {
    pub fn start(program: &str, options: &ChatOptions) -> Result<Self, CoordinatorError> {
        let mut command = Command::new(program);
        command
            .arg("acp")
            .current_dir(&options.workspace)
            .env(
                "OPENCODE_CONFIG_CONTENT",
                configuration(options).to_string(),
            )
            .env("OPENCODE_DISABLE_AUTOUPDATE", "1");
        for name in [
            "OPENCODE_CONFIG_PROJECT_DISABLE",
            "OPENCODE_DISABLE_PROJECT_CONFIG",
        ] {
            if options.trust_workspace {
                command.env_remove(name);
            } else {
                command.env(name, "1");
            }
        }
        let mut choices =
            VecDeque::from([(Asked::Mode(options.mode), agent(options.mode).to_owned())]);
        choices.extend(options.model.clone().map(|model| (Asked::Model, model)));
        choices.extend(options.effort.clone().map(|effort| (Asked::Effort, effort)));
        let state = Arc::new(Mutex::new(State {
            workspace: options.workspace.clone(),
            resume: options.resume.clone(),
            replay: options.replay,
            choices,
            ..State::default()
        }));
        let (sender, events) = mpsc::channel();
        let reader = Arc::clone(&state);
        let process = Process::start(
            &mut command,
            program,
            sender.clone(),
            move |input, message| lock(&reader).receive(input, message),
        )?;
        lock(&state).request(
            process.input(),
            Asked::Initialize,
            "initialize",
            json!({
                "protocolVersion": 1,
                "clientCapabilities": {},
                "clientInfo": { "name": "carapanan", "version": env!("CARGO_PKG_VERSION") },
            }),
        )?;
        Ok(Self {
            process,
            state,
            sender,
            events,
        })
    }

    pub fn poll(&self) -> Option<ChatEvent> {
        self.events.try_recv().ok()
    }

    pub fn send(&mut self, text: &str) -> Result<(), CoordinatorError> {
        let mut state = lock(&self.state);
        if state.ready {
            state.prompt(self.process.input(), text)
        } else {
            // It still opens; the message goes out when the mode is the chosen one.
            state.unsent.push_back(text.to_owned());
            Ok(())
        }
    }

    pub fn answer(&mut self, permission: &Permission, allow: bool) -> Result<(), CoordinatorError> {
        let Some(request) = lock(&self.state).permissions.remove(permission.id()) else {
            return Ok(());
        };
        // Never "always": that would be saved for every later conversation of the project.
        let wanted = if allow { "allow_once" } else { "reject_once" };
        let option = array(&request["params"]["options"])
            .iter()
            .find(|option| option["kind"] == wanted);
        let outcome = match option {
            Some(option) => json!({ "outcome": "selected", "optionId": option["optionId"] }),
            None => json!({ "outcome": "cancelled" }),
        };
        self.process.input().write(&json!({
            "jsonrpc": "2.0", "id": request["id"], "result": { "outcome": outcome },
        }))
    }

    pub fn interrupt(&mut self) -> Result<(), CoordinatorError> {
        let mut state = lock(&self.state);
        if !state.unsent.is_empty() {
            state.unsent.clear();
            let _ = self.sender.send(ChatEvent::TurnEnded {
                interrupted: true,
                error: None,
            });
            return Ok(());
        }
        let Some(session) = state.session.clone() else {
            return Ok(());
        };
        let input = self.process.input();
        input.write(&json!({
            "jsonrpc": "2.0", "method": "session/cancel", "params": { "sessionId": session },
        }))?;
        for event in state.withdraw(input) {
            let _ = self.sender.send(event);
        }
        Ok(())
    }

    pub fn set_mode(&mut self, mode: ChatMode) -> Result<(), CoordinatorError> {
        self.choose(Asked::Mode(mode), agent(mode).to_owned())
    }

    pub fn set_model(&mut self, model: &str) -> Result<(), CoordinatorError> {
        self.choose(Asked::Model, model.to_owned())
    }

    pub fn set_effort(&mut self, effort: &str) -> Result<(), CoordinatorError> {
        self.choose(Asked::Effort, effort.to_owned())
    }

    fn choose(&mut self, asked: Asked, value: String) -> Result<(), CoordinatorError> {
        let mut state = lock(&self.state);
        state.choices.push_back((asked, value));
        if state.ready {
            // The next message waits until this is accepted.
            state.ready = false;
            state.advance(self.process.input())
        } else {
            Ok(())
        }
    }
}

impl State {
    fn request(
        &mut self,
        input: &Input,
        asked: Asked,
        method: &str,
        params: Value,
    ) -> Result<(), CoordinatorError> {
        self.last += 1;
        self.waiting.insert(self.last, asked);
        input.write(
            &json!({ "jsonrpc": "2.0", "id": self.last, "method": method, "params": params }),
        )
    }

    fn prompt(&mut self, input: &Input, text: &str) -> Result<(), CoordinatorError> {
        let params = json!({
            "sessionId": self.session,
            "prompt": [{ "type": "text", "text": text }],
        });
        self.request(input, Asked::Prompt, "session/prompt", params)
    }

    fn choose(&mut self, input: &Input, asked: Asked, value: &str) -> Result<(), CoordinatorError> {
        let option = match asked {
            Asked::Mode(_) => "mode",
            Asked::Effort => "effort",
            _ => "model",
        };
        let params = json!({ "sessionId": self.session, "configId": option, "value": value });
        self.request(input, asked, "session/set_config_option", params)
    }

    /// Make the next choice or, when all were made, let the messages go.
    fn advance(&mut self, input: &Input) -> Result<(), CoordinatorError> {
        if self.ready {
            return Ok(());
        }
        if let Some((asked, value)) = self.choices.pop_front() {
            return self.choose(input, asked, &value);
        }
        self.ready = true;
        // The conversation sends one message at a time, so there is at most one here.
        while let Some(text) = self.unsent.pop_front() {
            self.prompt(input, &text)?;
        }
        Ok(())
    }

    /// Nobody will answer these any more.
    fn withdraw(&mut self, input: &Input) -> Vec<ChatEvent> {
        self.permissions
            .drain()
            .map(|(id, request)| {
                let _ = input.write(&json!({
                    "jsonrpc": "2.0",
                    "id": request["id"],
                    "result": { "outcome": { "outcome": "cancelled" } },
                }));
                ChatEvent::PermissionWithdrawn(id)
            })
            .collect()
    }

    /// Everything here came from a model or a tool. It is shown, never executed.
    fn receive(&mut self, input: &Input, message: &Value) -> Vec<ChatEvent> {
        let result = match (message["method"].as_str(), message["id"].as_u64()) {
            (Some("session/update"), _) => Ok(self.update(&message["params"]["update"])),
            (Some("session/request_permission"), _) => Ok(self.permission(message)),
            (Some(method), _) if !message["id"].is_null() => input
                .write(&json!({
                    "jsonrpc": "2.0",
                    "id": message["id"],
                    "error": { "code": -32601, "message": format!("{method} is not supported") },
                }))
                .map(|()| Vec::new()),
            (None, Some(id)) => match self.waiting.remove(&id) {
                Some(asked) => self.answered(input, asked, message),
                None => Ok(Vec::new()),
            },
            _ => Ok(Vec::new()),
        };
        result.unwrap_or_else(|error| vec![ChatEvent::Closed(error.to_string())])
    }

    fn answered(
        &mut self,
        input: &Input,
        asked: Asked,
        message: &Value,
    ) -> Result<Vec<ChatEvent>, CoordinatorError> {
        let result = &message["result"];
        let error = (!message["error"].is_null()).then(|| {
            let detail = message["error"]["message"].as_str();
            detail.unwrap_or("unknown error").to_owned()
        });
        let mut events = Vec::new();
        match (asked, error) {
            (Asked::Prompt, error) => {
                let reason = result["stopReason"].as_str().unwrap_or_default();
                let interrupted = reason == "cancelled";
                let stopped = (error.is_none() && !interrupted && reason != "end_turn")
                    .then(|| reason.to_owned());
                self.calls.clear();
                events.extend(self.withdraw(input));
                events.push(ChatEvent::TurnEnded {
                    interrupted,
                    error: error.or(stopped),
                });
            }
            // Without its session or its mode there is nothing safe to talk to. It closes, and opening
            // again asks for the same mode.
            (Asked::Initialize | Asked::Open | Asked::Mode(_), Some(error)) => {
                events.push(ChatEvent::Closed(error));
            }
            (_, Some(error)) => {
                events.push(ChatEvent::Refused(error));
                self.advance(input)?;
            }
            (Asked::Initialize, None) => {
                let mut params = json!({ "cwd": self.workspace, "mcpServers": [] });
                let method = match &self.resume {
                    Some(session) => {
                        params["sessionId"] = json!(session);
                        if self.replay {
                            "session/load"
                        } else {
                            "session/resume"
                        }
                    }
                    None => "session/new",
                };
                self.request(input, Asked::Open, method, params)?;
            }
            (Asked::Open, None) => {
                let session = result["sessionId"].as_str().map(str::to_owned);
                self.session = session.or(self.resume.take());
                self.replay = false;
                self.calls.clear();
                events.push(ChatEvent::TextEnded);
                events.push(ChatEvent::Session {
                    id: self.session.clone().unwrap_or_default(),
                    model: current(result, "model"),
                });
                events.extend(self.configured(result));
                self.advance(input)?;
            }
            (Asked::Mode(mode), None) => {
                events.push(ChatEvent::Mode(mode));
                self.advance(input)?;
            }
            (Asked::Model | Asked::Effort, None) => {
                events.push(ChatEvent::Model(current(result, "model")));
                events.extend(self.configured(result));
                self.advance(input)?;
            }
        }
        Ok(events)
    }

    /// The models, and the efforts of the one in use: OpenCode says nothing about the others.
    fn configured(&mut self, result: &Value) -> Option<ChatEvent> {
        let options = option(result, "model")?;
        let in_use = text(&options["currentValue"]);
        let efforts: Vec<String> = option(result, "effort")
            .map(|effort| array(&effort["options"]))
            .unwrap_or_default()
            .iter()
            .map(|effort| text(&effort["value"]))
            .collect();
        self.models = array(&options["options"])
            .iter()
            .map(|model| {
                let value = text(&model["value"]);
                Model {
                    efforts: if value == in_use {
                        efforts.clone()
                    } else {
                        Vec::new()
                    },
                    resolved: value.clone(),
                    value,
                    name: text(&model["name"]),
                    description: String::new(),
                }
            })
            .collect();
        Some(self.offer())
    }

    fn offer(&self) -> ChatEvent {
        ChatEvent::Ready {
            models: self.models.clone(),
            commands: self.commands.clone(),
        }
    }

    fn update(&mut self, update: &Value) -> Vec<ChatEvent> {
        // Work delegated to a subagent reports back through the tool that started it.
        if !update["_meta"]["opencode/child-session"].is_null() {
            return Vec::new();
        }
        let content = &update["content"];
        match update["sessionUpdate"].as_str() {
            Some("agent_message_chunk") => content["text"]
                .as_str()
                .map(|text| ChatEvent::Text(text.to_owned()))
                .into_iter()
                .collect(),
            Some("agent_thought_chunk") => vec![ChatEvent::TextEnded],
            Some("user_message_chunk") if self.replay => {
                let audience = array(&content["annotations"]["audience"]);
                let written = audience.is_empty() || audience.iter().any(|one| one == "user");
                match content["text"].as_str() {
                    Some(text) if written => {
                        vec![ChatEvent::TextEnded, ChatEvent::User(text.to_owned())]
                    }
                    _ => Vec::new(),
                }
            }
            Some("tool_call" | "tool_call_update") => self.tool(update),
            Some("available_commands_update") => {
                self.commands = array(&update["availableCommands"])
                    .iter()
                    .map(|command| SlashCommand {
                        name: text(&command["name"]),
                        description: text(&command["description"]),
                    })
                    .collect();
                vec![self.offer()]
            }
            Some("config_option_update") => self.configured(update).into_iter().collect(),
            _ => Vec::new(),
        }
    }

    fn tool(&mut self, update: &Value) -> Vec<ChatEvent> {
        let id = text(&update["toolCallId"]);
        let status = update["status"].as_str().unwrap_or_default();
        let ended = matches!(status, "completed" | "failed");
        let call = self.calls.entry(id.clone()).or_default();
        for name in ["name", "title"] {
            if call.name.is_empty() {
                call.name = text(&update[name]);
            }
        }
        if update["rawInput"].is_object() {
            call.input = update["rawInput"].clone();
        }
        let mut events = Vec::new();
        // The first report has no input yet.
        if !call.shown && status != "pending" {
            call.shown = true;
            events.push(ChatEvent::Tool {
                id: id.clone(),
                name: tool_name(&call.name),
                detail: detail(&call.input),
            });
        }
        if ended {
            let output = array(&update["content"])
                .iter()
                .filter_map(|part| part["content"]["text"].as_str())
                .collect::<Vec<_>>()
                .join("\n");
            events.push(ChatEvent::ToolEnded {
                id: id.clone(),
                failed: status == "failed",
                output: tool_output(&Value::String(output)),
            });
            self.calls.remove(&id);
            // It went on without the answer, so nothing waits for it any more.
            let left = self.permissions.extract_if(|_, request| {
                request["params"]["toolCall"]["toolCallId"] == id.as_str()
            });
            events.extend(left.map(|(id, _)| ChatEvent::PermissionWithdrawn(id)));
        }
        events
    }

    fn permission(&mut self, message: &Value) -> Vec<ChatEvent> {
        let call = &message["params"]["toolCall"];
        let known = self
            .calls
            .get(call["toolCallId"].as_str().unwrap_or_default());
        let name = call["name"]
            .as_str()
            .or(known.map(|known| known.name.as_str()))
            .unwrap_or("?");
        let mut detail = detail(&call["rawInput"]);
        // What is being asked can be more than the input, such as a folder outside the project.
        let asked = call["title"].as_str().unwrap_or_default();
        if !asked.is_empty() && asked != name && !detail.contains(asked) {
            detail = format!("{asked}\n{detail}").trim_end().to_owned();
        }
        // OpenCode counts from zero in every process, and an old screen must not answer a new request.
        let id = format!("opencode-{}", REQUESTS.fetch_add(1, Ordering::Relaxed));
        let permission = Permission::new(&id, &tool_name(name), &detail);
        self.permissions.insert(id, message.clone());
        vec![ChatEvent::Permission(permission)]
    }
}

fn option<'a>(result: &'a Value, id: &str) -> Option<&'a Value> {
    array(&result["configOptions"])
        .iter()
        .find(|option| option["id"] == id)
}

fn current(result: &Value, id: &str) -> String {
    option(result, id).map_or_else(String::new, |option| text(&option["currentValue"]))
}

/// The names the screens already know.
fn tool_name(name: &str) -> String {
    match name {
        "shell" => "Bash",
        "read" => "Read",
        "write" => "Write",
        "edit" | "patch" => "Edit",
        "glob" => "Glob",
        "grep" => "Grep",
        "webfetch" => "WebFetch",
        "websearch" => "WebSearch",
        _ => name,
    }
    .to_owned()
}

/// The input with the field names `tool_detail` lays out. No field is left out.
fn detail(input: &Value) -> String {
    let Some(fields) = input.as_object() else {
        return String::new();
    };
    let fields: Map<String, Value> = fields
        .iter()
        .map(|(field, value)| {
            let field = match field.as_str() {
                "path" => "file_path",
                "oldString" => "old_string",
                "newString" => "new_string",
                other => other,
            };
            (field.to_owned(), value.clone())
        })
        .collect();
    tool_detail(&Value::Object(fields))
}
