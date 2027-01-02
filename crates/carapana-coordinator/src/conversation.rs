//! A conversation as every screen sees it: what was said, the queue, and what waits for the
//! operator. The terminal and the web draw it; neither decides anything by itself.

use crate::{
    CoordinatorError,
    agent::ClaudeExecutor,
    chat::{
        ChatEvent, ChatMode, ChatOptions, ClaudeChat, Engine, Model, Permission, SlashCommand,
        session_history, workspace_changes,
    },
    intake::ask,
    opencode::OpenCodeChat,
    role::{Role, Stage, load_roles},
    runner::now_ms,
    store::{Chat, Store, TaskState},
};
use serde::Serialize;
use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    sync::{
        atomic::AtomicBool,
        mpsc::{self, Receiver, TryRecvError},
    },
    thread,
    time::{Duration, Instant},
};

const MAX_CARD_MESSAGE_BYTES: usize = 90 * 1024;
const PROPOSAL_TIMEOUT: Duration = Duration::from_secs(15 * 60);
const TITLE_CHARS: usize = 80;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolState {
    Running,
    Done,
    Failed,
    Stopped,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EntryKind {
    User(String),
    Answer {
        text: String,
        /// More text may still arrive.
        open: bool,
    },
    Tool {
        id: String,
        name: String,
        detail: String,
        output: String,
        state: ToolState,
    },
    Notice(String),
}

/// One block of the conversation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub kind: EntryKind,
    /// Grows with every change in the conversation, so a screen knows what it has not shown yet.
    pub version: u64,
}

/// A message that waits for the agent. The ID keeps two screens from editing different ones.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Queued {
    pub id: u64,
    pub text: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Quota {
    pub five_hours: u8,
    pub seven_days: u8,
}

/// What the conversation asks the outside world to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    Send(String),
    Answer(Permission, bool),
    Interrupt,
    Mode(ChatMode),
    Model(String),
    Effort(String),
    ProposeCards(String),
}

/// The running program behind a conversation.
pub enum LiveChat {
    Claude(ClaudeChat),
    OpenCode(OpenCodeChat),
}

impl LiveChat {
    fn start(home: &Home, engine: Engine, options: &ChatOptions) -> Result<Self, CoordinatorError> {
        Ok(match engine {
            Engine::Claude => Self::Claude(ClaudeChat::start(&home.executor(), options)?),
            Engine::OpenCode => Self::OpenCode(OpenCodeChat::start(&home.opencode, options)?),
        })
    }

    fn poll(&self) -> Option<ChatEvent> {
        match self {
            Self::Claude(chat) => chat.poll(),
            Self::OpenCode(chat) => chat.poll(),
        }
    }

    fn send(&mut self, text: &str) -> Result<(), CoordinatorError> {
        match self {
            Self::Claude(chat) => chat.send(text),
            Self::OpenCode(chat) => chat.send(text),
        }
    }

    fn answer(&mut self, permission: &Permission, allow: bool) -> Result<(), CoordinatorError> {
        match self {
            Self::Claude(chat) => chat.answer(permission, allow),
            Self::OpenCode(chat) => chat.answer(permission, allow),
        }
    }

    fn interrupt(&mut self) -> Result<(), CoordinatorError> {
        match self {
            Self::Claude(chat) => chat.interrupt(),
            Self::OpenCode(chat) => chat.interrupt(),
        }
    }

    fn set_mode(&mut self, mode: ChatMode) -> Result<(), CoordinatorError> {
        match self {
            Self::Claude(chat) => chat.set_mode(mode),
            Self::OpenCode(chat) => chat.set_mode(mode),
        }
    }

    fn set_model(&mut self, model: &str) -> Result<(), CoordinatorError> {
        match self {
            Self::Claude(chat) => chat.set_model(model),
            Self::OpenCode(chat) => chat.set_model(model),
        }
    }
}

/// The state of a conversation and its rules, without any process.
#[derive(Debug, Default)]
pub struct Talk {
    pub engine: Engine,
    pub entries: Vec<Entry>,
    pub queue: VecDeque<Queued>,
    /// The queue waits for the operator.
    pub held: bool,
    pub busy: bool,
    /// A message that replaces what the agent was doing.
    urgent: Option<String>,
    pub permissions: VecDeque<Permission>,
    pub mode: ChatMode,
    pub model: String,
    pub effort: Option<String>,
    pub models: Vec<Model>,
    pub commands: Vec<SlashCommand>,
    /// When the models or the commands last changed. They can be hundreds, so they are sent once.
    pub offered: u64,
    pub quota: Option<Quota>,
    pub proposing: bool,
    counter: u64,
    actions: Vec<Action>,
}

impl Talk {
    fn count(&mut self) -> u64 {
        self.counter += 1;
        self.counter
    }

    fn push(&mut self, kind: EntryKind) {
        let version = self.count();
        self.entries.push(Entry { kind, version });
    }

    pub fn notice(&mut self, text: impl Into<String>) {
        self.push(EntryKind::Notice(text.into()));
    }

    pub fn take_actions(&mut self) -> Vec<Action> {
        std::mem::take(&mut self.actions)
    }

    pub fn apply(&mut self, event: ChatEvent) {
        match event {
            ChatEvent::Ready { models, commands } => {
                self.models = models;
                self.commands = commands;
                self.offered = self.count();
            }
            ChatEvent::Session { model, .. } | ChatEvent::Model(model) => self.model = model,
            ChatEvent::Mode(mode) => self.mode = mode,
            ChatEvent::User(text) => self.push(EntryKind::User(text)),
            ChatEvent::Text(text) => {
                let version = self.count();
                if let Some(Entry {
                    kind: EntryKind::Answer { text: answer, open },
                    version: shown,
                }) = self.entries.last_mut()
                    && *open
                {
                    answer.push_str(&text);
                    *shown = version;
                } else {
                    self.push(EntryKind::Answer { text, open: true });
                }
            }
            ChatEvent::TextEnded => self.close_answer(),
            ChatEvent::Tool { id, name, detail } => {
                self.close_answer();
                self.push(EntryKind::Tool {
                    id,
                    name,
                    detail,
                    output: String::new(),
                    state: ToolState::Running,
                });
            }
            ChatEvent::ToolEnded { id, failed, output } => self.end_tool(&id, failed, output),
            ChatEvent::Permission(permission) => self.permissions.push_back(permission),
            ChatEvent::PermissionWithdrawn(id) => {
                self.permissions.retain(|permission| permission.id() != id);
            }
            ChatEvent::Quota {
                five_hours,
                seven_days,
            } => {
                self.quota = Some(Quota {
                    five_hours,
                    seven_days,
                });
            }
            ChatEvent::TurnEnded { interrupted, error } => self.end_turn(interrupted, error),
            ChatEvent::Refused(reason) => {
                self.notice(format!("O {} recusou: {reason}", self.engine.name()));
            }
            ChatEvent::Closed(reason) => {
                self.stop_everything();
                self.notice(format!(
                    "O {} fechou. A próxima mensagem abre a conversa de novo. {reason}",
                    self.engine.name()
                ));
            }
        }
    }

    fn close_answer(&mut self) {
        let version = self.count();
        if let Some(Entry {
            kind: EntryKind::Answer { open, .. },
            version: shown,
        }) = self.entries.last_mut()
            && *open
        {
            *open = false;
            *shown = version;
        }
    }

    fn end_tool(&mut self, ended: &str, failed: bool, text: String) {
        let version = self.count();
        for entry in self.entries.iter_mut().rev() {
            if let EntryKind::Tool {
                id, output, state, ..
            } = &mut entry.kind
                && id == ended
            {
                *output = text;
                *state = if failed {
                    ToolState::Failed
                } else {
                    ToolState::Done
                };
                entry.version = version;
                break;
            }
        }
    }

    fn stop_tools(&mut self) {
        let version = self.count();
        for entry in &mut self.entries {
            if let EntryKind::Tool { state, .. } = &mut entry.kind
                && *state == ToolState::Running
            {
                *state = ToolState::Stopped;
                entry.version = version;
            }
        }
    }

    /// The process is gone: nothing it asked for is still waiting.
    pub fn stop_everything(&mut self) {
        self.close_answer();
        self.stop_tools();
        self.busy = false;
        self.permissions.clear();
        if let Some(text) = self.urgent.take() {
            self.queue_first(text);
        }
        self.held = !self.queue.is_empty();
    }

    fn end_turn(&mut self, interrupted: bool, error: Option<String>) {
        self.close_answer();
        self.stop_tools();
        self.busy = false;
        if let Some(text) = self.urgent.take() {
            self.deliver(text);
            return;
        }
        if let Some(error) = error {
            self.notice(format!("O {} parou: {error}", self.engine.name()));
            self.hold_queue();
        } else if interrupted {
            self.notice("Interrompido.");
            self.hold_queue();
        } else if !self.held
            && let Some(next) = self.queue.pop_front()
        {
            self.deliver(next.text);
        }
    }

    fn hold_queue(&mut self) {
        if !self.queue.is_empty() {
            self.held = true;
            self.notice(format!(
                "{} na fila, parada. Retome para soltar.",
                self.queue.len()
            ));
        }
    }

    fn queue_first(&mut self, text: String) {
        let id = self.count();
        self.queue.push_front(Queued { id, text });
    }

    fn deliver(&mut self, text: String) {
        self.push(EntryKind::User(text.clone()));
        self.busy = true;
        self.actions.push(Action::Send(text));
    }

    /// Whether the text may go to the agent. A refusal is explained in the conversation.
    pub fn accepts(&mut self, text: &str) -> bool {
        if carapana_storage::release_is_restricted(text.as_bytes()) {
            self.notice("A mensagem parece ter uma credencial. Tire antes de enviar.");
            return false;
        }
        !text.trim().is_empty()
    }

    /// Send a message, or queue it while the agent works.
    pub fn send(&mut self, text: &str) {
        if !self.accepts(text) {
            return;
        }
        let text = text.trim().to_owned();
        if self.busy {
            let id = self.count();
            self.queue.push_back(Queued { id, text });
        } else {
            self.deliver(text);
        }
    }

    /// Stop what the agent is doing and send this instead. The queue stays.
    pub fn send_now(&mut self, text: &str) {
        if !self.accepts(text) {
            return;
        }
        let text = text.trim().to_owned();
        if !self.busy {
            self.deliver(text);
            return;
        }
        if let Some(previous) = self.urgent.replace(text) {
            self.queue_first(previous);
        }
        self.interrupt();
    }

    pub fn interrupt(&mut self) {
        // A request left open would keep the agent waiting for it.
        while let Some(permission) = self.permissions.pop_front() {
            self.actions.push(Action::Answer(permission, false));
        }
        if self.busy {
            self.actions.push(Action::Interrupt);
        }
    }

    pub fn pause(&mut self) {
        self.held = true;
        self.interrupt();
        self.notice("Pausado. Retome para continuar com a fila.");
    }

    pub fn resume(&mut self) {
        self.held = false;
        if self.busy {
            return;
        }
        match self.queue.pop_front() {
            Some(next) => self.deliver(next.text),
            None => self.notice("A fila está vazia. Escreva para continuar."),
        }
    }

    /// Answer a request. False when it no longer waits, so an old screen cannot decide a new one.
    pub fn answer(&mut self, id: &str, allow: bool) -> bool {
        let Some(index) = self
            .permissions
            .iter()
            .position(|permission| permission.id() == id)
        else {
            return false;
        };
        if let Some(permission) = self.permissions.remove(index) {
            self.actions.push(Action::Answer(permission, allow));
        }
        true
    }

    fn queued(&self, id: u64) -> Option<usize> {
        self.queue.iter().position(|message| message.id == id)
    }

    /// Take a message out of the queue, to edit or to drop it.
    pub fn remove_queued(&mut self, id: u64) -> Option<String> {
        let index = self.queued(id)?;
        self.queue.remove(index).map(|message| message.text)
    }

    pub fn edit_queued(&mut self, id: u64, text: &str) -> bool {
        if !self.accepts(text) {
            return false;
        }
        let Some(index) = self.queued(id) else {
            return false;
        };
        text.trim().clone_into(&mut self.queue[index].text);
        true
    }

    /// Move a message one place towards the front or the back.
    pub fn move_queued(&mut self, id: u64, forward: bool) -> bool {
        let Some(index) = self.queued(id) else {
            return false;
        };
        let target = if forward {
            index.checked_sub(1)
        } else {
            Some(index + 1).filter(|target| *target < self.queue.len())
        };
        let Some(target) = target else {
            return false;
        };
        self.queue.swap(index, target);
        true
    }

    pub fn set_mode(&mut self, mode: ChatMode) {
        self.mode = mode;
        self.actions.push(Action::Mode(mode));
        if self.busy && self.engine == Engine::OpenCode {
            self.notice(
                "O OpenCode pode terminar esta resposta no modo anterior. Pare o agente para valer já.",
            );
        }
    }

    /// The name on the screen changes when the agent accepts it.
    pub fn set_model(&mut self, model: &str) {
        self.actions.push(Action::Model(model.to_owned()));
    }

    pub fn set_effort(&mut self, effort: &str) {
        if self.busy {
            self.notice("Pare o agente antes de trocar o esforço.");
        } else {
            self.actions.push(Action::Effort(effort.to_owned()));
        }
    }

    pub fn propose_cards(&mut self) {
        if self.proposing {
            self.notice("Já estou propondo cards desta conversa.");
        } else if let Some(text) = self.transcript() {
            self.proposing = true;
            self.notice("Dona Zuzu está lendo a conversa para propor cards.");
            self.actions.push(Action::ProposeCards(text));
        } else {
            self.notice("Ainda não há conversa para virar card.");
        }
    }

    /// Another conversation would take the agent and the queue away.
    pub fn may_leave(&mut self) -> bool {
        if self.busy {
            self.notice("Pare o agente antes de trocar de conversa.");
        } else if !self.queue.is_empty() {
            self.notice("Há mensagens na fila. Retome ou remova antes de trocar.");
        } else if self.proposing {
            self.notice("Os cards desta conversa ainda estão sendo propostos. Espere para trocar.");
        } else {
            return true;
        }
        false
    }

    /// A message that never left goes back to the queue instead of looking sent.
    pub fn not_sent(&mut self, text: String) {
        if let Some(Entry {
            kind: EntryKind::User(shown),
            ..
        }) = self.entries.last()
            && *shown == text
        {
            self.entries.pop();
        }
        self.queue_first(text);
    }

    /// The efforts of the model in use. Before its name is known, the first model stands for it.
    pub fn efforts(&self) -> &[String] {
        self.models
            .iter()
            .find(|model| model.resolved == self.model || model.value == self.model)
            .or(self.models.first())
            .map_or(&[], |model| model.efforts.as_slice())
    }

    /// The end of what both sides said, without tool output.
    fn transcript(&self) -> Option<String> {
        let mut parts = Vec::new();
        let mut size = 0;
        for entry in self.entries.iter().rev() {
            let part = match &entry.kind {
                EntryKind::User(text) => format!("Operator: {text}"),
                EntryKind::Answer { text, .. } => format!("Agent: {text}"),
                _ => continue,
            };
            size += part.len() + 2;
            if size > MAX_CARD_MESSAGE_BYTES {
                break;
            }
            parts.push(part);
        }
        parts.reverse();
        (!parts.is_empty()).then(|| parts.join("\n\n"))
    }
}

/// Where the operator's data and the programs that answer are.
#[derive(Clone, Debug)]
pub struct Home {
    pub data: PathBuf,
    /// Where Claude Code keeps its sessions.
    pub claude: PathBuf,
    pub program: String,
    /// The OpenCode binary.
    pub opencode: String,
}

impl Home {
    /// The operator's own Claude Code.
    pub fn new(data: PathBuf) -> Result<Self, CoordinatorError> {
        let claude = crate::agent::claude_home()
            .ok_or_else(|| CoordinatorError::refused("no home directory"))?;
        Ok(Self {
            data,
            claude,
            program: "claude".into(),
            opencode: "opencode".into(),
        })
    }

    /// Refuse early, with what to do, when the program cannot answer.
    pub fn ready(&self, engine: Engine) -> Result<(), CoordinatorError> {
        match engine {
            Engine::Claude => self.executor().ready(),
            Engine::OpenCode => std::process::Command::new(&self.opencode)
                .arg("--version")
                .output()
                .map(|_| ())
                .map_err(|error| {
                    CoordinatorError::refused(format!("could not start {}: {error}", self.opencode))
                }),
        }
    }

    pub fn store(&self) -> Result<Store, CoordinatorError> {
        Store::open(&self.data.join("coordinator.sqlite3"))
    }

    pub fn roles(&self) -> Result<Vec<Role>, CoordinatorError> {
        load_roles(&self.agents())
    }

    /// Where the documents of the agents are.
    pub fn agents(&self) -> PathBuf {
        self.data.join("agents")
    }

    pub fn executor(&self) -> ClaudeExecutor {
        ClaudeExecutor {
            program: self.program.clone(),
            timeout: PROPOSAL_TIMEOUT,
            allowed_domains: Vec::new(),
        }
    }
}

/// Which conversation to open.
#[derive(Clone, Debug, Default)]
pub struct Opening {
    pub workspace: PathBuf,
    /// The agent's document name without `.md`.
    pub agent: Option<String>,
    pub engine: Engine,
    /// Session to continue.
    pub resume: Option<String>,
    pub title: Option<String>,
    pub card: Option<i64>,
    pub mode: ChatMode,
    pub model: Option<String>,
    /// The operator trusts the instructions, hooks and MCP servers of this folder.
    pub trusted: bool,
}

impl Opening {
    /// The conversation of the agent that wrote a card, in the card's worktree.
    pub fn of_card(home: &Home, id: i64) -> Result<Self, CoordinatorError> {
        let task = home.store()?.get(id)?;
        if matches!(task.state, TaskState::Running | TaskState::Publishing) {
            return Err(CoordinatorError::refused(
                "an agent is working on this card; wait for it to stop",
            ));
        }
        let (Some(session), Some(worktree)) = (task.agent_session, task.worktree) else {
            return Err(CoordinatorError::refused(
                "no agent worked on this card yet",
            ));
        };
        Ok(Self {
            workspace: worktree.canonicalize()?,
            agent: home
                .roles()?
                .into_iter()
                .find(|role| role.stage == Stage::Build)
                .map(|role| role.id),
            resume: Some(session),
            title: Some(format!("Card #{id}: {}", task.spec.title)),
            card: Some(id),
            // What the card verified is that exact tree, so nothing changes before you choose to.
            mode: ChatMode::Plan,
            ..Self::default()
        })
    }
}

/// A conversation with its process, opened again whenever it is needed.
pub struct Conversation {
    pub talk: Talk,
    pub title: Option<String>,
    pub agent: Option<String>,
    pub card: Option<i64>,
    home: Home,
    store: Store,
    options: ChatOptions,
    chat: Option<LiveChat>,
    proposal: Option<Receiver<Result<String, String>>>,
    used: Instant,
}

impl Conversation {
    pub fn open(home: &Home, opening: Opening) -> Result<Self, CoordinatorError> {
        let mut conversation = Self {
            talk: Talk {
                engine: opening.engine,
                mode: opening.mode,
                ..Talk::default()
            },
            title: opening.title,
            agent: None,
            card: opening.card,
            home: home.clone(),
            store: home.store()?,
            options: ChatOptions {
                workspace: opening.workspace,
                mode: opening.mode,
                model: opening.model,
                resume: opening.resume,
                trust_workspace: opening.trusted,
                ..ChatOptions::default()
            },
            chat: None,
            proposal: None,
            used: Instant::now(),
        };
        conversation.set_agent(opening.agent)?;
        conversation.read_history();
        conversation.start()?;
        Ok(conversation)
    }

    pub fn workspace(&self) -> &Path {
        &self.options.workspace
    }

    pub fn session(&self) -> Option<&str> {
        self.options.resume.as_deref()
    }

    /// Leave this conversation for a saved one of the same folder, or for a new one.
    pub fn switch(&mut self, chat: Option<Chat>) -> Result<(), CoordinatorError> {
        if !self.talk.may_leave() {
            return Ok(());
        }
        self.chat = None;
        self.card = None;
        let previous = self.talk.engine;
        self.talk = Talk {
            engine: chat.as_ref().map_or(self.talk.engine, |chat| chat.engine),
            mode: self.options.mode,
            // A version already shown must not come back with other content.
            counter: self.talk.counter,
            ..Talk::default()
        };
        // Each program has its own model and effort names.
        if self.talk.engine != previous {
            self.options.model = None;
            self.options.effort = None;
        }
        self.talk.effort.clone_from(&self.options.effort);
        self.options.resume = chat.as_ref().map(|chat| chat.session.clone());
        self.title = chat.as_ref().map(|chat| chat.title.clone());
        if let Some(chat) = chat {
            self.set_agent(chat.agent)?;
            self.read_history();
        }
        self.start()?;
        Ok(())
    }

    /// Take in what arrived and do what was asked. True when there is something new to show.
    pub fn pump(&mut self) -> bool {
        let mut changed = self.receive();
        for action in self.talk.take_actions() {
            changed = true;
            self.used = Instant::now();
            // A conversation that cannot open or answer says so and stays.
            if let Err(error) = self.act(action) {
                self.talk.stop_everything();
                self.talk.notice(format!("Não deu certo: {error}"));
            }
        }
        changed
    }

    /// Give back the process of a conversation nobody used for a while. The next message opens it.
    pub fn rest(&mut self, after: Duration) -> Option<LiveChat> {
        let idle = !self.talk.busy
            && self.talk.permissions.is_empty()
            && self.options.resume.is_some()
            && self.used.elapsed() >= after;
        if idle { self.chat.take() } else { None }
    }

    pub fn changes(&self) -> Result<String, CoordinatorError> {
        workspace_changes(&self.options.workspace)
    }

    pub fn saved(&self) -> Result<Vec<Chat>, CoordinatorError> {
        self.store.chats(&self.options.workspace)
    }

    fn start(&mut self) -> Result<&mut LiveChat, CoordinatorError> {
        if self.chat.is_none() {
            self.chat = Some(LiveChat::start(
                &self.home,
                self.talk.engine,
                &self.options,
            )?);
            self.options.replay = false;
        }
        self.chat
            .as_mut()
            .ok_or_else(|| CoordinatorError::refused("the conversation is closed"))
    }

    fn receive(&mut self) -> bool {
        let mut changed = false;
        while let Some(event) = self.chat.as_ref().and_then(LiveChat::poll) {
            changed = true;
            self.used = Instant::now();
            match &event {
                ChatEvent::Session { id, .. } => {
                    self.options.resume = Some(id.clone());
                    self.remember();
                }
                // Opening again keeps what the operator chose.
                ChatEvent::Mode(mode) => self.options.mode = *mode,
                ChatEvent::Model(model) => self.options.model = Some(model.clone()),
                ChatEvent::Closed(_) => self.chat = None,
                _ => {}
            }
            self.talk.apply(event);
        }
        let result = match self.proposal.as_ref().map(Receiver::try_recv) {
            Some(Ok(result)) => result,
            Some(Err(TryRecvError::Disconnected)) => Err("a proposta parou no meio".into()),
            Some(Err(TryRecvError::Empty)) | None => return changed,
        };
        self.proposal = None;
        self.talk.proposing = false;
        self.talk.notice(match result {
            Ok(text) => text,
            Err(reason) => format!("Não consegui propor cards: {reason}"),
        });
        true
    }

    fn remember(&mut self) {
        let (Some(session), Some(title)) = (&self.options.resume, &self.title) else {
            return;
        };
        let saved = self.store.save_chat(&Chat {
            session: session.clone(),
            workspace: self.options.workspace.clone(),
            title: title.clone(),
            agent: self.agent.clone(),
            engine: self.talk.engine,
            updated_at_ms: now_ms(),
        });
        if let Err(error) = saved {
            self.talk
                .notice(format!("Não consegui guardar esta conversa: {error}"));
        }
    }

    fn act(&mut self, action: Action) -> Result<(), CoordinatorError> {
        match action {
            Action::Send(text) => {
                self.title.get_or_insert_with(|| {
                    let first = text.lines().next().unwrap_or_default();
                    first.chars().take(TITLE_CHARS).collect()
                });
                let sent = self.start().and_then(|chat| chat.send(&text));
                if let Err(error) = sent {
                    self.chat = None;
                    self.talk.not_sent(text);
                    return Err(error);
                }
                self.remember();
            }
            Action::Answer(permission, allow) => {
                if let Some(chat) = &mut self.chat {
                    chat.answer(&permission, allow)?;
                }
            }
            Action::Interrupt => {
                if let Some(chat) = &mut self.chat {
                    chat.interrupt()?;
                }
            }
            Action::Mode(mode) => {
                self.options.mode = mode;
                if let Some(chat) = &mut self.chat {
                    chat.set_mode(mode)?;
                }
            }
            Action::Model(model) => self.start()?.set_model(&model)?,
            Action::Effort(effort) => {
                self.options.effort = Some(effort.clone());
                self.talk.effort = Some(effort.clone());
                if let Some(LiveChat::OpenCode(chat)) = &mut self.chat {
                    return chat.set_effort(&effort);
                }
                // Claude Code reads the effort only when it starts.
                self.chat = None;
                self.start()?;
            }
            Action::ProposeCards(message) => {
                let (sender, receiver) = mpsc::channel();
                self.proposal = Some(receiver);
                let home = self.home.clone();
                let workspace = self.options.workspace.clone();
                thread::spawn(move || {
                    let message = format!(
                        "Turn what this conversation agreed on into tasks. Leave out what is already done.\n\n{message}"
                    );
                    let result = propose_cards(&home, &workspace, &message);
                    let _ = sender.send(result.map_err(|error| error.to_string()));
                });
            }
        }
        Ok(())
    }

    fn set_agent(&mut self, agent: Option<String>) -> Result<(), CoordinatorError> {
        self.options.instructions_file = agent
            .as_ref()
            .map(|id| self.home.agents().join(format!("{id}.md")));
        self.options.instructions = match &agent {
            Some(id) => Some(
                self.home
                    .roles()?
                    .into_iter()
                    .find(|role| role.id == *id)
                    .ok_or_else(|| {
                        CoordinatorError::refused("no such agent; see `carapanan work agents`")
                    })?
                    .instructions,
            ),
            None => None,
        };
        self.agent = agent;
        Ok(())
    }

    fn read_history(&mut self) {
        if self.talk.engine == Engine::OpenCode {
            self.options.replay = self.options.resume.is_some();
            return;
        }
        if let Some(session) = &self.options.resume {
            for event in session_history(&self.home.claude, session) {
                self.talk.apply(event);
            }
            self.talk.close_answer();
            self.talk.stop_tools();
        }
    }
}

/// Hand a request to an intake agent, which only proposes cards. The new cards copy the checks of the latest card of
/// the same repository, because a card without checks has no evidence.
pub fn propose_cards(
    home: &Home,
    workspace: &Path,
    message: &str,
) -> Result<String, CoordinatorError> {
    let mut store = home.store()?;
    let like = store
        .list()?
        .into_iter()
        .rev()
        .find(|task| {
            workspace.starts_with(&task.spec.repository)
                || task
                    .worktree
                    .as_deref()
                    .is_some_and(|tree| workspace.starts_with(tree))
        })
        .ok_or_else(|| {
            CoordinatorError::refused(
                "este projeto ainda não tem um card. Crie o primeiro com `carapanan work add`, \
                 que diz como preparar e checar o projeto; os próximos copiam dele",
            )
        })?
        .spec;
    let roles = home.roles()?;
    let role = roles
        .iter()
        .find(|role| role.id == "dona-zuzu")
        .or_else(|| roles.iter().find(|role| role.stage == Stage::Intake))
        .ok_or_else(|| CoordinatorError::refused("nenhum agente com `stage: intake`"))?;
    let stop = AtomicBool::new(false);
    let intake = ask(
        &home.executor(),
        &mut store,
        &home.data,
        role,
        message,
        &like,
        &stop,
    )?;
    let mut text = format!("{}: {}", role.name, intake.answer);
    for id in intake.tasks {
        text.push_str(&format!("\n#{id} {}", store.get(id)?.spec.title));
    }
    text.push_str("\nNada começa antes de você aprovar o card.");
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ended(interrupted: bool) -> ChatEvent {
        ChatEvent::TurnEnded {
            interrupted,
            error: None,
        }
    }

    fn texts(talk: &Talk) -> Vec<&str> {
        talk.queue
            .iter()
            .map(|message| message.text.as_str())
            .collect()
    }

    #[test]
    fn the_queue_is_sent_in_order_and_stopping_holds_it() {
        let mut talk = Talk::default();
        for text in ["um", "dois", "tres"] {
            talk.send(text);
        }
        assert_eq!(talk.take_actions(), [Action::Send("um".into())]);
        talk.apply(ended(false));
        assert_eq!(talk.take_actions(), [Action::Send("dois".into())]);
        talk.interrupt();
        talk.apply(ended(true));
        assert_eq!(talk.take_actions(), [Action::Interrupt]);
        assert!(talk.held);
        talk.resume();
        assert_eq!(talk.take_actions(), [Action::Send("tres".into())]);
    }

    #[test]
    fn an_urgent_message_goes_before_the_queue_and_two_of_them_are_both_kept() {
        let mut talk = Talk::default();
        talk.send("um");
        talk.send("dois");
        talk.send_now("primeira");
        talk.send_now("segunda");
        talk.take_actions();
        talk.apply(ended(true));
        assert_eq!(talk.take_actions(), [Action::Send("segunda".into())]);
        assert_eq!(texts(&talk), ["primeira", "dois"]);
    }

    #[test]
    fn a_request_is_answered_once_and_only_by_its_own_id() {
        let mut talk = Talk::default();
        talk.send("um");
        talk.take_actions();
        for id in ["r1", "r2"] {
            talk.apply(ChatEvent::Permission(Permission::new(id, "Bash", "ls")));
        }
        assert!(talk.answer("r2", true));
        assert!(!talk.answer("r2", true));
        assert!(matches!(
            talk.take_actions().as_slice(),
            [Action::Answer(permission, true)] if permission.id() == "r2"
        ));
        talk.apply(ChatEvent::PermissionWithdrawn("r1".into()));
        assert!(!talk.answer("r1", true));
    }

    #[test]
    fn queued_messages_are_edited_by_id_even_after_moving() {
        let mut talk = Talk::default();
        for text in ["um", "dois", "tres"] {
            talk.send(text);
        }
        let third = talk.queue[1].id;
        assert!(talk.move_queued(third, true));
        assert!(!talk.move_queued(third, true));
        assert!(talk.edit_queued(third, " novo "));
        assert_eq!(texts(&talk), ["novo", "dois"]);
        assert_eq!(talk.remove_queued(third).as_deref(), Some("novo"));
        assert_eq!(talk.remove_queued(third), None);
    }

    #[test]
    fn a_message_that_never_left_or_has_a_credential_does_not_look_sent() {
        let mut talk = Talk::default();
        talk.send("um");
        talk.not_sent("um".into());
        talk.stop_everything();
        assert!(talk.entries.is_empty() && talk.held);
        assert!(!talk.may_leave());
        talk.take_actions();
        talk.send_now("use Bearer abcdefghijklmnop1234567890");
        assert!(talk.take_actions().is_empty());
    }

    #[test]
    fn every_change_has_a_newer_version() {
        let mut talk = Talk::default();
        talk.apply(ChatEvent::Text("a".into()));
        let first = talk.entries[0].version;
        talk.apply(ChatEvent::Text("b".into()));
        let second = talk.entries[0].version;
        talk.apply(ChatEvent::TextEnded);
        assert!(first < second && second < talk.entries[0].version);
        assert_eq!(talk.entries.len(), 1);
    }
}
