//! The addresses a browser may call.

use crate::{
    access::{self, Access},
    evidence,
    hub::{Hub, Order, Room},
    page, shown, tracker,
};
use axum::{
    Extension, Json, Router,
    extract::{DefaultBodyLimit, Path, Request, State},
    http::{HeaderMap, HeaderValue, StatusCode, Uri, header},
    middleware::{self, Next},
    response::{
        IntoResponse, Response,
        sse::{Event, KeepAlive, Sse},
    },
    routing::{get, post},
};
use carapana_coordinator::{
    Audience, CoordinatorError, Device, Engine, News, Opening, Role, Stage, Task, TaskEvent,
    TaskState, news_cards, remove_role, role_document, save_role, saved_news,
};
use futures_util::{Stream, stream};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    convert::Infallible,
    path::PathBuf,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{sync::watch, task::spawn_blocking};

/// Texts about the deliveries the page lists.
const RECENT_NEWS: usize = 20;
const MAX_BODY_BYTES: usize = 1024 * 1024;
/// Streamed text arrives many times a second; a screen does not need each piece alone.
const SETTLE: Duration = Duration::from_millis(60);
/// How often an open stream checks that its device was not revoked.
const RECHECK: Duration = Duration::from_secs(5);
const DEVICE_SEEN_MS: i64 = 60 * 1000;
const RECENT_EVENTS: i64 = 80;

#[derive(Clone)]
pub(crate) struct Server {
    pub(crate) hub: Arc<Hub>,
    access: Access,
    assets: PathBuf,
}

#[derive(Debug)]
pub(crate) enum Failure {
    /// The browser is not paired, or no longer.
    Unpaired,
    NotFound,
    /// What the request is about changed in the meantime.
    Gone,
    Refused(String),
    Internal,
}

impl From<CoordinatorError> for Failure {
    fn from(error: CoordinatorError) -> Self {
        match error {
            CoordinatorError::Refused(reason) => Self::Refused(reason),
            other => {
                eprintln!("carapanan web: {other}");
                Self::Internal
            }
        }
    }
}

impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        let (status, code, message) = match self {
            Self::Unpaired => (StatusCode::UNAUTHORIZED, "unpaired", None),
            Self::NotFound => (StatusCode::NOT_FOUND, "not_found", None),
            Self::Gone => (StatusCode::CONFLICT, "gone", None),
            Self::Refused(reason) => (
                StatusCode::UNPROCESSABLE_ENTITY,
                "refused",
                Some(shown::clean(&reason)),
            ),
            Self::Internal => (StatusCode::INTERNAL_SERVER_ERROR, "internal", None),
        };
        (status, Json(json!({ "error": code, "message": message }))).into_response()
    }
}

pub(crate) type Answer = Result<Json<Value>, Failure>;

/// Run work that reads the disk or starts a process outside the threads that serve requests.
pub(crate) async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, Failure> + Send + 'static,
) -> Result<T, Failure> {
    spawn_blocking(work).await.unwrap_or(Err(Failure::Internal))
}

pub(crate) fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|elapsed| i64::try_from(elapsed.as_millis()).ok())
        .unwrap_or(0)
}

pub(crate) fn router(hub: Arc<Hub>, access: Access, assets: PathBuf) -> Router {
    let server = Server {
        hub,
        access,
        assets,
    };
    let private = Router::new()
        .route("/overview", get(overview))
        .route("/talks", post(open))
        .route("/talks/{id}/close", post(close))
        .route("/talks/{id}/orders", post(order))
        .route("/talks/{id}/events", get(events))
        .route("/talks/{id}/changes", get(changes))
        .route("/cards/{id}", get(card))
        .route("/cards/{id}/files/{*path}", get(card_file))
        .route("/cards/{id}/retry", post(retry))
        .route("/cards/{id}/{decision}", post(decide))
        .route("/cards/{id}/live", post(live))
        .route("/cards/{id}/comment", post(tracker::comment))
        .route("/tracker/projects", get(tracker::projects))
        .route("/tracker/issues", get(tracker::issues))
        .route("/tracker/cards", post(tracker::propose))
        .route("/news", post(write_news))
        .route("/news/{id}", get(news))
        .route("/requests", post(request))
        .route("/requests/{id}/forget", post(forget))
        .route("/devices/link", post(link))
        .route("/agents/{id}", get(agent).post(save_agent))
        .route("/agents/{id}/remove", post(remove_agent))
        .route("/devices/{id}/revoke", post(revoke))
        .route_layer(middleware::from_fn_with_state(server.clone(), paired));
    Router::new()
        .nest("/api", private.route("/pair", post(pair)).fallback(missing))
        .fallback(screen)
        .layer(DefaultBodyLimit::max(MAX_BODY_BYTES))
        .layer(middleware::from_fn_with_state(server.clone(), known))
        .with_state(server)
}

/// Every request: known address, and our own page for anything that changes something.
async fn known(State(server): State<Server>, mut request: Request, next: Next) -> Response {
    let Some(origin) = server.access.admit(request.method(), request.headers()) else {
        return (StatusCode::FORBIDDEN, "Unknown address.\n").into_response();
    };
    let origin = Origin(origin.to_owned());
    request.extensions_mut().insert(origin);
    let private = request.uri().path().starts_with("/api/");
    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    for (name, value) in [
        (
            header::CONTENT_SECURITY_POLICY,
            "frame-ancestors 'none'; base-uri 'none'; object-src 'none'; form-action 'none'",
        ),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (header::REFERRER_POLICY, "no-referrer"),
    ] {
        headers.insert(name, HeaderValue::from_static(value));
    }
    if private {
        headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    }
    response
}

#[derive(Clone)]
struct Origin(String);

async fn paired(State(server): State<Server>, mut request: Request, next: Next) -> Response {
    let headers = request.headers().clone();
    let device = blocking(move || {
        let store = server.hub.store();
        let device = access::device(&store, &headers)?.ok_or(Failure::Unpaired)?;
        let now = now_ms();
        if now - device.seen_at_ms > DEVICE_SEEN_MS {
            store.see_device(device.id, now)?;
        }
        Ok(device)
    })
    .await;
    match device {
        Ok(device) => {
            request.extensions_mut().insert(device);
            next.run(request).await
        }
        Err(failure) => failure.into_response(),
    }
}

async fn missing() -> Failure {
    Failure::NotFound
}

async fn screen(State(server): State<Server>, uri: Uri) -> Response {
    page::file(&server.assets, uri.path()).await
}

const CHANGED_ELSEWHERE: &str =
    "Este agente mudou em outro lugar. Copie o que escreveu, feche e abra de novo.";

#[derive(Deserialize)]
struct Pairing {
    code: String,
    name: String,
}

async fn pair(
    State(server): State<Server>,
    Extension(Origin(origin)): Extension<Origin>,
    Json(pairing): Json<Pairing>,
) -> Result<Response, Failure> {
    let cookie = blocking(move || {
        let mut store = server.hub.store();
        let now = now_ms();
        access::pair(&mut store, &origin, &pairing.code, &pairing.name, now)?
            .ok_or_else(|| Failure::Refused("Este link já foi usado ou venceu.".into()))
    })
    .await?;
    let cookie = HeaderValue::from_str(&cookie).map_err(|_| Failure::Internal)?;
    Ok(([(header::SET_COOKIE, cookie)], Json(json!({}))).into_response())
}

async fn overview(State(server): State<Server>, Extension(device): Extension<Device>) -> Answer {
    blocking(move || {
        let hub = &server.hub;
        let open: Vec<Value> = hub.rooms().iter().map(|room| room.summary()).collect();
        let roles = hub.home.roles()?;
        let store = hub.store();
        let tasks = store.list()?;
        let chats = store.all_chats()?;
        let live = store.live()?;
        // Read before the texts, so a text that just ended is never missing.
        let writing = hub.writing();
        let told: Vec<Value> = saved_news(&hub.home.data, RECENT_NEWS)?
            .iter()
            .map(news_line)
            .collect();
        let projects: BTreeSet<&PathBuf> = tasks
            .iter()
            .map(|task| &task.spec.repository)
            .chain(chats.iter().map(|chat| &chat.workspace).filter(|folder| {
                !tasks
                    .iter()
                    .any(|task| task.worktree.as_ref() == Some(folder))
            }))
            .collect();
        let saved: Vec<Value> = chats
            .iter()
            .map(|chat| {
                json!({
                    "session": chat.session,
                    "title": shown::clean(&chat.title),
                    "workspace": chat.workspace,
                    "agent": chat.agent,
                    "engine": chat.engine,
                    "updated_at_ms": chat.updated_at_ms,
                })
            })
            .collect();
        Ok(Json(json!({
            "talks": open,
            "saved": saved,
            "requests": hub.requests(),
            "news": told,
            "writing": writing,
            "cards": tasks
                .iter()
                .rev()
                .map(|task| card_line(task, &live))
                .collect::<Vec<_>>(),
            "agents": roles.iter().map(role_line).collect::<Vec<_>>(),
            "projects": projects,
            "events": store
                .latest_events(RECENT_EVENTS)?
                .iter()
                .map(event_line)
                .collect::<Vec<_>>(),
            "tracker": tracker::name(&hub.home.data),
            "devices": store.devices()?,
            "device": device.id,
        })))
    })
    .await
}

fn role_line(role: &Role) -> Value {
    json!({
        "id": role.id,
        "name": role.name,
        "stage": role.stage.as_str(),
        "model": role.model,
        "when": role.when,
    })
}

fn card_line(task: &Task, live: &BTreeMap<i64, i64>) -> Value {
    json!({
        "id": task.id,
        "title": shown::clean(&task.spec.title),
        "state": task.state.as_str(),
        "note": task.note.as_deref().map(shown::clean),
        "project": task.spec.repository,
        "source": task.spec.source,
        "attempts": task.attempts,
        "pull_request": task.pull_request,
        // A running card belongs to its agent until it stops.
        "can_talk": task.agent_session.is_some()
            && task.worktree.is_some()
            && !matches!(task.state, TaskState::Running | TaskState::Publishing),
        // When the operator said it reached production.
        "live_at_ms": live.get(&task.id),
        "updated_at_ms": task.updated_at_ms,
    })
}

#[derive(Deserialize)]
struct OpenTalk {
    /// Folder of a new conversation.
    workspace: Option<PathBuf>,
    agent: Option<String>,
    #[serde(default)]
    engine: Engine,
    /// Saved session to continue.
    session: Option<String>,
    card: Option<i64>,
    /// What the operator answered about trusting the folder.
    trust: Option<bool>,
}

async fn open(State(server): State<Server>, Json(wanted): Json<OpenTalk>) -> Answer {
    blocking(move || {
        let hub = &server.hub;
        let opening = if let Some(id) = wanted.card {
            Opening::of_card(&hub.home, id)?
        } else {
            let store = hub.store();
            let chat = match &wanted.session {
                Some(session) => Some(
                    store
                        .all_chats()?
                        .into_iter()
                        .find(|chat| chat.session == *session)
                        .ok_or(Failure::NotFound)?,
                ),
                None => None,
            };
            let folder = chat
                .as_ref()
                .map(|chat| chat.workspace.clone())
                .or(wanted.workspace)
                .ok_or(Failure::NotFound)?;
            let workspace = folder
                .canonicalize()
                .ok()
                .filter(|folder| folder.is_dir())
                .ok_or_else(|| {
                    Failure::Refused("Essa pasta não existe neste computador.".into())
                })?;
            let mut trusted = store.trusts_workspace(&workspace)?;
            if !trusted {
                // Its instructions and hooks can run commands, so the operator decides first.
                let Some(trust) = wanted.trust else {
                    return Ok(Json(json!({ "needs_trust": workspace })));
                };
                if trust {
                    store.trust_workspace(&workspace)?;
                }
                trusted = trust;
            }
            Opening {
                workspace,
                agent: chat
                    .as_ref()
                    .map_or(wanted.agent, |chat| chat.agent.clone()),
                engine: chat.as_ref().map_or(wanted.engine, |chat| chat.engine),
                title: chat.as_ref().map(|chat| chat.title.clone()),
                resume: chat.map(|chat| chat.session),
                trusted,
                ..Opening::default()
            }
        };
        hub.home.ready(opening.engine)?;
        Ok(Json(json!({ "id": hub.open(opening)?.id })))
    })
    .await
}

async fn close(State(server): State<Server>, Path(id): Path<u64>) -> Answer {
    // Ending the process can take seconds.
    blocking(move || {
        if server.hub.close(id) {
            Ok(Json(json!({})))
        } else {
            Err(Failure::NotFound)
        }
    })
    .await
}

async fn order(
    State(server): State<Server>,
    Path(id): Path<u64>,
    Json(order): Json<Order>,
) -> Answer {
    let room = server.hub.room(id).ok_or(Failure::NotFound)?;
    blocking(move || {
        if room.order(order) {
            Ok(Json(json!({})))
        } else {
            Err(Failure::Gone)
        }
    })
    .await
}

async fn changes(State(server): State<Server>, Path(id): Path<u64>) -> Answer {
    let room = server.hub.room(id).ok_or(Failure::NotFound)?;
    blocking(move || Ok(Json(json!({ "text": room.changes()? })))).await
}

struct Following {
    server: Server,
    headers: HeaderMap,
    room: Arc<Room>,
    changed: watch::Receiver<u64>,
    seen: u64,
    first: bool,
}

/// The whole conversation first, then only what changed.
async fn events(
    State(server): State<Server>,
    Path(id): Path<u64>,
    headers: HeaderMap,
) -> Result<Sse<impl Stream<Item = Result<Event, Infallible>>>, Failure> {
    let room = server.hub.room(id).ok_or(Failure::NotFound)?;
    let following = Following {
        changed: room.watch(),
        server,
        headers,
        room,
        seen: 0,
        first: true,
    };
    let stream = stream::unfold(following, |mut following| async move {
        if !std::mem::take(&mut following.first) {
            following.wait().await?;
        }
        following.changed.mark_unchanged();
        let room = Arc::clone(&following.room);
        let seen = following.seen;
        let (latest, value) = spawn_blocking(move || room.since(seen)).await.ok()?;
        following.seen = latest;
        let event = Event::default().data(value.to_string());
        Some((Ok(event), following))
    });
    Ok(Sse::new(stream).keep_alive(KeepAlive::default()))
}

impl Following {
    /// Wait for news. None ends the stream: the device was revoked or the conversation closed.
    async fn wait(&mut self) -> Option<()> {
        loop {
            match tokio::time::timeout(RECHECK, self.changed.changed()).await {
                Ok(Ok(())) => {
                    tokio::time::sleep(SETTLE).await;
                    return self.allowed().await.then_some(());
                }
                Ok(Err(_)) => return None,
                Err(_) if self.allowed().await => {}
                Err(_) => return None,
            }
        }
    }

    async fn allowed(&self) -> bool {
        let hub = Arc::clone(&self.server.hub);
        let headers = self.headers.clone();
        let room = self.room.id;
        spawn_blocking(move || {
            hub.room(room).is_some()
                && matches!(access::device(&hub.store(), &headers), Ok(Some(_)))
        })
        .await
        .unwrap_or(false)
    }
}

async fn card(State(server): State<Server>, Path(id): Path<i64>) -> Answer {
    blocking(move || {
        let hub = &server.hub;
        let store = hub.store();
        let task = store.get(id).map_err(|_| Failure::NotFound)?;
        let events: Vec<Value> = store.events_of(id)?.iter().map(event_line).collect();
        let evidence = evidence_folder(hub, id);
        let read = |name: &str| {
            std::fs::read_to_string(evidence.join(name))
                .ok()
                .map(|text| shown::clean(&text))
        };
        let mut card = card_line(&task, &store.live()?);
        card["request"] = json!(shown::clean(&task.spec.request));
        card["checks"] = json!(task.spec.checks);
        card["commit"] = json!(task.head_commit);
        card["events"] = json!(events);
        card["plan"] = json!(read("plan.md"));
        card["report"] = json!(read("report.md"));
        card["feedback"] = json!(read("feedback.md"));
        card["issue"] = tracker::issue_line(hub, &store, &task)?;
        card["files"] = json!(evidence::list(&evidence, task.attempts));
        Ok(Json(card))
    })
    .await
}

fn evidence_folder(hub: &Hub, card: i64) -> PathBuf {
    hub.home
        .data
        .join("coordinator-evidence")
        .join(format!("task-{card}"))
}

fn event_line(event: &TaskEvent) -> Value {
    json!({
        "card": event.task_id,
        "at_ms": event.at_ms,
        "kind": event.kind,
        "detail": shown::clean(&event.detail),
    })
}

async fn card_file(
    State(server): State<Server>,
    Path((id, path)): Path<(i64, String)>,
    headers: HeaderMap,
) -> Result<Response, Failure> {
    blocking(move || {
        let folder = evidence_folder(&server.hub, id);
        Ok(evidence::file(&folder, &path, &headers))
    })
    .await
}

async fn agent(State(server): State<Server>, Path(id): Path<String>) -> Answer {
    blocking(move || {
        let roles = server.hub.home.roles()?;
        let role = roles
            .iter()
            .find(|role| role.id == id)
            .ok_or(Failure::NotFound)?;
        let mut line = role_line(role);
        // As written, even what other screens would hide: saving must not change the rest of it.
        line["instructions"] = json!(role.instructions);
        // Sent back with a change, to tell whether someone else changed it meanwhile.
        line["document"] = json!(role_document(&server.hub.home.agents(), &id)?);
        Ok(Json(line))
    })
    .await
}

#[derive(Deserialize)]
struct Edited {
    name: String,
    stage: String,
    model: Option<String>,
    when: Option<String>,
    instructions: String,
    /// The document the person was looking at. None creates the agent.
    seen: Option<String>,
}

async fn save_agent(
    State(server): State<Server>,
    Path(id): Path<String>,
    Json(edited): Json<Edited>,
) -> Answer {
    blocking(move || {
        let trimmed = |text: &str| text.trim().to_owned();
        let optional =
            |text: &Option<String>| text.as_deref().map(trimmed).filter(|text| !text.is_empty());
        let role = Role {
            id,
            name: trimmed(&edited.name),
            stage: Stage::parse(&edited.stage)
                .ok_or_else(|| Failure::Refused("Escolha a etapa do agente.".into()))?,
            model: optional(&edited.model),
            when: optional(&edited.when),
            instructions: trimmed(&edited.instructions.replace("\r\n", "\n")),
        };
        let creating = edited.seen.is_none();
        if save_role(&server.hub.home.agents(), &role, edited.seen.as_deref())? {
            Ok(Json(json!({})))
        } else if creating {
            Err(Failure::Refused(
                "Já existe um agente com este nome.".into(),
            ))
        } else {
            Err(Failure::Refused(CHANGED_ELSEWHERE.into()))
        }
    })
    .await
}

#[derive(Deserialize)]
struct Seen {
    seen: String,
}

async fn remove_agent(
    State(server): State<Server>,
    Path(id): Path<String>,
    Json(Seen { seen }): Json<Seen>,
) -> Answer {
    blocking(move || {
        if remove_role(&server.hub.home.agents(), &id, &seen)? {
            Ok(Json(json!({})))
        } else {
            Err(Failure::Refused(CHANGED_ELSEWHERE.into()))
        }
    })
    .await
}

async fn decide(State(server): State<Server>, Path((id, decision)): Path<(i64, String)>) -> Answer {
    let (from, to, detail): (&[TaskState], _, _) = match decision.as_str() {
        "approve" => (
            &[TaskState::Proposed],
            TaskState::Ready,
            "approved by the operator",
        ),
        "delivered" => (
            &[TaskState::Verified],
            TaskState::Delivered,
            "merged by the operator",
        ),
        "cancel" => (
            &[
                TaskState::Proposed,
                TaskState::Ready,
                TaskState::NeedsOperator,
                TaskState::Verified,
            ],
            TaskState::Cancelled,
            "cancelled by the operator",
        ),
        _ => return Err(Failure::NotFound),
    };
    blocking(move || {
        let mut store = server.hub.store();
        let task = store.get(id).map_err(|_| Failure::NotFound)?;
        // Another screen or the coordinator may have moved the card first.
        if !from.contains(&task.state) {
            return Err(Failure::Gone);
        }
        store.transition(id, from, to, detail, now_ms())?;
        Ok(Json(card_line(&store.get(id)?, &store.live()?)))
    })
    .await
}

#[derive(Deserialize)]
struct Live {
    live: bool,
}

/// What reached production. Only the operator knows, and only a delivered card can.
async fn live(
    State(server): State<Server>,
    Path(id): Path<i64>,
    Json(Live { live }): Json<Live>,
) -> Answer {
    blocking(move || {
        let mut store = server.hub.store();
        store.get(id).map_err(|_| Failure::NotFound)?;
        if !store.set_live(id, live, now_ms())? {
            return Err(Failure::Gone);
        }
        Ok(Json(card_line(&store.get(id)?, &store.live()?)))
    })
    .await
}

#[derive(Deserialize)]
struct NewNews {
    audience: Audience,
    project: Option<PathBuf>,
    days: u32,
}

async fn write_news(State(server): State<Server>, Json(wanted): Json<NewNews>) -> Answer {
    blocking(move || {
        let hub = &server.hub;
        let days = wanted.days.clamp(1, 3660);
        let project = wanted.project;
        let cards = news_cards(
            &hub.store(),
            wanted.audience,
            project.as_deref(),
            days,
            now_ms(),
        )?;
        if cards.is_empty() {
            return Err(Failure::Refused(
                if wanted.audience == Audience::Customers {
                    "Nada marcado como no ar neste período. Marque os cards que já estão no ar."
                } else {
                    "Nenhuma entrega neste período."
                }
                .into(),
            ));
        }
        if hub.write_news(wanted.audience, project, days) {
            Ok(Json(json!({})))
        } else {
            Err(Failure::Refused(
                "Já há um texto sendo escrito. Espere ele terminar.".into(),
            ))
        }
    })
    .await
}

fn news_line(news: &News) -> Value {
    json!({
        "id": news.id,
        "audience": news.audience,
        "project": news.project,
        "days": news.days,
        "cards": news.cards,
        "withheld": news.withheld,
    })
}

async fn news(State(server): State<Server>, Path(id): Path<i64>) -> Answer {
    blocking(move || {
        let news = saved_news(&server.hub.home.data, RECENT_NEWS)?
            .into_iter()
            .find(|news| news.id == id)
            .ok_or(Failure::NotFound)?;
        let mut line = news_line(&news);
        line["text"] = json!(shown::clean(&news.text));
        Ok(Json(line))
    })
    .await
}

#[derive(Deserialize)]
struct Guidance {
    message: String,
}

/// Send a card back to its agent with what to change.
async fn retry(
    State(server): State<Server>,
    Path(id): Path<i64>,
    Json(Guidance { message }): Json<Guidance>,
) -> Answer {
    blocking(move || {
        refuse_credential(&message)?;
        let mut store = server.hub.store();
        let task = store.get(id).map_err(|_| Failure::NotFound)?;
        if task.pull_request.is_some() {
            return Err(Failure::Refused(
                "Este card já tem uma PR. Continue pela conversa com o agente.".into(),
            ));
        }
        let from = [TaskState::NeedsOperator, TaskState::Verified];
        if !from.contains(&task.state) {
            return Err(Failure::Gone);
        }
        let now = now_ms();
        // In place before a running coordinator can pick the card up, and before the card moves: if
        // it cannot be written, the card stays where the operator can answer again.
        let folder = evidence_folder(&server.hub, id);
        let guidance = format!("The operator says:\n\n{}\n", message.trim());
        std::fs::create_dir_all(&folder)
            .and_then(|()| std::fs::write(folder.join("feedback.md"), guidance))
            .map_err(CoordinatorError::from)?;
        store.transition(
            id,
            &from,
            TaskState::Proposed,
            "sent back by the operator",
            now,
        )?;
        store.transition(
            id,
            &[TaskState::Proposed],
            TaskState::Ready,
            "approved by the operator",
            now,
        )?;
        Ok(Json(card_line(&store.get(id)?, &store.live()?)))
    })
    .await
}

pub(crate) fn refuse_credential(text: &str) -> Result<(), Failure> {
    if text.trim().is_empty() {
        return Err(Failure::Refused("Escreva o que você precisa.".into()));
    }
    if carapana_storage::release_is_restricted(text.as_bytes()) {
        return Err(Failure::Refused(
            "O texto parece ter uma credencial. Tire antes de enviar.".into(),
        ));
    }
    Ok(())
}

#[derive(Deserialize)]
struct NewRequest {
    project: PathBuf,
    text: String,
    /// Only say if it is worth building.
    #[serde(default)]
    research: bool,
}

async fn request(
    State(server): State<Server>,
    Json(NewRequest {
        project,
        text,
        research,
    }): Json<NewRequest>,
) -> Answer {
    blocking(move || {
        refuse_credential(&text)?;
        // Only a project that already has cards says how to check the new ones.
        let known = server
            .hub
            .store()
            .list()?
            .iter()
            .any(|task| task.spec.repository == project);
        if !known {
            return Err(Failure::NotFound);
        }
        if server.hub.request(now_ms(), project, text, research) {
            Ok(Json(json!({})))
        } else {
            Err(Failure::Refused(
                "Já há um pedido em análise. Espere ele terminar.".into(),
            ))
        }
    })
    .await
}

async fn forget(State(server): State<Server>, Path(id): Path<i64>) -> Json<Value> {
    server.hub.forget_request(id);
    Json(json!({}))
}

/// A link that pairs one more browser, at an address other devices can reach when there is one.
async fn link(
    State(server): State<Server>,
    Extension(Origin(origin)): Extension<Origin>,
) -> Answer {
    blocking(move || {
        let origin = server.access.reachable().unwrap_or(&origin);
        let link = access::pairing_link(&server.hub.store(), origin, now_ms())?;
        Ok(Json(json!({ "link": link })))
    })
    .await
}

async fn revoke(State(server): State<Server>, Path(id): Path<i64>) -> Answer {
    blocking(move || {
        if server.hub.store().revoke_device(id)? {
            Ok(Json(json!({})))
        } else {
            Err(Failure::NotFound)
        }
    })
    .await
}
