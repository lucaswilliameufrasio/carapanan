//! The open conversations. Each one has a thread that keeps it moving, even with no browser open.

use crate::shown;
use carapana_coordinator::{ChatMode, Conversation, CoordinatorError, Home, Opening, Store, Talk};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, MutexGuard, PoisonError, Weak},
    thread,
    time::Duration,
};
use tokio::sync::watch;

const PUMP_EVERY: Duration = Duration::from_millis(40);
/// An idle Claude Code still takes memory; the next message opens it again.
const REST_AFTER: Duration = Duration::from_secs(15 * 60);

pub(crate) struct Hub {
    pub(crate) home: Home,
    store: Mutex<Store>,
    rooms: Mutex<Rooms>,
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
        }))
    }

    pub(crate) fn store(&self) -> MutexGuard<'_, Store> {
        lock(&self.store)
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
            "card": conversation.card,
            "state": state(talk),
            "queued": talk.queue.len(),
            "model": talk.model,
        })
    }

    /// Everything that changed after `seen`, and the version to ask for next time.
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
        let value = json!({
            "id": self.id,
            "session": conversation.session(),
            "title": conversation.title.as_deref().map(shown::clean),
            "workspace": conversation.workspace(),
            "agent": conversation.agent,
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
            "models": talk.models,
            "commands": talk.commands,
            "quota": talk.quota,
            "proposing": talk.proposing,
        });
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
