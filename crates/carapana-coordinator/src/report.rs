use crate::{
    CoordinatorError,
    store::{Task, TaskEvent, TaskState},
};
use std::{
    fmt::Write,
    fs,
    path::{Path, PathBuf},
};

pub(crate) struct CheckResult {
    pub(crate) script: String,
    pub(crate) ending: String,
    pub(crate) passed: bool,
    pub(crate) log: PathBuf,
}

pub(crate) struct Delivery<'a> {
    pub(crate) task: &'a Task,
    pub(crate) head: &'a str,
    pub(crate) summary: &'a str,
    pub(crate) checks: &'a [CheckResult],
    pub(crate) review: &'a str,
    pub(crate) artifacts: Vec<String>,
}

pub(crate) fn list_artifacts(directory: &Path) -> Result<Vec<String>, CoordinatorError> {
    let mut names = Vec::new();
    for entry in fs::read_dir(directory)? {
        names.push(entry?.file_name().to_string_lossy().into_owned());
    }
    names.sort();
    Ok(names)
}

/// Also used as the pull request body, so it carries no local path.
pub(crate) fn delivery_markdown(delivery: &Delivery<'_>) -> String {
    let task = delivery.task;
    let mut text = format!(
        "## Pedido\n\n{}\n\n## O que mudou\n\n{}\n\n## Evidências\n\nCommit `{}`.\n\n",
        task.spec.request.trim(),
        delivery.summary.trim(),
        delivery.head
    );
    for check in delivery.checks {
        let _ = writeln!(text, "- `{}`: {}", check.script, check.ending);
    }
    let _ = writeln!(
        text,
        "- Revisão por outra família de modelo: aprovada\n- Tentativas: {}",
        task.attempts
    );
    if delivery.artifacts.is_empty() {
        text.push_str("\nNenhum vídeo, print ou medição foi gerado pelas checagens.\n");
    } else {
        text.push_str("\nArquivos gerados pelas checagens, guardados localmente:\n\n");
        for name in &delivery.artifacts {
            let _ = writeln!(text, "- `{name}`");
        }
    }
    let _ = write!(
        text,
        "\n## Revisão\n\n{}\n\n## Não validado\n\n\
         Só o que aparece em Evidências foi executado. Produção não foi verificada.\n",
        delivery.review.trim()
    );
    text
}

/// What moved since `since_ms`, from the recorded events and not from anyone's memory.
pub fn summary_markdown(tasks: &[Task], events: &[TaskEvent], days: u32) -> String {
    let mut text = format!("# Últimos {days} dia(s)\n");
    let reached = |id: i64, state: TaskState| {
        events
            .iter()
            .any(|event| event.task_id == id && event.kind == state.as_str())
    };
    let mut section = |title: &str, selected: Vec<&Task>| {
        let _ = write!(text, "\n## {title} ({})\n\n", selected.len());
        if selected.is_empty() {
            text.push_str("Nada.\n");
        }
        for task in selected {
            let _ = write!(text, "- #{} {}", task.id, task.spec.title);
            if let Some(link) = &task.pull_request {
                let _ = write!(text, " — {link}");
            }
            if let Some(note) = &task.note {
                let _ = write!(text, " — {note}");
            }
            text.push('\n');
        }
    };
    section(
        "Entregue",
        tasks
            .iter()
            .filter(|task| {
                task.state == TaskState::Delivered && reached(task.id, TaskState::Delivered)
            })
            .collect(),
    );
    // Current decisions are listed whatever their age: an old one still blocks work.
    section(
        "Verificado, aguardando merge",
        tasks
            .iter()
            .filter(|task| task.state == TaskState::Verified)
            .collect(),
    );
    section(
        "Precisa de você",
        tasks
            .iter()
            .filter(|task| matches!(task.state, TaskState::NeedsOperator | TaskState::Proposed))
            .collect(),
    );
    let count = |kind: &str| events.iter().filter(|event| event.kind == kind).count();
    let _ = write!(
        text,
        "\n## Números\n\n- Propostas: {}\n- Verificadas: {}\n- Entregues: {}\n\
         - Vezes em que precisou de você: {}\n",
        count("proposed"),
        count("verified"),
        count("delivered"),
        count("needs_operator")
    );
    text
}
