//! Drawing. Everything shown passes through [`clean`], because a model or a tool may have written it.

use super::{App, Panel};
use carapana_coordinator::ChatMode;
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Clear, Paragraph, Wrap},
};
use unicode_segmentation::UnicodeSegmentation;

const TOOL_PREVIEW: usize = 90;
const HIDDEN: &str = "[conteúdo protegido]";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ToolState {
    Running,
    Done,
    Failed,
    Stopped,
}

#[derive(Debug)]
pub(super) enum EntryKind {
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

/// One block of the conversation, with its lines kept until it changes.
#[derive(Debug)]
pub(super) struct Entry {
    pub(super) kind: EntryKind,
    drawn: Option<Drawn>,
}

#[derive(Debug)]
struct Drawn {
    width: u16,
    expanded: bool,
    lines: Vec<Line<'static>>,
    rows: usize,
}

impl Entry {
    pub(super) fn new(kind: EntryKind) -> Self {
        Self { kind, drawn: None }
    }

    pub(super) fn changed(&mut self) {
        self.drawn = None;
    }

    fn prepare(&mut self, width: u16, expanded: bool, close: bool, colors: &Colors) -> usize {
        if let Some(drawn) = &self.drawn
            && (drawn.width, drawn.expanded) == (width, expanded)
        {
            return drawn.rows;
        }
        let mut lines = entry_lines(&self.kind, expanded, colors);
        if !close {
            lines.insert(0, Line::default());
        }
        let rows = wrapped(lines.clone()).line_count(width);
        self.drawn = Some(Drawn {
            width,
            expanded,
            lines,
            rows,
        });
        rows
    }
}

struct Colors {
    accent: Style,
    good: Style,
    bad: Style,
    attention: Style,
    muted: Style,
    selected: Style,
}

impl Colors {
    fn new(plain: bool) -> Self {
        let color = |color| {
            if plain {
                Style::default()
            } else {
                Style::default().fg(color)
            }
        };
        Self {
            accent: color(Color::Cyan),
            good: color(Color::Green),
            bad: color(Color::Red),
            attention: color(Color::Yellow).add_modifier(Modifier::BOLD),
            muted: color(Color::DarkGray),
            selected: Style::default().add_modifier(Modifier::REVERSED),
        }
    }
}

fn clean(line: &str) -> String {
    if carapana_storage::release_is_restricted(line.as_bytes()) {
        return HIDDEN.into();
    }
    crate::terminal_field(&line.replace('\t', "    "))
}

fn wrapped(lines: Vec<Line<'static>>) -> Paragraph<'static> {
    Paragraph::new(lines).wrap(Wrap { trim: false })
}

fn shorten(text: &str, limit: usize) -> String {
    match text.char_indices().nth(limit) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text.to_owned(),
    }
}

fn entry_lines(kind: &EntryKind, expanded: bool, colors: &Colors) -> Vec<Line<'static>> {
    match kind {
        EntryKind::User(text) => text
            .lines()
            .enumerate()
            .map(|(index, line)| {
                Line::from(vec![
                    Span::styled(if index == 0 { "> " } else { "  " }, colors.accent),
                    Span::styled(clean(line), Style::default().add_modifier(Modifier::BOLD)),
                ])
            })
            .collect(),
        EntryKind::Answer { text, .. } => answer_lines(text, colors),
        EntryKind::Notice(text) => text
            .lines()
            .map(|line| Line::styled(format!("· {}", clean(line)), colors.attention))
            .collect(),
        EntryKind::Tool {
            name,
            detail,
            output,
            state,
            ..
        } => {
            let (mark, style) = match state {
                ToolState::Running => ("…", colors.accent),
                ToolState::Done => ("✓", colors.good),
                ToolState::Failed => ("✗", colors.bad),
                ToolState::Stopped => ("-", colors.muted),
            };
            let first = detail.lines().next().unwrap_or_default();
            let mut lines = vec![Line::from(vec![
                Span::styled(format!("  {mark} "), style),
                Span::raw(clean(name)),
                Span::styled(
                    format!(" {}", shorten(&clean(first), TOOL_PREVIEW)),
                    colors.muted,
                ),
            ])];
            if expanded {
                lines.extend(
                    detail
                        .lines()
                        .skip(1)
                        .map(|line| changed_line(line, colors)),
                );
                lines.extend(
                    output
                        .lines()
                        .map(|line| Line::styled(format!("    {}", clean(line)), colors.muted)),
                );
            } else if *state == ToolState::Failed
                && let Some(reason) = output.lines().find(|line| !line.trim().is_empty())
            {
                lines.push(Line::styled(
                    format!("    {}", shorten(&clean(reason), TOOL_PREVIEW)),
                    colors.muted,
                ));
            }
            lines
        }
    }
}

fn permission_lines(detail: &str, colors: &Colors) -> Vec<Line<'static>> {
    detail
        .lines()
        .map(|line| changed_line(line, colors))
        .collect()
}

fn changed_line(line: &str, colors: &Colors) -> Line<'static> {
    let style = match line.as_bytes().first() {
        Some(b'+') => colors.good,
        Some(b'-') => colors.bad,
        _ => Style::default(),
    };
    Line::styled(format!("    {}", clean(line)), style)
}

/// Headings, lists, bold and code. Anything else stays as written.
fn answer_lines(text: &str, colors: &Colors) -> Vec<Line<'static>> {
    let mut code = false;
    let mut lines = Vec::new();
    for (index, line) in text.lines().enumerate() {
        let mark = if index == 0 { "● " } else { "  " };
        let mut spans = vec![Span::styled(mark, colors.accent)];
        if let Some(language) = line.trim_start().strip_prefix("```") {
            code = !code;
            spans.push(Span::styled(
                format!("── {}", clean(language)),
                colors.muted,
            ));
        } else if code {
            spans.push(Span::styled(format!("│ {}", clean(line)), colors.accent));
        } else if line.starts_with('#') {
            spans.push(Span::styled(
                clean(line.trim_start_matches('#').trim_start()),
                Style::default().add_modifier(Modifier::BOLD),
            ));
        } else {
            inline(&clean(line), colors, &mut spans);
        }
        lines.push(Line::from(spans));
    }
    lines
}

fn inline(line: &str, colors: &Colors, spans: &mut Vec<Span<'static>>) {
    let mut rest = line;
    while let Some(start) = rest.find(['`', '*']) {
        let mark = if rest[start..].starts_with("**") {
            "**"
        } else if rest[start..].starts_with('`') {
            "`"
        } else {
            spans.push(Span::raw(rest[..=start].to_owned()));
            rest = &rest[start + 1..];
            continue;
        };
        let inside = &rest[start + mark.len()..];
        let Some(end) = inside.find(mark) else {
            break;
        };
        spans.push(Span::raw(rest[..start].to_owned()));
        let style = if mark == "`" {
            colors.accent
        } else {
            Style::default().add_modifier(Modifier::BOLD)
        };
        spans.push(Span::styled(inside[..end].to_owned(), style));
        rest = &inside[end + mark.len()..];
    }
    spans.push(Span::raw(rest.to_owned()));
}

pub(super) fn mode_name(mode: ChatMode) -> &'static str {
    match mode {
        ChatMode::Plan => "Planejar",
        ChatMode::Ask => "Perguntar",
        ChatMode::Edit => "Editar",
    }
}

pub(super) fn draw(frame: &mut Frame<'_>, app: &mut App) {
    let colors = Colors::new(app.plain);
    let area = frame.area();
    if area.width < 40 || area.height < 12 {
        frame.render_widget(
            wrapped(vec!["Aumente o terminal para 40x12. Ctrl+Q sai.".into()]),
            area,
        );
        return;
    }
    let (input, row, column) = input_rows(&app.input.text, app.input.cursor, area.width - 4);
    let limit = usize::from(area.height / 3).max(1);
    let hidden = (row + 1).saturating_sub(limit);
    let visible: Vec<Line<'static>> = input.into_iter().skip(hidden).take(limit).collect();
    let asking = !app.permissions.is_empty();
    let input_height = visible.len() as u16 + 2;
    let bottom = if let Some(permission) = app.permissions.front() {
        let rows =
            wrapped(permission_lines(&permission.detail, &colors)).line_count(area.width - 2);
        // Two borders, the line that says there is more, and the two choices.
        u16::try_from(rows + 5)
            .unwrap_or(u16::MAX)
            .clamp(6, (area.height * 2 / 3).max(6))
    } else {
        input_height
    };
    let queue_rows = if asking {
        0
    } else {
        app.queue.len().min(3) as u16
    };
    let [header, body, queue, bottom, status, hints] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(1),
        Constraint::Length(queue_rows),
        Constraint::Length(bottom),
        Constraint::Length(1),
        Constraint::Length(1),
    ])
    .areas(area);

    let agent = app
        .agent
        .as_ref()
        .map(|agent| format!(" · {}", clean(agent)))
        .unwrap_or_default();
    frame.render_widget(
        Line::from(vec![
            Span::styled("Carapanã", colors.accent.add_modifier(Modifier::BOLD)),
            Span::raw(agent),
            Span::styled(format!(" · {}", clean(&app.place)), colors.muted),
        ]),
        header,
    );
    draw_conversation(frame, body, app, &colors);
    frame.render_widget(
        Paragraph::new(
            app.queue
                .iter()
                .take(usize::from(queue_rows))
                .enumerate()
                .map(|(index, text)| {
                    let more = app.queue.len().saturating_sub(3);
                    let more = if index == 2 && more > 0 {
                        format!(" (+{more})")
                    } else {
                        String::new()
                    };
                    let first = clean(text.lines().next().unwrap_or_default());
                    Line::styled(
                        format!("  na fila {}{more}: {first}", index + 1),
                        colors.muted,
                    )
                })
                .collect::<Vec<_>>(),
        ),
        queue,
    );
    if asking {
        draw_permission(frame, bottom, app, &colors);
    } else {
        let border = if app.busy {
            colors.muted
        } else {
            colors.accent
        };
        let block = Block::bordered().border_style(border);
        let inner = block.inner(bottom);
        frame.render_widget(block, bottom);
        frame.render_widget(Paragraph::new(visible), inner);
        if app.input.text.is_empty() {
            frame.render_widget(
                Line::styled("  Escreva, ou / para comandos", colors.muted),
                inner,
            );
        }
        if app.panel == Panel::None {
            frame.set_cursor_position((inner.x + column, inner.y + (row - hidden) as u16));
        }
        draw_palette(frame, body, app, &colors);
    }
    draw_status(frame, status, app, &colors);
    let hint = if app.quit_armed {
        "Ctrl+C de novo para sair"
    } else if asking {
        "1 permitir · 2 negar · Enter confirma · Esc nega e para"
    } else if app.busy {
        "Enter põe na fila · /agora envia já · Esc para · Ctrl+O detalhes"
    } else {
        "Enter envia · Ctrl+J nova linha · Shift+Tab modo · Ctrl+O detalhes · /ajuda"
    };
    frame.render_widget(Line::styled(hint, colors.muted), hints);
    if !asking {
        draw_panel(frame, body, app, &colors);
    }
}

fn draw_conversation(frame: &mut Frame<'_>, area: Rect, app: &mut App, colors: &Colors) {
    if app.entries.is_empty() {
        frame.render_widget(
            wrapped(vec![
                Line::default(),
                "Converse com o Claude Code nesta pasta.".into(),
                Line::styled(
                    "Ele usa o seu plano e pergunta antes de mudar algo.",
                    colors.muted,
                ),
            ]),
            area,
        );
        return;
    }
    let mut total = 0;
    let mut after_tool = false;
    for entry in &mut app.entries {
        let tool = matches!(entry.kind, EntryKind::Tool { .. });
        // Actions in a row stay together.
        total += entry.prepare(area.width, app.expanded, tool && after_tool, colors);
        after_tool = tool;
    }
    let height = usize::from(area.height);
    app.scroll = app.scroll.min(total.saturating_sub(height));
    let top = total.saturating_sub(height + app.scroll);
    let mut above = 0;
    let mut skipped = 0;
    let mut lines = Vec::new();
    let mut rows = 0;
    for drawn in app.entries.iter().filter_map(|entry| entry.drawn.as_ref()) {
        if lines.is_empty() && above + drawn.rows <= top {
            above += drawn.rows;
            continue;
        }
        if lines.is_empty() {
            skipped = top - above;
        }
        lines.extend(drawn.lines.iter().cloned());
        rows += drawn.rows;
        if rows >= skipped + height {
            break;
        }
    }
    let skipped = u16::try_from(skipped).unwrap_or(u16::MAX);
    frame.render_widget(wrapped(lines).scroll((skipped, 0)), area);
}

fn draw_permission(frame: &mut Frame<'_>, area: Rect, app: &mut App, colors: &Colors) {
    let Some(permission) = app.permissions.front() else {
        return;
    };
    let title = if permission.tool == "ExitPlanMode" {
        " Começar este plano? ".to_owned()
    } else {
        format!(" Permitir {}? ", clean(&permission.tool))
    };
    let block = Block::bordered()
        .title(title)
        .border_style(colors.attention);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let [detail, more, choices] = Layout::vertical([
        Constraint::Min(1),
        Constraint::Length(1),
        Constraint::Length(2),
    ])
    .areas(inner);
    let text = wrapped(permission_lines(&permission.detail, colors));
    let rows = text.line_count(detail.width);
    let last = rows.saturating_sub(usize::from(detail.height));
    app.permission_scroll = app.permission_scroll.min(last);
    let below = last - app.permission_scroll;
    frame.render_widget(
        text.scroll((u16::try_from(app.permission_scroll).unwrap_or(u16::MAX), 0)),
        detail,
    );
    if below > 0 {
        frame.render_widget(
            Line::styled(
                format!("… mais {below} linhas abaixo (PgDn)"),
                colors.attention,
            ),
            more,
        );
    }
    let option = |label: &'static str, selected| {
        if selected {
            Line::styled(format!("> {label}"), colors.selected)
        } else {
            Line::raw(format!("  {label}"))
        }
    };
    frame.render_widget(
        Paragraph::new(vec![
            option("1. Permitir uma vez", app.choice == Some(true)),
            option("2. Negar", app.choice == Some(false)),
        ]),
        choices,
    );
}

fn draw_status(frame: &mut Frame<'_>, area: Rect, app: &App, colors: &Colors) {
    let (state, style) = if !app.permissions.is_empty() {
        ("Aguardando você", colors.attention)
    } else if app.busy {
        ("Trabalhando", colors.accent)
    } else if app.held {
        ("Fila parada", colors.attention)
    } else {
        ("Pronto", colors.good)
    };
    let mut parts = vec![format!(" · {}", mode_name(app.mode))];
    if !app.model.is_empty() {
        parts.push(clean(&app.model));
    }
    parts.extend(app.effort.clone());
    if let Some((five_hours, seven_days)) = app.quota {
        parts.push(format!(
            "plano {five_hours}% em 5h, {seven_days}% na semana"
        ));
    }
    if app.proposing {
        parts.push("propondo cards".into());
    }
    frame.render_widget(
        Line::from(vec![
            Span::styled(state, style),
            Span::raw(parts.join(" · ")),
        ]),
        area,
    );
}

fn draw_palette(frame: &mut Frame<'_>, body: Rect, app: &App, colors: &Colors) {
    let found = app.palette();
    if found.is_empty() {
        return;
    }
    let rows = found
        .into_iter()
        .map(|(name, description)| {
            let description = description.lines().next().unwrap_or_default().to_owned();
            format!("/{name:<12} {description}")
        })
        .collect();
    let height = body.height.min(10);
    let area = Rect::new(body.x, body.bottom() - height, body.width, height);
    draw_list(frame, area, " Comandos ", rows, app.palette_row, colors);
}

fn draw_list(
    frame: &mut Frame<'_>,
    area: Rect,
    title: &str,
    rows: Vec<String>,
    selected: usize,
    colors: &Colors,
) {
    let block = Block::bordered()
        .title(title.to_owned())
        .border_style(colors.accent);
    let inner = block.inner(area);
    frame.render_widget(Clear, area);
    frame.render_widget(block, area);
    let selected = selected.min(rows.len().saturating_sub(1));
    let first = (selected + 1).saturating_sub(usize::from(inner.height));
    let lines: Vec<_> = rows
        .iter()
        .enumerate()
        .skip(first)
        .map(|(index, row)| {
            let style = if index == selected {
                colors.selected
            } else {
                Style::default()
            };
            Line::styled(clean(row), style)
        })
        .collect();
    frame.render_widget(Paragraph::new(lines), inner);
}

const HELP: [&str; 13] = [
    "Enter          envia; com o agente ocupado, põe na fila",
    "Ctrl+J         nova linha (ou Alt+Enter, ou \\ e Enter)",
    "Esc            para o agente; nos menus, fecha",
    "Shift+Tab      troca o modo",
    "Ctrl+O         abre ou fecha os detalhes das ações",
    "PgUp / PgDn    rola a conversa",
    "Setas          mensagens já enviadas",
    "Ctrl+C         para, limpa o texto ou, duas vezes, sai",
    "Ctrl+Q         sai",
    "Planejar       só lê e planeja",
    "Perguntar      pergunta antes de mudar arquivo ou rodar comando",
    "Editar         muda arquivos da pasta sem perguntar",
    "/              lista os comandos",
];

fn draw_panel(frame: &mut Frame<'_>, body: Rect, app: &mut App, colors: &Colors) {
    let (title, rows, selected) = match &mut app.panel {
        Panel::None => return,
        Panel::Changes { text, scroll } => {
            let block = Block::bordered()
                .title(" Mudanças na pasta · Esc fecha ")
                .border_style(colors.accent);
            let inner = block.inner(body);
            frame.render_widget(Clear, body);
            frame.render_widget(block, body);
            let lines: Vec<_> = if text.is_empty() {
                vec!["Nenhuma mudança.".into()]
            } else {
                text.lines()
                    .map(|line| changed_line(line, colors))
                    .collect()
            };
            *scroll = (*scroll).min(lines.len().saturating_sub(usize::from(inner.height)));
            let visible: Vec<_> = lines
                .into_iter()
                .skip(*scroll)
                .take(usize::from(inner.height))
                .collect();
            frame.render_widget(Paragraph::new(visible), inner);
            return;
        }
        Panel::Help => (
            " Ajuda · Esc fecha ",
            HELP.map(str::to_owned).to_vec(),
            usize::MAX,
        ),
        Panel::Models(row) => (
            " Modelo · Enter escolhe · Esc fecha ",
            app.models
                .iter()
                .map(|model| format!("{}  {}", model.name, model.description))
                .collect(),
            *row,
        ),
        Panel::Efforts(row) => {
            let row = *row;
            (
                " Esforço · Enter escolhe · Esc fecha ",
                app.efforts().to_vec(),
                row,
            )
        }
        Panel::Chats(row) => (
            " Conversas desta pasta · Enter abre · Esc fecha ",
            app.chats
                .iter()
                .map(|chat| {
                    let agent = chat.agent.as_deref().unwrap_or("Claude Code");
                    format!("{}  ({agent})", chat.title)
                })
                .collect(),
            *row,
        ),
        Panel::Queue(row) => (
            " Fila · Enter edita · d remove · - sobe · + desce · Esc fecha ",
            app.queue
                .iter()
                .map(|text| text.lines().next().unwrap_or_default().to_owned())
                .collect::<Vec<_>>(),
            *row,
        ),
    };
    let rows = if rows.is_empty() {
        vec!["Nada aqui ainda.".to_owned()]
    } else {
        rows
    };
    let height = (rows.len() as u16 + 2).min(body.height);
    let area = Rect::new(body.x, body.bottom() - height, body.width, height);
    let help = selected == usize::MAX;
    let plain = Colors {
        selected: Style::default(),
        ..Colors::new(app.plain)
    };
    draw_list(
        frame,
        area,
        title,
        rows,
        if help { 0 } else { selected },
        if help { &plain } else { colors },
    );
}

/// The draft split into rows that fit, and where the cursor is among them.
fn input_rows(text: &str, cursor: usize, width: u16) -> (Vec<Line<'static>>, usize, u16) {
    let width = usize::from(width.saturating_sub(2)).max(1);
    let mut rows = vec![String::new()];
    let mut used = 0;
    let mut position = (0, 0);
    for (index, grapheme) in text.grapheme_indices(true) {
        let shown = clean_grapheme(grapheme);
        let size = Span::raw(shown.as_str()).width();
        if grapheme != "\n" && used + size > width {
            rows.push(String::new());
            used = 0;
        }
        if index == cursor {
            position = (rows.len() - 1, used);
        }
        if grapheme == "\n" {
            rows.push(String::new());
            used = 0;
            continue;
        }
        if let Some(row) = rows.last_mut() {
            row.push_str(&shown);
        }
        used += size;
    }
    if cursor == text.len() {
        if used == width {
            rows.push(String::new());
            used = 0;
        }
        position = (rows.len() - 1, used);
    }
    let lines = rows
        .into_iter()
        .enumerate()
        .map(|(index, row)| Line::raw(format!("{}{row}", if index == 0 { "> " } else { "  " })))
        .collect();
    (lines, position.0, position.1 as u16 + 2)
}

fn clean_grapheme(grapheme: &str) -> String {
    if grapheme == "\t" {
        "    ".into()
    } else {
        crate::terminal_field(grapheme)
    }
}
