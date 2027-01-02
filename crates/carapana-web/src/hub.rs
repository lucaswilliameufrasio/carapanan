//! The open conversations. Each one has a thread that keeps it moving, even with no browser open.

use crate::shown;
use carapana_coordinator::{
    Audience, ChatMode, Conversation, CoordinatorError, Home, Opening, Store, Talk,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard, PoisonError, Weak},
    thread,
    time::Duration,
};
use tokio::sync::watch;

const KEPT_REQUESTS: usize = 10;
/// Past this, the oldest one that nobody watches and that has nothing to do is closed. It stays saved.
const KEPT_ROOMS: usize = 20;
const PUMP_EVERY: Duration = Duration::from_millis(40);
/// An idle agent still takes memory; the next message opens it again.
const REST_AFTER: Duration = Duration::from_secs(15 * 60);

pub(crate) struct Hub {
    pub(crate) home: Home,
    store: Mutex<Store>,
    rooms: Mutex<Rooms>,
    requests: Mutex<Vec<Asked>>,
    writing: Mutex<Writing>,
    commenting: Mutex<()>,
}

/// The agent that tells the news: at work, or why the last text did not come out.
#[derive(Clone, Debug, Default, Serialize)]
pub(crate) struct Writing {
    busy: bool,
    error: Option<String>,
}

/// A request an agent is turning into cards or looking into, or what came out of it.
#[derive(Clone, Debug, Serialize)]
pub(crate) struct Asked {
    id: i64,
    project: PathBuf,
    text: String,
    /// It asked if an idea is worth building, and not for cards.
    research: bool,
    /// None while the agent works.
    answer: Option<String>,
    failed: bool,
}

struct Rooms {
    last: u64,
    open: BTreeMap<u64, Arc<Room>>,
}

pub(crate) struct Room {
    pub(crate) id: u64,
    conversation: Mutex<Conversation>,
    changed: watch::Sender<u64>,
}

/// A browser's request about one conversation.
#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(crate) enum Order {
    Send { text: String },
    SendNow { text: String },
    Interrupt,
    Pause,
    Resume,
    Answer { id: String, allow: bool },
    Mode { mode: ChatMode },
    Model { model: String },
    Effort { effort: String },
    EditQueued { id: u64, text: String },
    MoveQueued { id: u64, forward: bool },
    RemoveQueued { id: u64 },
    ProposeCards,
}

/// A panic in another thread leaves the data readable, and losing every conversation is worse.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Hub {
    pub(crate) fn new(home: Home, first_id: u64) -> Result<Arc<Self>, CoordinatorError> {
        Ok(Arc::new(Self {
            store: Mutex::new(home.store()?),
            home,
            rooms: Mutex::new(Rooms {
                // An address kept by a browser must not lead to another conversation after the
                // server starts again.
                last: first_id,
                open: BTreeMap::new(),
            }),
            requests: Mutex::default(),
            writing: Mutex::default(),
            commenting: Mutex::default(),
        }))
    }

    pub(crate) fn store(&self) -> MutexGuard<'_, Store> {
        lock(&self.store)
    }

    /// Held while a comment is sent, so two browsers never disagree about what happened to it.
    pub(crate) fn commenting(&self) -> MutexGuard<'_, ()> {
        lock(&self.commenting)
    }

    pub(crate) fn requests(&self) -> Vec<Asked> {
        lock(&self.requests).clone()
    }

    /// Start an intake or research agent. One at a time: each one uses the operator's plan.
    pub(crate) fn request(
        self: &Arc<Self>,
        id: i64,
        project: PathBuf,
        text: String,
        research: bool,
    ) -> bool {
        let mut requests = lock(&self.requests);
        if requests.iter().any(|asked| asked.answer.is_none()) {
            return false;
        }
        if requests.len() == KEPT_REQUESTS {
            requests.remove(0);
        }
        requests.push(Asked {
            id,
            project: project.clone(),
            text: shown::clean(&text),
            research,
            answer: None,
            failed: false,
        });
        drop(requests);
        let hub = Arc::clone(self);
        thread::spawn(move || {
            let result = if research {
                carapana_coordinator::research(&hub.home, &project, &text)
            } else {
                carapana_coordinator::propose_cards(&hub.home, &project, &text)
            };
            if let Some(asked) = lock(&hub.requests).iter_mut().find(|asked| asked.id == id) {
                asked.failed = result.is_err();
                asked.answer = Some(shown::clean(&match result {
                    Ok(text) => text,
                    Err(error) => error.to_string(),
                }));
            }
        });
        true
    }

    pub(crate) fn writing(&self) -> Writing {
        lock(&self.writing).clone()
    }

    /// Start the agent that tells the news. One at a time: it uses the operator's plan.
    pub(crate) fn write_news(
        self: &Arc<Self>,
        audience: Audience,
        project: Option<PathBuf>,
        days: u32,
    ) -> bool {
        let mut writing = lock(&self.writing);
        if writing.busy {
            return false;
        }
        *writing = Writing {
            busy: true,
            error: None,
        };
        drop(writing);
        let hub = Arc::clone(self);
        thread::spawn(move || {
            let result =
                carapana_coordinator::write_news(&hub.home, audience, project.as_deref(), days);
            *lock(&hub.writing) = Writing {
                busy: false,
                error: result.err().map(|error| shown::clean(&error.to_string())),
            };
        });
        true
    }

    pub(crate) fn forget_request(&self, id: i64) {
        lock(&self.requests).retain(|asked| asked.id != id || asked.answer.is_none());
    }

    pub(crate) fn rooms(&self) -> Vec<Arc<Room>> {
        lock(&self.rooms).open.values().cloned().collect()
    }

    pub(crate) fn room(&self, id: u64) -> Option<Arc<Room>> {
        lock(&self.rooms).open.get(&id).cloned()
    }

    pub(crate) fn open(&self, opening: Opening) -> Result<Arc<Room>, CoordinatorError> {
        // Held until the end, so two browsers never open the same session twice.
        let mut rooms = lock(&self.rooms);
        if let Some(session) = &opening.resume {
            for room in rooms.open.values() {
                if lock(&room.conversation).session() == Some(session) {
                    return Ok(Arc::clone(room));
                }
            }
        }
        let conversation = Conversation::open(&self.home, opening)?;
        rooms.last += 1;
        let room = Arc::new(Room {
            id: rooms.last,
            conversation: Mutex::new(conversation),
            changed: watch::Sender::new(0),
        });
        rooms.open.insert(room.id, Arc::clone(&room));
        if rooms.open.len() > KEPT_ROOMS {
            let idle = rooms
                .open
                .values()
                .find(|other| other.id != room.id && other.forgotten());
            if let Some(idle) = idle.map(|idle| idle.id)
                && let Some(idle) = rooms.open.remove(&idle)
            {
                // Ending its process can take seconds.
                thread::spawn(move || drop(idle));
            }
        }
        keep_moving(Arc::downgrade(&room));
        Ok(room)
    }

    /// Forget an open conversation. It stays saved.
    pub(crate) fn close(&self, id: u64) -> bool {
        lock(&self.rooms).open.remove(&id).is_some()
    }
}

fn keep_moving(room: Weak<Room>) {
    thread::spawn(move || {
        while let Some(room) = room.upgrade() {
            let resting = {
                let mut conversation = lock(&room.conversation);
                if conversation.pump() {
                    room.announce();
                }
                conversation.rest(REST_AFTER)
            };
            // Ending the process can take seconds, so nothing waits for it.
            drop(resting);
            drop(room);
            thread::sleep(PUMP_EVERY);
        }
    });
}

impl Room {
    fn announce(&self) {
        self.changed.send_modify(|count| *count += 1);
    }

    fn forgotten(&self) -> bool {
        let conversation = lock(&self.conversation);
        let talk = &conversation.talk;
        self.changed.receiver_count() == 0
            && state(talk) == "ready"
            && talk.queue.is_empty()
            && !talk.proposing
    }

    pub(crate) fn watch(&self) -> watch::Receiver<u64> {
        self.changed.subscribe()
    }

    /// False when what the order is about no longer exists.
    pub(crate) fn order(&self, order: Order) -> bool {
        let mut conversation = lock(&self.conversation);
        let talk = &mut conversation.talk;
        let mut done = true;
        match order {
            Order::Send { text } => done = accepted(talk, &text, Talk::send),
            Order::SendNow { text } => done = accepted(talk, &text, Talk::send_now),
            Order::Interrupt => talk.interrupt(),
            Order::Pause => talk.pause(),
            Order::Resume => talk.resume(),
            Order::Answer { id, allow } => done = talk.answer(&id, allow),
            Order::Mode { mode } => talk.set_mode(mode),
            Order::Model { model } => talk.set_model(&model),
            Order::Effort { effort } => talk.set_effort(&effort),
            Order::EditQueued { id, text } => done = talk.edit_queued(id, &text),
            Order::MoveQueued { id, forward } => done = talk.move_queued(id, forward),
            Order::RemoveQueued { id } => done = talk.remove_queued(id).is_some(),
            Order::ProposeCards => talk.propose_cards(),
        }
        self.announce();
        done
    }

    pub(crate) fn changes(&self) -> Result<String, CoordinatorError> {
        let workspace = lock(&self.conversation).workspace().to_owned();
        carapana_coordinator::workspace_changes(&workspace).map(|text| shown::clean(&text))
    }

    /// One line for the list of conversations.
    pub(crate) fn summary(&self) -> Value {
        let conversation = lock(&self.conversation);
        let talk = &conversation.talk;
        json!({
            "id": self.id,
            "session": conversation.session(),
            "title": conversation.title.as_deref().map(shown::clean),
            "workspace": conversation.workspace(),
            "agent": conversation.agent,
            "engine": talk.engine,
            "card": conversation.card,
            "state": state(talk),
            "queued": talk.queue.len(),
            "model": talk.model,
        })
    }

    /// Everything that changed after `seen`, and the version to ask for next time.
    /// The models and commands come only when they changed: OpenCode has hundreds.
    pub(crate) fn since(&self, seen: u64) -> (u64, Value) {
        let conversation = lock(&self.conversation);
        let talk = &conversation.talk;
        let mut latest = seen;
        let mut entries = Vec::new();
        for (index, entry) in talk.entries.iter().enumerate() {
            if entry.version > seen {
                latest = latest.max(entry.version);
                entries.push(shown::entry(index, entry));
            }
        }
        let mut value = json!({
            "id": self.id,
            "session": conversation.session(),
            "title": conversation.title.as_deref().map(shown::clean),
            "workspace": conversation.workspace(),
            "agent": conversation.agent,
            "engine": talk.engine,
            "card": conversation.card,
            "state": state(talk),
            "entries": entries,
            "total": talk.entries.len(),
            "queue": talk.queue,
            "permissions": talk.permissions.iter().map(shown::permission).collect::<Vec<_>>(),
            "mode": talk.mode,
            "model": talk.model,
            "effort": talk.effort,
            "efforts": talk.efforts(),
            "quota": talk.quota,
            "proposing": talk.proposing,
        });
        if seen == 0 || talk.offered > seen {
            latest = latest.max(talk.offered);
            value["models"] = json!(talk.models);
            value["commands"] = json!(talk.commands);
        }
        (latest, value)
    }
}

fn accepted(talk: &mut Talk, text: &str, send: fn(&mut Talk, &str)) -> bool {
    let accepted = talk.accepts(text);
    if accepted {
        send(talk, text);
    }
    accepted
}

fn state(talk: &Talk) -> &'static str {
    if !talk.permissions.is_empty() {
        "waiting"
    } else if talk.busy {
        "working"
    } else if talk.held {
        "paused"
    } else {
        "ready"
    }
}
