//! `carapanan chat`: a conversation with Claude Code in the terminal.

mod view;

use carapana_coordinator::{
    Chat, ChatEvent, ChatMode, ChatOptions, ClaudeChat, ClaudeExecutor, Model, Permission, Role,
    SlashCommand, Stage, Store, TaskState, ask, load_roles, session_history, workspace_changes,
};
use carapana_storage::user_data_directory;
use clap::Args;
use crossterm::{
    event::{
        self, DisableBracketedPaste, EnableBracketedPaste, Event, KeyCode, KeyEvent, KeyEventKind,
        KeyModifiers,
    },
    execute,
};
use std::{
    collections::VecDeque,
    env,
    error::Error,
    io::{self, IsTerminal, Write},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, TryRecvError},
    },
    thread,
    time::Duration,
};
use view::{Entry, EntryKind, ToolState};

const PAGE: usize = 10;
const MAX_CARD_MESSAGE_BYTES: usize = 90 * 1024;

#[derive(Args)]
pub(crate) struct ChatArgs {
    /// Folder to work in.
    #[arg(default_value = ".")]
    folder: PathBuf,
    /// Talk to one of your agents, by its document name without `.md`.
    #[arg(long)]
    agent: Option<String>,
    /// Continue the latest conversation of this folder.
    #[arg(long = "continue", conflicts_with_all = ["resume", "card"])]
    continue_latest: bool,
    /// Continue a conversation by its session ID.
    #[arg(long, value_name = "SESSION", conflicts_with = "card")]
    resume: Option<String>,
    /// Open the conversation of the agent that wrote a card, in the card's worktree.
    #[arg(long, value_name = "ID", conflicts_with_all = ["agent", "folder"])]
    card: Option<i64>,
    #[arg(long)]
    model: Option<String>,
}

/// What the screen asks the outside world to do.
#[derive(Debug, PartialEq)]
enum Action {
    Send(String),
    Answer(Permission, bool),
    Interrupt,
    Mode(ChatMode),
    Model(String),
    Effort(String),
    /// Start again, in a new session or in a saved one.
    Open(Option<Chat>),
    ShowChanges,
    ProposeCard(String),
    Quit,
}

#[derive(Debug, PartialEq)]
enum Panel {
    None,
    Help,
    Models(usize),
    Efforts(usize),
    Chats(usize),
    Queue(usize),
    Changes { text: String, scroll: usize },
}

#[derive(Default)]
struct Input {
    text: String,
    /// Byte position, always at a grapheme boundary.
    cursor: usize,
}

impl Input {
    fn set(&mut self, text: String) {
        self.cursor = text.len();
        self.text = text;
    }

    fn take(&mut self) -> String {
        self.cursor = 0;
        std::mem::take(&mut self.text)
    }

    fn insert(&mut self, text: &str) {
        self.text.insert_str(self.cursor, text);
        self.cursor += text.len();
    }

    fn previous(&self) -> usize {
        use unicode_segmentation::UnicodeSegmentation;
        self.text[..self.cursor]
            .grapheme_indices(true)
            .next_back()
            .map_or(0, |(index, _)| index)
    }

    fn next(&self) -> usize {
        use unicode_segmentation::UnicodeSegmentation;
        self.text[self.cursor..]
            .graphemes(true)
            .next()
            .map_or(self.cursor, |grapheme| self.cursor + grapheme.len())
    }

    fn line_start(&self) -> usize {
        self.text[..self.cursor]
            .rfind('\n')
            .map_or(0, |index| index + 1)
    }

    fn line_end(&self) -> usize {
        self.text[self.cursor..]
            .find('\n')
            .map_or(self.text.len(), |index| self.cursor + index)
    }

    fn delete_to(&mut self, start: usize) {
        self.text.replace_range(start..self.cursor, "");
        self.cursor = start;
    }

    fn word_start(&self) -> usize {
        let before = self.text[..self.cursor].trim_end();
        before
            .char_indices()
            .rfind(|(_, character)| character.is_whitespace())
            .map_or(0, |(index, character)| index + character.len_utf8())
    }
}

/// Commands this screen answers by itself. The others go to Claude Code.
const COMMANDS: [(&str, &str); 13] = [
    ("agora", "Interrompe e envia esta mensagem já: /agora TEXTO"),
    ("ajuda", "Mostra as teclas"),
    ("card", "Transforma a conversa em cards propostos"),
    ("esforco", "Escolhe o esforço de raciocínio"),
    ("fila", "Vê, edita, move ou remove mensagens da fila"),
    ("modelo", "Escolhe o modelo"),
    ("modo", "Troca entre Planejar, Perguntar e Editar"),
    ("mudancas", "Mostra as mudanças na pasta"),
    ("nova", "Começa outra conversa"),
    ("pausar", "Para o agente e segura a fila"),
    ("retomar", "Solta a fila"),
    ("sessoes", "Volta a uma conversa desta pasta"),
    ("sair", "Fecha o chat"),
];

struct App {
    place: String,
    agent: Option<String>,
    entries: Vec<Entry>,
    input: Input,
    /// Messages already sent, for the up arrow.
    sent: Vec<String>,
    recalled: Option<usize>,
    queue: VecDeque<String>,
    /// The queue waits for the operator.
    held: bool,
    busy: bool,
    /// A message that replaces what the agent was doing.
    urgent: Option<String>,
    permissions: VecDeque<Permission>,
    /// Nothing is selected when a request appears, so a key typed before it cannot decide.
    choice: Option<bool>,
    permission_scroll: usize,
    mode: ChatMode,
    model: String,
    effort: Option<String>,
    models: Vec<Model>,
    commands: Vec<SlashCommand>,
    quota: Option<(u8, u8)>,
    chats: Vec<Chat>,
    session: Option<String>,
    panel: Panel,
    palette_row: usize,
    palette_closed: bool,
    expanded: bool,
    /// Rows above the end of the conversation.
    scroll: usize,
    quit_armed: bool,
    proposing: bool,
    plain: bool,
    actions: Vec<Action>,
}

impl App {
    fn new(place: String, agent: Option<String>) -> Self {
        Self {
            place,
            agent,
            entries: Vec::new(),
            input: Input::default(),
            sent: Vec::new(),
            recalled: None,
            queue: VecDeque::new(),
            held: false,
            busy: false,
            urgent: None,
            permissions: VecDeque::new(),
            choice: None,
            permission_scroll: 0,
            mode: ChatMode::default(),
            model: String::new(),
            effort: None,
            models: Vec::new(),
            commands: Vec::new(),
            quota: None,
            chats: Vec::new(),
            session: None,
            panel: Panel::None,
            palette_row: 0,
            palette_closed: false,
            expanded: false,
            scroll: 0,
            quit_armed: false,
            proposing: false,
            plain: env::var_os("NO_COLOR").is_some(),
            actions: Vec::new(),
        }
    }

    fn push(&mut self, kind: EntryKind) {
        self.entries.push(Entry::new(kind));
    }

    fn notice(&mut self, text: impl Into<String>) {
        self.push(EntryKind::Notice(text.into()));
    }

    fn apply(&mut self, event: ChatEvent) {
        match event {
            ChatEvent::Ready { models, commands } => {
                self.models = models;
                self.commands = commands;
            }
            ChatEvent::Session { id, model } => {
                self.session = Some(id);
                self.model = model;
            }
            ChatEvent::Mode(mode) => self.mode = mode,
            ChatEvent::Model(model) => self.model = model,
            ChatEvent::User(text) => self.push(EntryKind::User(text)),
            ChatEvent::Text(text) => {
                if let Some(Entry {
                    kind: EntryKind::Answer { text: answer, open },
                    ..
                }) = self.entries.last_mut()
                    && *open
                {
                    answer.push_str(&text);
                    if let Some(entry) = self.entries.last_mut() {
                        entry.changed();
                    }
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
            ChatEvent::ToolEnded { id, failed, output } => {
                for entry in self.entries.iter_mut().rev() {
                    if let EntryKind::Tool {
                        id: tool,
                        output: shown,
                        state,
                        ..
                    } = &mut entry.kind
                        && *tool == id
                    {
                        *shown = output;
                        *state = if failed {
                            ToolState::Failed
                        } else {
                            ToolState::Done
                        };
                        entry.changed();
                        break;
                    }
                }
            }
            ChatEvent::Permission(permission) => {
                if self.permissions.is_empty() {
                    self.choice = None;
                    self.permission_scroll = 0;
                }
                self.permissions.push_back(permission);
            }
            ChatEvent::PermissionWithdrawn(id) => {
                let front = self
                    .permissions
                    .front()
                    .is_some_and(|permission| permission.is_withdrawn_by(&id));
                self.permissions
                    .retain(|permission| !permission.is_withdrawn_by(&id));
                if front {
                    self.choice = None;
                    self.permission_scroll = 0;
                }
            }
            ChatEvent::Quota {
                five_hours,
                seven_days,
            } => self.quota = Some((five_hours, seven_days)),
            ChatEvent::TurnEnded { interrupted, error } => self.end_turn(interrupted, error),
            ChatEvent::Refused(reason) => {
                self.notice(format!("O Claude Code recusou: {reason}"));
            }
            ChatEvent::Closed(reason) => {
                self.stop_everything();
                self.notice(format!(
                    "O Claude Code fechou. A próxima mensagem abre a conversa de novo. {reason}"
                ));
            }
        }
    }

    fn close_answer(&mut self) {
        if let Some(Entry {
            kind: EntryKind::Answer { open, .. },
            ..
        }) = self.entries.last_mut()
        {
            *open = false;
        }
    }

    fn stop_tools(&mut self) {
        for entry in &mut self.entries {
            if let EntryKind::Tool { state, .. } = &mut entry.kind
                && *state == ToolState::Running
            {
                *state = ToolState::Stopped;
                entry.changed();
            }
        }
    }

    /// The process is gone: nothing it asked for is still waiting.
    fn stop_everything(&mut self) {
        self.close_answer();
        self.stop_tools();
        self.busy = false;
        self.permissions.clear();
        self.choice = None;
        if let Some(text) = self.urgent.take() {
            self.queue.push_front(text);
        }
        self.held = !self.queue.is_empty();
    }

    fn end_turn(&mut self, interrupted: bool, error: Option<String>) {
        self.close_answer();
        self.stop_tools();
        self.busy = false;
        if let Some(text) = self.urgent.take() {
            self.send(text);
            return;
        }
        if let Some(error) = error {
            self.notice(format!("O Claude Code parou: {error}"));
            self.hold_queue();
        } else if interrupted {
            self.notice("Interrompido.");
            self.hold_queue();
        } else if !self.held
            && let Some(text) = self.queue.pop_front()
        {
            self.send(text);
        }
    }

    fn hold_queue(&mut self) {
        if !self.queue.is_empty() {
            self.held = true;
            self.notice(format!(
                "{} na fila, parada. /retomar solta a fila.",
                self.queue.len()
            ));
        }
    }

    fn send(&mut self, text: String) {
        self.push(EntryKind::User(text.clone()));
        self.busy = true;
        self.scroll = 0;
        self.actions.push(Action::Send(text));
    }

    fn interrupt(&mut self) {
        // A request left open would keep the agent waiting for it.
        while let Some(permission) = self.permissions.pop_front() {
            self.actions.push(Action::Answer(permission, false));
        }
        self.choice = None;
        if self.busy {
            self.actions.push(Action::Interrupt);
        }
    }

    fn submit(&mut self) {
        let text = self.input.text.trim().to_owned();
        if text.is_empty() {
            return;
        }
        if carapana_storage::release_is_restricted(text.as_bytes()) {
            self.notice("A mensagem parece ter uma credencial. Tire antes de enviar.");
            return;
        }
        self.input.take();
        self.recalled = None;
        self.palette_closed = false;
        if self.sent.last() != Some(&text) {
            self.sent.push(text.clone());
        }
        if let Some(command) = text.strip_prefix('/') {
            let (name, rest) = command
                .split_once(char::is_whitespace)
                .unwrap_or((command, ""));
            if COMMANDS.iter().any(|(own, _)| *own == name) {
                self.run_command(name, rest.trim());
                return;
            }
        }
        if self.busy {
            self.queue.push_back(text);
        } else {
            self.send(text);
        }
    }

    fn run_command(&mut self, name: &str, rest: &str) {
        match name {
            "agora" if rest.is_empty() => self.notice("Escreva a mensagem depois de /agora."),
            "agora" if self.busy => {
                if let Some(previous) = self.urgent.replace(rest.to_owned()) {
                    self.queue.push_front(previous);
                }
                self.interrupt();
            }
            "agora" => self.send(rest.to_owned()),
            "ajuda" => self.panel = Panel::Help,
            "card" if self.proposing => self.notice("Já estou propondo cards desta conversa."),
            "card" => match self.conversation() {
                Some(text) => {
                    self.proposing = true;
                    self.notice("Dona Zuzu está lendo a conversa para propor cards.");
                    self.actions.push(Action::ProposeCard(text));
                }
                None => self.notice("Ainda não há conversa para virar card."),
            },
            "esforco" => {
                if self.efforts().is_empty() {
                    self.notice("Este modelo não tem escolha de esforço.");
                } else {
                    self.panel = Panel::Efforts(0);
                }
            }
            "fila" => self.panel = Panel::Queue(0),
            "modelo" => self.panel = Panel::Models(0),
            "modo" => self.next_mode(),
            "mudancas" => self.actions.push(Action::ShowChanges),
            "nova" if !self.may_leave() => {}
            "nova" => self.actions.push(Action::Open(None)),
            "pausar" => {
                self.held = true;
                self.interrupt();
                self.notice("Pausado. /retomar continua com a fila.");
            }
            "retomar" => {
                self.held = false;
                if self.busy {
                    return;
                }
                match self.queue.pop_front() {
                    Some(text) => self.send(text),
                    None => self.notice("A fila está vazia. Escreva para continuar."),
                }
            }
            "sessoes" => self.panel = Panel::Chats(0),
            _ => self.actions.push(Action::Quit),
        }
    }

    /// Another conversation would take the agent and the queue away.
    fn may_leave(&mut self) -> bool {
        if self.busy {
            self.notice("Pare o agente com Esc antes de trocar de conversa.");
        } else if !self.queue.is_empty() {
            self.notice(
                "Há mensagens na fila. Envie com /retomar ou remova em /fila antes de trocar.",
            );
        } else {
            return true;
        }
        false
    }

    /// A message that never left goes back to the queue instead of looking sent.
    fn not_sent(&mut self, text: String) {
        if let Some(Entry {
            kind: EntryKind::User(shown),
            ..
        }) = self.entries.last()
            && *shown == text
        {
            self.entries.pop();
        }
        self.queue.push_front(text);
    }

    /// The efforts of the model in use. Before its name is known, the first model stands for it.
    fn efforts(&self) -> &[String] {
        self.models
            .iter()
            .find(|model| model.resolved == self.model || model.value == self.model)
            .or(self.models.first())
            .map_or(&[], |model| model.efforts.as_slice())
    }

    fn next_mode(&mut self) {
        self.mode = match self.mode {
            ChatMode::Plan => ChatMode::Ask,
            ChatMode::Ask => ChatMode::Edit,
            ChatMode::Edit => ChatMode::Plan,
        };
        self.actions.push(Action::Mode(self.mode));
    }

    /// The end of what both sides said, without tool output.
    fn conversation(&self) -> Option<String> {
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

    /// Commands that match what was typed, while the name is still being typed.
    fn palette(&self) -> Vec<(String, String)> {
        let Some(typed) = self.input.text.strip_prefix('/') else {
            return Vec::new();
        };
        if self.palette_closed || typed.contains(char::is_whitespace) {
            return Vec::new();
        }
        let own = COMMANDS
            .iter()
            .map(|(name, description)| ((*name).to_owned(), (*description).to_owned()));
        let claude = self
            .commands
            .iter()
            .map(|command| (command.name.clone(), command.description.clone()));
        let mut found: Vec<_> = own
            .chain(claude)
            .filter(|(name, _)| name.contains(typed))
            .collect();
        // Names that start with the text come first; both groups keep their order.
        found.sort_by_key(|(name, _)| !name.starts_with(typed));
        found
    }

    fn key(&mut self, key: KeyEvent) {
        let control = key.modifiers.contains(KeyModifiers::CONTROL);
        if control && key.code == KeyCode::Char('q') {
            self.actions.push(Action::Quit);
            return;
        }
        let armed = std::mem::take(&mut self.quit_armed);
        if control && key.code == KeyCode::Char('c') {
            if self.busy {
                self.interrupt();
            } else if !self.input.text.is_empty() {
                self.input.take();
            } else if armed {
                self.actions.push(Action::Quit);
            } else {
                self.quit_armed = true;
            }
            return;
        }
        if !self.permissions.is_empty() {
            self.permission_key(key);
            return;
        }
        if self.panel != Panel::None {
            self.panel_key(key);
            return;
        }
        let palette = self.palette();
        if !palette.is_empty() {
            let row = self.palette_row.min(palette.len() - 1);
            match key.code {
                KeyCode::Up => {
                    self.palette_row = row.saturating_sub(1);
                    return;
                }
                KeyCode::Down => {
                    self.palette_row = (row + 1).min(palette.len() - 1);
                    return;
                }
                KeyCode::Esc => {
                    self.palette_closed = true;
                    return;
                }
                KeyCode::Tab => {
                    self.input.set(format!("/{} ", palette[row].0));
                    return;
                }
                KeyCode::Enter => {
                    let name = &palette[row].0;
                    if name == "agora" {
                        self.input.set("/agora ".into());
                    } else {
                        self.input.set(format!("/{name}"));
                        self.submit();
                    }
                    self.palette_row = 0;
                    return;
                }
                _ => {}
            }
        }
        self.input_key(key, control);
    }

    fn input_key(&mut self, key: KeyEvent, control: bool) {
        let alternative = key
            .modifiers
            .intersects(KeyModifiers::SHIFT | KeyModifiers::ALT);
        match key.code {
            KeyCode::Enter if alternative => self.input.insert("\n"),
            KeyCode::Enter if self.input.text[..self.input.cursor].ends_with('\\') => {
                let slash = self.input.previous();
                self.input.delete_to(slash);
                self.input.insert("\n");
            }
            KeyCode::Enter => self.submit(),
            KeyCode::Esc => self.interrupt(),
            KeyCode::BackTab => self.next_mode(),
            KeyCode::PageUp => self.scroll = self.scroll.saturating_add(PAGE),
            KeyCode::PageDown => self.scroll = self.scroll.saturating_sub(PAGE),
            KeyCode::Up if self.input.line_start() == 0 => self.recall(true),
            KeyCode::Down if self.input.line_end() == self.input.text.len() => self.recall(false),
            KeyCode::Up => self.input.cursor = self.input.line_start() - 1,
            KeyCode::Down => self.input.cursor = self.input.line_end() + 1,
            KeyCode::Left => self.input.cursor = self.input.previous(),
            KeyCode::Right => self.input.cursor = self.input.next(),
            KeyCode::Home => self.input.cursor = self.input.line_start(),
            KeyCode::End => self.input.cursor = self.input.line_end(),
            KeyCode::Backspace => {
                let start = self.input.previous();
                self.input.delete_to(start);
                self.edited();
            }
            KeyCode::Delete => {
                let end = self.input.next();
                self.input.text.replace_range(self.input.cursor..end, "");
                self.edited();
            }
            KeyCode::Char(character) if control => match character {
                'a' => self.input.cursor = self.input.line_start(),
                'e' => self.input.cursor = self.input.line_end(),
                'j' => self.input.insert("\n"),
                'u' => {
                    let start = self.input.line_start();
                    self.input.delete_to(start);
                    self.edited();
                }
                'w' => {
                    let start = self.input.word_start();
                    self.input.delete_to(start);
                    self.edited();
                }
                'o' => self.expanded = !self.expanded,
                _ => {}
            },
            KeyCode::Char(character) if !key.modifiers.contains(KeyModifiers::ALT) => {
                self.input.insert(character.encode_utf8(&mut [0; 4]));
                self.edited();
            }
            _ => {}
        }
    }

    fn edited(&mut self) {
        self.recalled = None;
        self.palette_row = 0;
        if !self.input.text.starts_with('/') {
            self.palette_closed = false;
        }
    }

    fn paste(&mut self, text: &str) {
        // It goes to the draft even over a request, which only keys can answer.
        self.input
            .insert(&text.replace("\r\n", "\n").replace('\r', "\n"));
        self.edited();
    }

    fn recall(&mut self, older: bool) {
        // A draft is never replaced by an old message.
        if self.recalled.is_none() && !self.input.text.is_empty() {
            return;
        }
        let next = match (self.recalled, older) {
            (None, true) => self.sent.len().checked_sub(1),
            (Some(index), true) => Some(index.saturating_sub(1)),
            (Some(index), false) if index + 1 < self.sent.len() => Some(index + 1),
            _ => None,
        };
        self.recalled = next;
        let text = next.map(|index| self.sent[index].clone());
        self.input.set(text.unwrap_or_default());
        // A recalled command must not open the command list and capture the arrows.
        self.palette_closed = true;
    }

    fn permission_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Char('1') => self.choice = Some(true),
            KeyCode::Char('2') => self.choice = Some(false),
            KeyCode::Up | KeyCode::Down => self.choice = Some(self.choice != Some(true)),
            KeyCode::PageUp => {
                self.permission_scroll = self.permission_scroll.saturating_sub(PAGE);
            }
            KeyCode::PageDown => self.permission_scroll += PAGE,
            KeyCode::Esc => self.interrupt(),
            KeyCode::Enter => {
                if let Some(allow) = self.choice.take()
                    && let Some(permission) = self.permissions.pop_front()
                {
                    self.permission_scroll = 0;
                    self.actions.push(Action::Answer(permission, allow));
                }
            }
            _ => {}
        }
    }

    fn panel_key(&mut self, key: KeyEvent) {
        if key.code == KeyCode::Esc {
            self.panel = Panel::None;
            return;
        }
        let efforts = self.efforts().to_vec();
        let length = match &self.panel {
            Panel::Models(_) => self.models.len(),
            Panel::Efforts(_) => efforts.len(),
            Panel::Chats(_) => self.chats.len(),
            Panel::Queue(_) => self.queue.len(),
            Panel::None | Panel::Help | Panel::Changes { .. } => 0,
        };
        let row = match &mut self.panel {
            Panel::Changes { scroll, .. } => {
                match key.code {
                    KeyCode::Up => *scroll = scroll.saturating_sub(1),
                    KeyCode::Down => *scroll += 1,
                    KeyCode::PageUp => *scroll = scroll.saturating_sub(PAGE),
                    KeyCode::PageDown => *scroll += PAGE,
                    _ => {}
                }
                return;
            }
            Panel::Models(row) | Panel::Efforts(row) | Panel::Chats(row) | Panel::Queue(row) => row,
            Panel::None | Panel::Help => return,
        };
        if length == 0 {
            return;
        }
        *row = (*row).min(length - 1);
        let selected = *row;
        match key.code {
            KeyCode::Up => *row = selected.saturating_sub(1),
            KeyCode::Down => *row = (selected + 1).min(length - 1),
            KeyCode::Enter => match &self.panel {
                Panel::Models(_) => {
                    let model = self.models[selected].value.clone();
                    self.actions.push(Action::Model(model));
                    self.panel = Panel::None;
                }
                Panel::Efforts(_) if self.busy => {
                    self.panel = Panel::None;
                    self.notice("Pare o agente com Esc antes de trocar o esforço.");
                }
                Panel::Efforts(_) => {
                    self.actions.push(Action::Effort(efforts[selected].clone()));
                    self.panel = Panel::None;
                }
                Panel::Chats(_) => {
                    let chat = self.chats[selected].clone();
                    self.panel = Panel::None;
                    if self.may_leave() {
                        self.actions.push(Action::Open(Some(chat)));
                    }
                }
                Panel::Queue(_) => {
                    if !self.input.text.is_empty() {
                        self.panel = Panel::None;
                        self.notice("Envie ou apague o rascunho antes de editar a fila.");
                    } else if let Some(text) = self.queue.remove(selected) {
                        self.input.set(text);
                        self.panel = Panel::None;
                    }
                }
                Panel::None | Panel::Help | Panel::Changes { .. } => {}
            },
            KeyCode::Char('d') if matches!(self.panel, Panel::Queue(_)) => {
                self.queue.remove(selected);
            }
            KeyCode::Char('-') if matches!(self.panel, Panel::Queue(_)) && selected > 0 => {
                self.queue.swap(selected, selected - 1);
                self.panel = Panel::Queue(selected - 1);
            }
            KeyCode::Char('+')
                if matches!(self.panel, Panel::Queue(_)) && selected + 1 < length =>
            {
                self.queue.swap(selected, selected + 1);
                self.panel = Panel::Queue(selected + 1);
            }
            _ => {}
        }
    }
}

/// The running conversation and what is needed to open it again.
struct Session {
    executor: ClaudeExecutor,
    options: ChatOptions,
    chat: Option<ClaudeChat>,
    store: Store,
    data: PathBuf,
    claude_home: PathBuf,
    agent: Option<String>,
    title: Option<String>,
    proposal: Option<Receiver<Result<String, String>>>,
}

impl Session {
    fn open(&mut self) -> Result<&mut ClaudeChat, Box<dyn Error>> {
        if self.chat.is_none() {
            self.chat = Some(ClaudeChat::start(&self.executor, &self.options)?);
        }
        self.chat.as_mut().ok_or_else(|| "no conversation".into())
    }

    fn receive(&mut self, app: &mut App) -> Result<bool, Box<dyn Error>> {
        let mut changed = false;
        while let Some(event) = self.chat.as_ref().and_then(ClaudeChat::poll) {
            changed = true;
            match &event {
                ChatEvent::Session { id, .. } => {
                    self.options.resume = Some(id.clone());
                    self.remember()?;
                }
                // Opening again keeps what the operator chose.
                ChatEvent::Mode(mode) => self.options.mode = *mode,
                ChatEvent::Model(model) => self.options.model = Some(model.clone()),
                ChatEvent::Closed(_) => self.chat = None,
                _ => {}
            }
            app.apply(event);
        }
        let result = match self.proposal.as_ref().map(Receiver::try_recv) {
            Some(Ok(result)) => Some(result),
            Some(Err(TryRecvError::Disconnected)) => Some(Err("a proposta parou no meio".into())),
            Some(Err(TryRecvError::Empty)) | None => None,
        };
        if let Some(result) = result {
            changed = true;
            self.proposal = None;
            app.proposing = false;
            app.notice(match result {
                Ok(text) => text,
                Err(reason) => format!("Não consegui propor cards: {reason}"),
            });
        }
        Ok(changed)
    }

    fn remember(&mut self) -> Result<(), Box<dyn Error>> {
        if let (Some(session), Some(title)) = (&self.options.resume, &self.title) {
            self.store.save_chat(&Chat {
                session: session.clone(),
                workspace: self.options.workspace.clone(),
                title: title.clone(),
                agent: self.agent.clone(),
                updated_at_ms: super::work::now_ms()?,
            })?;
        }
        Ok(())
    }

    fn act(&mut self, action: Action, app: &mut App) -> Result<(), Box<dyn Error>> {
        match action {
            Action::Send(text) => {
                self.title.get_or_insert_with(|| {
                    text.lines()
                        .next()
                        .unwrap_or_default()
                        .chars()
                        .take(80)
                        .collect()
                });
                let sent = self.open().and_then(|chat| Ok(chat.send(&text)?));
                if let Err(error) = sent {
                    self.chat = None;
                    app.not_sent(text);
                    return Err(error);
                }
                self.remember()?;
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
            Action::Model(model) => {
                // The name on the screen changes when Claude Code accepts it.
                self.open()?.set_model(&model)?;
            }
            Action::Effort(effort) => {
                // Claude Code reads the effort only when it starts.
                self.options.effort = Some(effort.clone());
                app.effort = Some(effort);
                self.chat = None;
                self.open()?;
            }
            Action::Open(chat) => {
                self.chat = None;
                self.options.resume = chat.as_ref().map(|chat| chat.session.clone());
                self.title = chat.as_ref().map(|chat| chat.title.clone());
                app.entries.clear();
                app.queue.clear();
                app.held = false;
                app.scroll = 0;
                app.session = None;
                if let Some(chat) = chat {
                    self.set_agent(chat.agent)?;
                    app.agent = self.agent.clone();
                    self.show_history(app);
                }
                self.open()?;
            }
            Action::ShowChanges => match workspace_changes(&self.options.workspace) {
                Ok(text) => app.panel = Panel::Changes { text, scroll: 0 },
                Err(error) => app.notice(format!("Não consegui ler as mudanças: {error}")),
            },
            Action::ProposeCard(message) => {
                let (sender, receiver) = mpsc::channel();
                self.proposal = Some(receiver);
                let data = self.data.clone();
                let workspace = self.options.workspace.clone();
                let program = self.executor.program.clone();
                thread::spawn(move || {
                    let result = propose_cards(&data, &workspace, program, &message);
                    let _ = sender.send(result.map_err(|error| error.to_string()));
                });
            }
            Action::Quit => {}
        }
        Ok(())
    }

    fn set_agent(&mut self, agent: Option<String>) -> Result<(), Box<dyn Error>> {
        self.options.instructions = match &agent {
            Some(id) => Some(find_role(&self.data, id)?.instructions),
            None => None,
        };
        self.agent = agent;
        Ok(())
    }

    fn show_history(&self, app: &mut App) {
        if let Some(session) = &self.options.resume {
            for event in session_history(&self.claude_home, session) {
                app.apply(event);
            }
            app.close_answer();
            app.stop_tools();
        }
    }
}

fn find_role(data: &Path, id: &str) -> Result<Role, Box<dyn Error>> {
    load_roles(&data.join("agents"))?
        .into_iter()
        .find(|role| role.id == id)
        .ok_or_else(|| "no such agent; see `carapanan work agents`".into())
}

/// Hand the conversation to the first intake agent. The new cards copy the checks of the latest
/// card of the same repository, because a card without checks has no evidence.
fn propose_cards(
    data: &Path,
    workspace: &Path,
    program: String,
    message: &str,
) -> Result<String, Box<dyn Error>> {
    let mut store = Store::open(&data.join("coordinator.sqlite3"))?;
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
        .ok_or(
            "este projeto ainda não tem um card. Crie o primeiro com `carapanan work add`, que \
             diz como preparar e checar o projeto; os próximos copiam dele",
        )?
        .spec;
    let roles = load_roles(&data.join("agents"))?;
    let role = roles
        .iter()
        .find(|role| role.id == "dona-zuzu")
        .or_else(|| roles.iter().find(|role| role.stage == Stage::Intake))
        .ok_or("nenhum agente com `stage: intake`")?;
    let claude = ClaudeExecutor {
        program,
        timeout: Duration::from_secs(15 * 60),
        allowed_domains: Vec::new(),
    };
    let message = format!(
        "Turn what this conversation agreed on into tasks. Leave out what is already done.\n\n{message}"
    );
    let stop = AtomicBool::new(false);
    let intake = ask(&claude, &mut store, data, role, &message, &like, &stop)?;
    let mut text = format!("{}: {}", role.name, intake.answer);
    for id in intake.tasks {
        text.push_str(&format!("\n#{id} {}", store.get(id)?.spec.title));
    }
    text.push_str(
        "\nNada começa sem você: `carapanan work show ID` e `carapanan work approve ID`.",
    );
    Ok(text)
}

/// Settings, hooks and MCP servers of a folder can run commands, so the operator decides once.
fn trusted(store: &Store, workspace: &Path) -> Result<bool, Box<dyn Error>> {
    if store.trusts_workspace(workspace)? {
        return Ok(true);
    }
    println!(
        "{}\n\nEsta pasta pode ter instruções, hooks e servidores MCP que rodam comandos sem perguntar.",
        super::terminal_field(&workspace.display().to_string())
    );
    print!("Você confia nela? Sem isso o chat abre sem carregar nada dela. [s/N] ");
    io::stdout().flush()?;
    let mut answer = String::new();
    io::stdin().read_line(&mut answer)?;
    let yes = matches!(answer.trim().to_lowercase().as_str(), "s" | "sim");
    if yes {
        store.trust_workspace(workspace)?;
    }
    Ok(yes)
}

pub(crate) fn run(args: ChatArgs) -> Result<(), Box<dyn Error>> {
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        return Err("the chat needs a terminal".into());
    }
    let data = user_data_directory()?;
    let store = Store::open(&data.join("coordinator.sqlite3"))?;
    let executor = ClaudeExecutor {
        program: "claude".into(),
        timeout: Duration::ZERO,
        allowed_domains: Vec::new(),
    };
    executor.ready()?;
    let claude_home = env::var_os("CLAUDE_CONFIG_DIR")
        .map(PathBuf::from)
        .or_else(|| env::home_dir().map(|home| home.join(".claude")))
        .ok_or("no home directory")?;

    let mut options = ChatOptions {
        model: args.model,
        ..ChatOptions::default()
    };
    let mut agent = args.agent;
    let mut title = None;
    let mut place = None;
    if let Some(id) = args.card {
        let task = store.get(id)?;
        if matches!(task.state, TaskState::Running | TaskState::Publishing) {
            return Err("an agent is working on this card; wait for it to stop".into());
        }
        let (Some(session), Some(worktree)) = (task.agent_session, task.worktree) else {
            return Err("no agent worked on this card yet".into());
        };
        // What the card verified is that exact tree, so nothing changes before you choose to.
        options.mode = ChatMode::Plan;
        options.workspace = worktree.canonicalize()?;
        options.resume = Some(session);
        agent = load_roles(&data.join("agents"))?
            .into_iter()
            .find(|role| role.stage == Stage::Build)
            .map(|role| role.id);
        title = Some(format!("Card #{id}: {}", task.spec.title));
        place = title.clone();
    } else {
        options.workspace = args.folder.canonicalize()?;
        let chats = store.chats(&options.workspace)?;
        let chosen = if args.continue_latest {
            Some(chats.first().ok_or("no conversation in this folder yet")?)
        } else {
            None
        };
        options.resume = args.resume.or(chosen.map(|chat| chat.session.clone()));
        if let Some(chat) = chats
            .iter()
            .find(|chat| Some(&chat.session) == options.resume.as_ref())
        {
            title = Some(chat.title.clone());
            agent = agent.or(chat.agent.clone());
        }
        options.trust_workspace = trusted(&store, &options.workspace)?;
    }
    let place = place.unwrap_or_else(|| options.workspace.display().to_string());
    let mut app = App::new(place, agent.clone());
    app.mode = options.mode;
    let mut session = Session {
        executor,
        options,
        chat: None,
        store,
        data,
        claude_home,
        agent: None,
        title,
        proposal: None,
    };
    session.set_agent(agent)?;
    session.show_history(&mut app);
    session.open()?;

    let stop = Arc::new(AtomicBool::new(false));
    for signal in [signal_hook::consts::SIGTERM, signal_hook::consts::SIGHUP] {
        signal_hook::flag::register(signal, Arc::clone(&stop))?;
    }
    let mut terminal = ratatui::init();
    let _ = execute!(io::stdout(), EnableBracketedPaste);
    let result = converse(&mut terminal, &mut session, &mut app, &stop);
    let _ = execute!(io::stdout(), DisableBracketedPaste);
    ratatui::restore();
    if let Some(id) = &session.options.resume {
        println!("Para voltar a esta conversa: carapanan chat --resume {id}");
    }
    result
}

fn converse(
    terminal: &mut ratatui::DefaultTerminal,
    session: &mut Session,
    app: &mut App,
    stop: &AtomicBool,
) -> Result<(), Box<dyn Error>> {
    let mut changed = true;
    while !stop.load(Ordering::Acquire) {
        if matches!(app.panel, Panel::Chats(_)) {
            app.chats = session.store.chats(&session.options.workspace)?;
        }
        if changed {
            terminal.draw(|frame| view::draw(frame, app))?;
        }
        changed = false;
        if event::poll(Duration::from_millis(40))? {
            changed = true;
            match event::read()? {
                Event::Key(key) if key.kind != KeyEventKind::Release => app.key(key),
                Event::Paste(text) => app.paste(&text),
                _ => {}
            }
        }
        changed |= session.receive(app)?;
        for action in std::mem::take(&mut app.actions) {
            if action == Action::Quit {
                return Ok(());
            }
            // A conversation that cannot open or answer is shown; the screen stays.
            if let Err(error) = session.act(action, app) {
                app.stop_everything();
                app.notice(format!("Não deu certo: {error}"));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
