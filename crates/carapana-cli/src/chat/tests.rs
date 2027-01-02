use super::*;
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
    assert_eq!(app.actions, [Action::Send("um".into())]);
    assert!(screen(&mut app, 80, 24).contains("na fila 1: dois"));
    app.actions.clear();
    app.apply(ended());
    assert_eq!(app.actions, [Action::Send("dois".into())]);
}

#[test]
fn stopping_holds_the_queue_until_the_operator_resumes() {
    let mut app = app();
    say(&mut app, "um");
    say(&mut app, "dois");
    app.actions.clear();
    press(&mut app, KeyCode::Esc);
    assert_eq!(app.actions, [Action::Interrupt]);
    app.actions.clear();
    app.apply(ChatEvent::TurnEnded {
        interrupted: true,
        error: None,
    });
    assert!(app.actions.is_empty());
    say(&mut app, "/retomar");
    assert_eq!(app.actions, [Action::Send("dois".into())]);
}

#[test]
fn queued_or_unsent_messages_are_never_lost() {
    let mut app = app();
    say(&mut app, "um");
    app.not_sent("um".into());
    app.stop_everything();
    assert!(app.entries.is_empty() && app.held);
    app.actions.clear();
    say(&mut app, "/nova");
    assert!(app.actions.is_empty());
    assert_eq!(app.queue, ["um"]);
    say(&mut app, "/retomar");
    assert_eq!(app.actions, [Action::Send("um".into())]);
}

#[test]
fn an_urgent_message_interrupts_and_goes_before_the_queue() {
    let mut app = app();
    say(&mut app, "um");
    say(&mut app, "dois");
    say(&mut app, "/agora pare e leia isto");
    app.actions.clear();
    app.apply(ChatEvent::TurnEnded {
        interrupted: true,
        error: None,
    });
    assert_eq!(app.actions, [Action::Send("pare e leia isto".into())]);
    assert_eq!(app.queue, ["dois"]);
}

#[test]
fn a_request_needs_a_choice_and_what_was_being_typed_cannot_allow_it() {
    let mut app = app();
    say(&mut app, "um");
    write(&mut app, "rascunho");
    app.actions.clear();
    app.apply(asked("rm a.txt"));
    write(&mut app, " mais texto");
    press(&mut app, KeyCode::Enter);
    app.paste("1\n");
    assert!(app.actions.is_empty());
    assert!(screen(&mut app, 80, 24).contains("rm a.txt"));
    press(&mut app, KeyCode::Char('2'));
    press(&mut app, KeyCode::Enter);
    assert!(matches!(app.actions.as_slice(), [Action::Answer(_, false)]));
    assert_eq!(app.input.text, "rascunho1\n");
}

#[test]
fn stopping_denies_what_was_asked() {
    let mut app = app();
    say(&mut app, "um");
    app.apply(asked("rm a.txt"));
    app.actions.clear();
    press(&mut app, KeyCode::Esc);
    assert!(matches!(
        app.actions.as_slice(),
        [Action::Answer(_, false), Action::Interrupt]
    ));
}

#[test]
fn a_long_request_says_that_there_is_more_and_hidden_characters_are_shown() {
    let mut app = app();
    let detail = (0..60)
        .map(|line| format!("linha {line}"))
        .collect::<Vec<_>>()
        .join("\n");
    app.apply(asked(&format!("echo \u{202e}oi\u{1b}[2J\n{detail}")));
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
        app.apply(ChatEvent::Text(part.into()));
    }
    app.apply(ChatEvent::TextEnded);
    app.apply(ChatEvent::Tool {
        id: "t".into(),
        name: "Read".into(),
        detail: "a.rs".into(),
    });
    app.apply(ChatEvent::ToolEnded {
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
    app.apply(ChatEvent::Ready {
        models: vec![],
        commands: vec![SlashCommand {
            name: "compact".into(),
            description: "Free up context".into(),
        }],
    });
    write(&mut app, "/comp");
    assert!(screen(&mut app, 80, 24).contains("/compact"));
    press(&mut app, KeyCode::Enter);
    assert_eq!(app.actions, [Action::Send("/compact".into())]);
    app.apply(ended());
    say(&mut app, "/fil");
    assert_eq!(app.panel, Panel::Queue(0));
}

#[test]
fn the_end_of_a_long_conversation_is_visible_and_it_scrolls() {
    let mut app = app();
    for index in 0..200 {
        app.apply(ChatEvent::User(format!(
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
    app.apply(ChatEvent::Text("linha\n".repeat(300)));
    app.apply(ChatEvent::TextEnded);
    app.apply(ChatEvent::User("curta".into()));
    app.apply(ChatEvent::Text("resposta final".into()));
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
    assert!(app.actions.is_empty());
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
