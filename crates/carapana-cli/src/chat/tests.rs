use super::*;
use carapana_coordinator::{Action as Asked, ChatEvent, SlashCommand};
use ratatui::{Terminal, backend::TestBackend};

fn app() -> App {
    let mut app = App::new("/loja".into(), None);
    app.plain = true;
    app
}

fn press(app: &mut App, code: KeyCode) {
    app.key(KeyEvent::new(code, KeyModifiers::NONE));
}

fn write(app: &mut App, text: &str) {
    for character in text.chars() {
        press(app, KeyCode::Char(character));
    }
}

fn say(app: &mut App, text: &str) {
    write(app, text);
    press(app, KeyCode::Enter);
}

fn screen(app: &mut App, width: u16, height: u16) -> String {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal.draw(|frame| view::draw(frame, app)).unwrap();
    let buffer = terminal.backend().buffer();
    buffer
        .content()
        .chunks(usize::from(width))
        .map(|row| row.iter().map(|cell| cell.symbol()).collect::<String>())
        .collect::<Vec<_>>()
        .join("\n")
}

fn ended() -> ChatEvent {
    ChatEvent::TurnEnded {
        interrupted: false,
        error: None,
    }
}

fn asked(detail: &str) -> ChatEvent {
    ChatEvent::Permission(Permission::new("r1", "Bash", detail))
}

#[test]
fn a_busy_agent_gets_the_next_message_from_the_queue_in_order() {
    let mut app = app();
    say(&mut app, "um");
    say(&mut app, "dois");
    say(&mut app, "tres");
    assert_eq!(app.talk.take_actions(), [Asked::Send("um".into())]);
    assert!(screen(&mut app, 80, 24).contains("na fila 1: dois"));
    app.talk.take_actions();
    app.talk.apply(ended());
    assert_eq!(app.talk.take_actions(), [Asked::Send("dois".into())]);
}

#[test]
fn a_request_needs_a_choice_and_what_was_being_typed_cannot_allow_it() {
    let mut app = app();
    say(&mut app, "um");
    write(&mut app, "rascunho");
    app.talk.take_actions();
    app.talk.apply(asked("rm a.txt"));
    write(&mut app, " mais texto");
    press(&mut app, KeyCode::Enter);
    app.paste("1\n");
    assert!(app.talk.take_actions().is_empty());
    assert!(screen(&mut app, 80, 24).contains("rm a.txt"));
    press(&mut app, KeyCode::Char('2'));
    press(&mut app, KeyCode::Enter);
    assert!(matches!(
        app.talk.take_actions().as_slice(),
        [Asked::Answer(_, false)]
    ));
    assert_eq!(app.input.text, "rascunho1\n");
}

#[test]
fn a_long_request_says_that_there_is_more_and_hidden_characters_are_shown() {
    let mut app = app();
    let detail = (0..60)
        .map(|line| format!("linha {line}"))
        .collect::<Vec<_>>()
        .join("\n");
    app.talk
        .apply(asked(&format!("echo \u{202e}oi\u{1b}[2J\n{detail}")));
    let shown = screen(&mut app, 80, 24);
    assert!(shown.contains("\\u{202e}oi\\u{1b}[2J"), "{shown}");
    assert!(shown.contains("linhas abaixo"), "{shown}");
    for _ in 0..10 {
        press(&mut app, KeyCode::PageDown);
    }
    assert!(screen(&mut app, 80, 24).contains("linha 59"));
}

#[test]
fn streamed_text_becomes_one_answer_and_actions_open_on_demand() {
    let mut app = app();
    for part in ["Vou ", "**ler**"] {
        app.talk.apply(ChatEvent::Text(part.into()));
    }
    app.talk.apply(ChatEvent::TextEnded);
    app.talk.apply(ChatEvent::Tool {
        id: "t".into(),
        name: "Read".into(),
        detail: "a.rs".into(),
    });
    app.talk.apply(ChatEvent::ToolEnded {
        id: "t".into(),
        failed: false,
        output: "fn main".into(),
    });
    let shown = screen(&mut app, 80, 24);
    assert!(shown.contains("● Vou ler"), "{shown}");
    assert!(shown.contains("✓ Read a.rs"), "{shown}");
    assert!(!shown.contains("fn main"));
    app.key(KeyEvent::new(KeyCode::Char('o'), KeyModifiers::CONTROL));
    assert!(screen(&mut app, 80, 24).contains("fn main"));
}

#[test]
fn commands_are_found_by_typing_and_claude_commands_are_sent_to_it() {
    let mut app = app();
    app.talk.apply(ChatEvent::Ready {
        models: vec![],
        commands: vec![SlashCommand {
            name: "compact".into(),
            description: "Free up context".into(),
        }],
    });
    write(&mut app, "/comp");
    assert!(screen(&mut app, 80, 24).contains("/compact"));
    press(&mut app, KeyCode::Enter);
    assert_eq!(app.talk.take_actions(), [Asked::Send("/compact".into())]);
    app.talk.apply(ended());
    say(&mut app, "/fil");
    assert_eq!(app.panel, Panel::Queue(0));
}

#[test]
fn the_end_of_a_long_conversation_is_visible_and_it_scrolls() {
    let mut app = app();
    for index in 0..200 {
        app.talk.apply(ChatEvent::User(format!(
            "mensagem {index} {}",
            "x".repeat(100)
        )));
    }
    assert!(screen(&mut app, 60, 20).contains("mensagem 199"));
    for _ in 0..200 {
        press(&mut app, KeyCode::PageUp);
    }
    assert!(screen(&mut app, 60, 20).contains("mensagem 0 "));
}

#[test]
fn short_messages_after_a_long_answer_are_visible() {
    let mut app = app();
    app.talk.apply(ChatEvent::Text("linha\n".repeat(300)));
    app.talk.apply(ChatEvent::TextEnded);
    app.talk.apply(ChatEvent::User("curta".into()));
    app.talk.apply(ChatEvent::Text("resposta final".into()));
    let shown = screen(&mut app, 80, 24);
    assert!(
        shown.contains("curta") && shown.contains("resposta final"),
        "{shown}"
    );
}

#[test]
fn a_credential_is_not_sent() {
    let mut app = app();
    say(&mut app, "use Bearer abcdefghijklmnop1234567890");
    assert!(app.talk.take_actions().is_empty());
    assert!(!app.input.text.is_empty());
}

#[test]
fn the_draft_wraps_with_wide_and_accented_letters() {
    let mut app = app();
    app.paste("ação 日本 ação\nfim");
    press(&mut app, KeyCode::Left);
    press(&mut app, KeyCode::Backspace);
    assert_eq!(app.input.text, "ação 日本 ação\nfm");
    press(&mut app, KeyCode::Up);
    write(&mut app, "!");
    assert_eq!(app.input.text, "ação 日本 ação!\nfm");
    screen(&mut app, 40, 12);
}

#[test]
fn a_choice_made_for_one_request_does_not_answer_the_next() {
    let mut app = app();
    say(&mut app, "um");
    app.talk.apply(asked("ls"));
    press(&mut app, KeyCode::Char('1'));
    app.talk.apply(ChatEvent::PermissionWithdrawn("r1".into()));
    app.talk.apply(ChatEvent::Permission(Permission::new(
        "r2", "Bash", "rm a.txt",
    )));
    app.talk.take_actions();
    press(&mut app, KeyCode::Enter);
    assert!(app.talk.take_actions().is_empty());
}
