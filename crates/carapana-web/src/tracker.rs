//! Issues of the connected tracker: one becomes a proposed card, and its delivery a comment.

use crate::{
    api::{Answer, Failure, Server, blocking, now_ms, refuse_credential},
    hub::Hub,
    shown,
};
use axum::{
    Json,
    extract::{Path, Query, State},
};
use carapana_coordinator::{
    CoordinatorError, Issue, Store, Task, TaskState, comment_draft, import_issue,
};
use carapana_tracker::{Tracker, TrackerError};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::PathBuf};

/// The smallest limit among the trackers in use.
const MAX_COMMENT_BYTES: usize = 64 * 1024;

pub(crate) fn name(data: &std::path::Path) -> Option<String> {
    connected(data)
        .ok()
        .map(|tracker| tracker.name().to_owned())
}

fn connected(data: &std::path::Path) -> Result<Tracker, Failure> {
    Tracker::open(data)
        .map_err(|error| failure("tracker", error))?
        .ok_or_else(|| {
            Failure::Refused(
                "Nenhum tracker conectado. No computador, rode `carapanan tracker connect`.".into(),
            )
        })
}

fn failure(name: &str, error: TrackerError) -> Failure {
    Failure::Refused(match error {
        TrackerError::SignIn => {
            format!("O login no {name} terminou. No computador, rode `carapanan tracker connect`.")
        }
        TrackerError::Forbidden => format!(
            "O {name} não deixa a sua conta fazer isso. Confira a permissão de MCP nas \
             configurações dele."
        ),
        TrackerError::Refused(reason) => format!("O {name} recusou: {reason}"),
        TrackerError::Unavailable(reason) => {
            eprintln!("carapanan web: {name}: {reason}");
            format!("Não consegui falar com o {name}. Nada foi enviado.")
        }
        TrackerError::Unknown => {
            format!("O {name} não confirmou o comentário. Tente de novo: ele não sai duas vezes.")
        }
        TrackerError::Storage(error) => {
            eprintln!("carapanan web: {name}: {error}");
            return Failure::Internal;
        }
    })
}

pub(crate) async fn projects(State(server): State<Server>) -> Answer {
    blocking(move || {
        let tracker = connected(&server.hub.home.data)?;
        let projects = tracker
            .projects()
            .map_err(|error| failure(tracker.name(), error))?;
        Ok(Json(json!({ "projects": projects })))
    })
    .await
}

#[derive(Deserialize)]
pub(crate) struct Search {
    project: String,
    query: String,
}

pub(crate) async fn issues(State(server): State<Server>, Query(search): Query<Search>) -> Answer {
    blocking(move || {
        let tracker = connected(&server.hub.home.data)?;
        let found = tracker
            .search(&search.project, &search.query)
            .map_err(|error| failure(tracker.name(), error))?;
        // The latest card of each issue, so the operator sees what was already asked.
        let known: BTreeMap<i64, Task> = server
            .hub
            .store()
            .list()?
            .into_iter()
            .filter_map(|task| {
                let issue = task.spec.issue.as_ref()?;
                let here = issue.tracker == tracker.url() && issue.project == search.project;
                here.then_some((issue.number, task))
            })
            .collect();
        let issues: Vec<Value> = found
            .iter()
            .map(|issue| {
                json!({
                    "number": issue.number,
                    "key": issue.key,
                    "title": shown::clean(&issue.title),
                    "card": known.get(&issue.number).map(|task| task.state.as_str()),
                })
            })
            .collect();
        Ok(Json(json!({ "issues": issues })))
    })
    .await
}

#[derive(Deserialize)]
pub(crate) struct Chosen {
    /// The project in the tracker.
    from: String,
    number: i64,
    /// The folder where the work happens.
    project: PathBuf,
}

pub(crate) async fn propose(State(server): State<Server>, Json(chosen): Json<Chosen>) -> Answer {
    blocking(move || {
        let tracker = connected(&server.hub.home.data)?;
        let issue = tracker
            .issue(&chosen.from, chosen.number)
            .map_err(|error| failure(tracker.name(), error))?;
        refuse_credential(&format!("{}\n{}", issue.title, issue.description))?;
        let id = import_issue(
            &mut server.hub.store(),
            &chosen.project,
            tracker.name(),
            Issue {
                tracker: tracker.url().to_owned(),
                project: chosen.from,
                number: issue.number,
                key: issue.key,
            },
            &issue.title,
            &issue.description,
            now_ms(),
        )?;
        Ok(Json(json!({ "id": id })))
    })
    .await
}

/// Where the card came from and, once delivered, the comment that waits for the operator.
pub(crate) fn issue_line(hub: &Hub, store: &Store, task: &Task) -> Result<Value, CoordinatorError> {
    let Some(issue) = &task.spec.issue else {
        return Ok(Value::Null);
    };
    let data = &hub.home.data;
    let comment = match store.issue_comment(task.id)? {
        Some(comment) => json!({
            "text": shown::clean(&comment.body),
            "sent_at_ms": comment.sent_at_ms,
            // It left and nobody knows if it arrived, so the text cannot change.
            "unknown": comment.sent_at_ms.is_none(),
        }),
        None if task.state == TaskState::Delivered => json!({
            "text": shown::clean(&comment_draft(data, task)),
            "sent_at_ms": null,
            "unknown": false,
        }),
        None => Value::Null,
    };
    Ok(json!({ "key": issue.key, "tracker": task.spec.source, "comment": comment }))
}

#[derive(Deserialize)]
pub(crate) struct Approved {
    text: String,
}

/// Comment on the issue with the text the operator just read.
pub(crate) async fn comment(
    State(server): State<Server>,
    Path(id): Path<i64>,
    Json(Approved { text }): Json<Approved>,
) -> Answer {
    blocking(move || {
        let hub = &server.hub;
        let text = text.trim();
        refuse_credential(text)?;
        if text.len() > MAX_COMMENT_BYTES {
            return Err(Failure::Refused("O comentário está grande demais.".into()));
        }
        let _one = hub.commenting();
        let tracker = connected(&hub.home.data)?;
        let (issue, comment, first) = {
            let mut store = hub.store();
            let task = store.get(id).map_err(|_| Failure::NotFound)?;
            let earlier = store.issue_comment(id)?;
            // The screen got the kept text already cleaned, so either form is the same comment.
            let changed = earlier.as_ref().is_some_and(|known| {
                known.sent_at_ms.is_some()
                    || (known.body != text && shown::clean(&known.body) != text)
            });
            let Some(issue) = task
                .spec
                .issue
                .filter(|_| task.state == TaskState::Delivered && !changed)
            else {
                return Err(Failure::Gone);
            };
            if issue.tracker != tracker.url() {
                return Err(Failure::Refused(
                    "Este card veio de outro tracker. Conecte aquele de novo para comentar.".into(),
                ));
            }
            let body = earlier.as_ref().map_or(text, |known| &known.body);
            (issue, store.begin_comment(id, body)?, earlier.is_none())
        };
        // The store is free meanwhile: this waits for the network.
        let sent = tracker.comment(&issue.project, issue.number, &comment.body, &comment.key);
        match sent {
            Ok(()) => {
                hub.store().comment_sent(id, &issue.key, now_ms())?;
                Ok(Json(json!({})))
            }
            Err(error) => {
                // An earlier try may have arrived, so only a first one can be forgotten.
                if first && !matches!(error, TrackerError::Unknown) {
                    hub.store().comment_refused(id)?;
                }
                Err(failure(tracker.name(), error))
            }
        }
    })
    .await
}
