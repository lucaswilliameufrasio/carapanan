use crate::{
    CoordinatorError,
    role::{Role, Stage},
    store::{Task, TaskEvent, TaskState},
};
use std::{
    collections::BTreeMap,
    fmt::Write,
    fs,
    path::{Path, PathBuf},
};

pub(crate) struct CheckResult {
    pub(crate) script: String,
    pub(crate) ending: String,
    pub(crate) passed: bool,
    pub(crate) log: PathBuf,
    /// It failed and then passed on the same commit. This is the log of the failure.
    pub(crate) unstable: Option<PathBuf>,
}

/// An approval and the reasons given for it.
pub(crate) struct Judgement<'a> {
    pub(crate) role: &'a Role,
    pub(crate) text: String,
}

pub(crate) struct Delivery<'a> {
    pub(crate) task: &'a Task,
    pub(crate) head: &'a str,
    pub(crate) summary: &'a str,
    pub(crate) checks: &'a [CheckResult],
    /// The lead's name and plan.
    pub(crate) plan: Option<(&'a str, &'a str)>,
    pub(crate) builder: &'a str,
    pub(crate) judgements: &'a [Judgement<'a>],
    /// Agents the lead did not call for this task.
    pub(crate) not_called: Vec<&'a str>,
    pub(crate) artifacts: Vec<String>,
}

pub(crate) fn list_artifacts(directory: &Path) -> Result<Vec<String>, CoordinatorError> {
    let mut names = Vec::new();
    for entry in fs::read_dir(directory)? {
        let name = entry?.file_name().to_string_lossy().into_owned();
        // The sandbox leaves its own hidden files here.
        if !name.starts_with('.') {
            names.push(name);
        }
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
        let unstable = if check.unstable.is_some() {
            " (instável: falhou e passou ao repetir, sem mudar o código)"
        } else {
            ""
        };
        let _ = writeln!(text, "- `{}`: {}{unstable}", check.script, check.ending);
    }
    for judgement in delivery.judgements {
        let _ = writeln!(
            text,
            "- {} ({}): aprovado",
            judgement.role.name,
            kind(judgement.role.stage)
        );
    }
    let _ = writeln!(
        text,
        "- Execução: {}, {} tentativa(s)",
        delivery.builder, task.attempts
    );
    if delivery.artifacts.is_empty() {
        text.push_str("\nNenhum vídeo, print ou medição foi gerado.\n");
    } else {
        text.push_str("\nArquivos guardados localmente:\n\n");
        for name in &delivery.artifacts {
            let _ = writeln!(text, "- `{name}`");
        }
    }
    for judgement in delivery.judgements {
        let _ = write!(
            text,
            "\n## {} ({})\n\n{}\n",
            judgement.role.name,
            kind(judgement.role.stage),
            judgement.text.trim()
        );
    }
    if let Some((name, plan)) = delivery.plan {
        let _ = write!(text, "\n## Plano ({name})\n\n{}\n", plan.trim());
    }
    text.push_str("\n## Não validado\n\n");
    for (stage, missing) in [
        (Stage::Review, "- Nenhum agente revisou a mudança.\n"),
        (Stage::Test, "- Nenhum agente usou o programa.\n"),
    ] {
        if !delivery
            .judgements
            .iter()
            .any(|judgement| judgement.role.stage == stage)
        {
            text.push_str(missing);
        }
    }
    if !delivery.not_called.is_empty() {
        let _ = writeln!(text, "- Não chamados: {}.", delivery.not_called.join(", "));
    }
    text.push_str("- Só o que aparece acima foi executado. Produção não foi verificada.\n");
    text
}

fn kind(stage: Stage) -> &'static str {
    match stage {
        Stage::Intake => "entrada",
        Stage::Lead => "plano",
        Stage::Build => "execução",
        Stage::Review => "revisão",
        Stage::Test => "teste",
        Stage::Research => "pesquisa",
        Stage::Announce => "comunicação",
    }
}

/// Agents quote paths from the operator's machine, and this text may become public.
pub(crate) fn without_local_paths(text: &str, worktree: &Path, artifacts: &Path) -> String {
    let home = std::env::var("HOME").unwrap_or_default();
    let mut text = text
        .replace(&*artifacts.to_string_lossy(), "evidências")
        .replace(&*worktree.to_string_lossy(), ".");
    if home.len() > 1 {
        text = text.replace(&home, "~");
    }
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
    let mut unstable = BTreeMap::new();
    for event in events.iter().filter(|event| event.kind == "unstable") {
        *unstable.entry(event.detail.as_str()).or_insert(0) += 1;
    }
    if !unstable.is_empty() {
        text.push_str("\n## Checagens instáveis\n\n");
        for (script, times) in unstable {
            let _ = writeln!(text, "- `{script}`: {times} vez(es)");
        }
    }
    text
}
