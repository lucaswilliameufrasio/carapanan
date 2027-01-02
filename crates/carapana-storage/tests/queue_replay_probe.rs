//! Opt-in bounded local measurement; not a daemon or capacity benchmark.
use carapana_protocol::{Autonomy, QueuedMessage, Selection, WorkMode};
use carapana_storage::Database;
use std::{
    fs,
    path::PathBuf,
    time::{Instant, SystemTime, UNIX_EPOCH},
};

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "carapana-queue-probe-{}-{nonce}",
            std::process::id()
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        for file in ["queue.sqlite3", "queue.sqlite3-wal", "queue.sqlite3-shm"] {
            let _ = fs::remove_file(self.0.join(file));
        }
        let _ = fs::remove_dir(&self.0);
    }
}

fn message(id: usize) -> QueuedMessage {
    QueuedMessage {
        id: format!("synthetic-{id}"),
        text: "synthetic queued message".into(),
        origin: "probe".into(),
        selection: Selection {
            profile: "ask".into(),
            work: WorkMode::Plan,
            autonomy: Autonomy::Ask,
            provider: "mock".into(),
            model: "mock".into(),
            variant: "default".into(),
        },
    }
}

#[test]
#[ignore = "bounded release-mode measurement; not part of the normal quality gate"]
fn measure_session_listing_with_growing_histories() {
    for (sessions, length) in [(1_usize, 0_usize), (1, 100), (10, 0), (10, 100)] {
        for run in 0..3 {
            let fixture = Fixture::new();
            let mut database = Database::open(fixture.0.join("queue.sqlite3")).unwrap();
            for index in 0..sessions {
                let session_id = format!("synthetic-session-{index}");
                database.create_session(&session_id, 1).unwrap();
                for id in 0..length {
                    database
                        .enqueue_message(&session_id, message(id), 2)
                        .unwrap();
                }
            }
            assert_eq!(database.list_sessions().unwrap().len(), sessions);
            let mut micros = Vec::new();
            for _ in 0..5 {
                let started = Instant::now();
                assert_eq!(database.list_sessions().unwrap().len(), sessions);
                micros.push(started.elapsed().as_micros());
            }
            println!(
                "sessions={sessions} messages_per_session={length} run={run} listing_us={micros:?}"
            );
        }
    }
}

#[test]
#[ignore = "bounded release-mode measurement; not part of the normal quality gate"]
fn measure_enqueue_with_growing_queue_history() {
    for length in [0_usize, 100, 500] {
        for run in 0..3 {
            let fixture = Fixture::new();
            let mut database = Database::open(fixture.0.join("queue.sqlite3")).unwrap();
            database.create_session("synthetic", 1).unwrap();
            for id in 0..length {
                database
                    .enqueue_message("synthetic", message(id), 2)
                    .unwrap();
            }
            // A single untimed enqueue warms the same path; measured sends continue the same history.
            database
                .enqueue_message("synthetic", message(length), 2)
                .unwrap();
            let mut micros = Vec::new();
            for id in (length + 1)..(length + 6) {
                let started = Instant::now();
                database
                    .enqueue_message("synthetic", message(id), 2)
                    .unwrap();
                micros.push(started.elapsed().as_micros());
            }
            assert_eq!(
                database
                    .load_session("synthetic")
                    .unwrap()
                    .queued_messages
                    .len(),
                length + 6
            );
            println!("queue_length={length} run={run} enqueue_us={micros:?}");
        }
    }
}
