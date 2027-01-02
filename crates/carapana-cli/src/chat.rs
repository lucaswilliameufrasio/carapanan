//! `carapanan chat`: a conversation with Claude Code or OpenCode in the terminal.

mod view;

use carapana_coordinator::{
    Chat, ChatMode, Conversation, Engine, Home, Model, Opening, Permission, Store, Talk,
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
    env,
    error::Error,
    io::{self, IsTerminal, Write},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use view::Drawn;

const PAGE: usize = 10;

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
    /// Talk to OpenCode instead of Claude Code.
    #[arg(long, conflicts_with = "card")]
    opencode: bool,
}

/// What the screen asks that the conversation itself does not do.
#[derive(Debug, PartialEq)]
enum Action {
    /// Leave for a saved conversation or for a new one.
    Open(Option<Chat>),
    ShowChanges,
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

/// Commands this screen answers by itself. The others go to the agent.
const COMMANDS: [(&str, &str); 13] = [
    ("agora", "Interrompe e envia esta mensagem já: /agora TEXTO"),
    ("ajuda", "Mostra as teclas"),
    ("card", "Transforma a conversa em cards propostos"),
    ("esforco", "Escolhe o esforço de raciocínio"),
    ("fila", "Vê, edita, move ou remove mensagens da fila"),
    ("modelo", "Escolhe o modelo; /modelo TEXTO filtra a lista"),
    ("modo", "Troca entre Planejar, Perguntar e Editar"),
    ("mudancas", "Mostra as mudanças na pasta"),
    ("nova", "Começa outra conversa"),
    ("pausar", "Para o agente e segura a fila"),
    ("retomar", "Solta a fila"),
    ("sessoes", "Volta a uma conversa desta pasta"),
    ("sair", "Fecha o chat"),
];

/// What the terminal adds to a conversation: the draft, the panels and the position.
struct App {
    place: String,
    agent: Option<String>,
    talk: Talk,
    input: Input,
    /// Messages already sent, for the up arrow.
    sent: Vec<String>,
    recalled: Option<usize>,
    /// The request the choice below is about.
    asked: Option<String>,
    /// Nothing is selected when a request appears, so a key typed before it cannot decide.
    choice: Option<bool>,
    permission_scroll: usize,
    chats: Vec<Chat>,
    panel: Panel,
    /// What the models on the list must have in their name.
    wanted_model: String,
    palette_row: usize,
    palette_closed: bool,
    expanded: bool,
    /// Rows above the end of the conversation.
    scroll: usize,
    quit_armed: bool,
    plain: bool,
    drawn: Vec<Drawn>,
    actions: Vec<Action>,
}

impl App {
    fn new(place: String, agent: Option<String>) -> Self {
        Self {
            place,
            agent,
            talk: Talk::default(),
            input: Input::default(),
            sent: Vec::new(),
            recalled: None,
            asked: None,
            choice: None,
            permission_scroll: 0,
            chats: Vec::new(),
            panel: Panel::None,
            wanted_model: String::new(),
            palette_row: 0,
            palette_closed: false,
            expanded: false,
            scroll: 0,
            quit_armed: false,
            plain: env::var_os("NO_COLOR").is_some(),
            drawn: Vec::new(),
            actions: Vec::new(),
        }
    }

    /// A choice made for one request never answers the next one.
    fn follow_request(&mut self) {
        let current = self.talk.permissions.front().map(Permission::id);
        if current != self.asked.as_deref() {
            self.asked = current.map(str::to_owned);
            self.choice = None;
            self.permission_scroll = 0;
        }
    }

    fn submit(&mut self) {
        let text = self.input.text.trim().to_owned();
        if text.is_empty() || !self.talk.accepts(&text) {
            return;
        }
        self.input.take();
        self.recalled = None;
        self.palette_closed = false;
        self.scroll = 0;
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
        self.talk.send(&text);
    }

    fn run_command(&mut self, name: &str, rest: &str) {
        match name {
            "agora" if rest.is_empty() => {
                self.talk.notice("Escreva a mensagem depois de /agora.");
            }
            "agora" => self.talk.send_now(rest),
            "ajuda" => self.panel = Panel::Help,
            "card" => self.talk.propose_cards(),
            "esforco" if self.talk.efforts().is_empty() => {
                self.talk.notice("Este modelo não tem escolha de esforço.");
            }
            "esforco" => self.panel = Panel::Efforts(0),
            "fila" => self.panel = Panel::Queue(0),
            "modelo" => {
                self.wanted_model = rest.to_lowercase();
                self.panel = Panel::Models(0);
            }
            "modo" => self.next_mode(),
            "mudancas" => self.actions.push(Action::ShowChanges),
            "nova" => self.actions.push(Action::Open(None)),
            "pausar" => self.talk.pause(),
            "retomar" => self.talk.resume(),
            "sessoes" => self.panel = Panel::Chats(0),
            _ => self.actions.push(Action::Quit),
        }
    }

    fn models(&self) -> Vec<&Model> {
        self.talk
            .models
            .iter()
            .filter(|model| {
                [&model.name, &model.value]
                    .iter()
                    .any(|text| text.to_lowercase().contains(&self.wanted_model))
            })
            .collect()
    }

    fn next_mode(&mut self) {
        self.talk.set_mode(match self.talk.mode {
            ChatMode::Plan => ChatMode::Ask,
            ChatMode::Ask => ChatMode::Edit,
            ChatMode::Edit => ChatMode::Plan,
        });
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
            .talk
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
            if self.talk.busy {
                self.talk.interrupt();
            } else if !self.input.text.is_empty() {
                self.input.take();
            } else if armed {
                self.actions.push(Action::Quit);
            } else {
                self.quit_armed = true;
            }
            return;
        }
        self.follow_request();
        if !self.talk.permissions.is_empty() {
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
            KeyCode::Esc => self.talk.interrupt(),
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
            KeyCode::Esc => self.talk.interrupt(),
            KeyCode::Enter => {
                if let (Some(allow), Some(id)) = (self.choice.take(), &self.asked) {
                    self.talk.answer(id, allow);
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
        let efforts = self.talk.efforts().to_vec();
        let length = match &self.panel {
            Panel::Models(_) => self.models().len(),
            Panel::Efforts(_) => efforts.len(),
            Panel::Chats(_) => self.chats.len(),
            Panel::Queue(_) => self.talk.queue.len(),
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
                    let model = self.models()[selected].value.clone();
                    self.panel = Panel::None;
                    self.talk.set_model(&model);
                }
                Panel::Efforts(_) => {
                    self.panel = Panel::None;
                    self.talk.set_effort(&efforts[selected]);
                }
                Panel::Chats(_) => {
                    let chat = self.chats[selected].clone();
                    self.panel = Panel::None;
                    self.actions.push(Action::Open(Some(chat)));
                }
                Panel::Queue(_) => {
                    self.panel = Panel::None;
                    if !self.input.text.is_empty() {
                        self.talk
                            .notice("Envie ou apague o rascunho antes de editar a fila.");
                    } else if let Some(text) = self.talk.remove_queued(self.talk.queue[selected].id)
                    {
                        self.input.set(text);
                    }
                }
                Panel::None | Panel::Help | Panel::Changes { .. } => {}
            },
            KeyCode::Char(key) if matches!(self.panel, Panel::Queue(_)) => {
                let id = self.talk.queue[selected].id;
                match key {
                    'd' => {
                        self.talk.remove_queued(id);
                    }
                    '-' if self.talk.move_queued(id, true) => {
                        self.panel = Panel::Queue(selected - 1);
                    }
                    '+' if self.talk.move_queued(id, false) => {
                        self.panel = Panel::Queue(selected + 1);
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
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
    let home = Home::new(user_data_directory()?)?;
    let mut opening = if let Some(id) = args.card {
        Opening::of_card(&home, id)?
    } else {
        let engine = if args.opencode {
            Engine::OpenCode
        } else {
            Engine::Claude
        };
        let store = home.store()?;
        let workspace = args.folder.canonicalize()?;
        let chats = store.chats(&workspace)?;
        let chosen = if args.continue_latest {
            Some(
                chats
                    .iter()
                    .find(|chat| !args.opencode || chat.engine == engine)
                    .ok_or("no conversation in this folder yet")?,
            )
        } else {
            chats
                .iter()
                .find(|chat| Some(&chat.session) == args.resume.as_ref())
        };
        Opening {
            resume: args.resume.or(chosen.map(|chat| chat.session.clone())),
            title: chosen.map(|chat| chat.title.clone()),
            agent: args.agent.or(chosen.and_then(|chat| chat.agent.clone())),
            engine: chosen.map_or(engine, |chat| chat.engine),
            trusted: trusted(&store, &workspace)?,
            workspace,
            ..Opening::default()
        }
    };
    opening.model = args.model;
    home.ready(opening.engine)?;
    let place = match (&opening.title, opening.card) {
        (Some(title), Some(_)) => title.clone(),
        _ => opening.workspace.display().to_string(),
    };
    let mut app = App::new(place, opening.agent.clone());
    let mut conversation = Conversation::open(&home, opening)?;

    let stop = Arc::new(AtomicBool::new(false));
    for signal in [signal_hook::consts::SIGTERM, signal_hook::consts::SIGHUP] {
        signal_hook::flag::register(signal, Arc::clone(&stop))?;
    }
    let mut terminal = ratatui::init();
    let _ = execute!(io::stdout(), EnableBracketedPaste);
    let result = converse(&mut terminal, &mut conversation, &mut app, &stop);
    let _ = execute!(io::stdout(), DisableBracketedPaste);
    ratatui::restore();
    if let Some(id) = conversation.session() {
        println!("Para voltar a esta conversa: carapanan chat --resume {id}");
    }
    result
}

fn converse(
    terminal: &mut ratatui::DefaultTerminal,
    conversation: &mut Conversation,
    app: &mut App,
    stop: &AtomicBool,
) -> Result<(), Box<dyn Error>> {
    let mut changed = true;
    while !stop.load(Ordering::Acquire) {
        if matches!(app.panel, Panel::Chats(_)) {
            app.chats = conversation.saved()?;
        }
        let event = if event::poll(Duration::from_millis(40))? {
            Some(event::read()?)
        } else {
            None
        };
        changed |= event.is_some();
        // The screen works on the talk itself; the conversation only carries it.
        std::mem::swap(&mut app.talk, &mut conversation.talk);
        match event {
            Some(Event::Key(key)) if key.kind != KeyEventKind::Release => app.key(key),
            Some(Event::Paste(text)) => app.paste(&text),
            _ => {}
        }
        std::mem::swap(&mut app.talk, &mut conversation.talk);
        for action in std::mem::take(&mut app.actions) {
            match action {
                Action::Quit => return Ok(()),
                Action::Open(chat) => {
                    if let Err(error) = conversation.switch(chat) {
                        conversation.talk.notice(format!("Não deu certo: {error}"));
                    }
                    app.agent.clone_from(&conversation.agent);
                }
                Action::ShowChanges => match conversation.changes() {
                    Ok(text) => app.panel = Panel::Changes { text, scroll: 0 },
                    Err(error) => conversation
                        .talk
                        .notice(format!("Não consegui ler as mudanças: {error}")),
                },
            }
        }
        changed |= conversation.pump();
        if changed {
            std::mem::swap(&mut app.talk, &mut conversation.talk);
            let drawn = terminal.draw(|frame| view::draw(frame, app)).map(|_| ());
            std::mem::swap(&mut app.talk, &mut conversation.talk);
            drawn?;
        }
        changed = false;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
