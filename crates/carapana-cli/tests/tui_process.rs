#![cfg(any(target_os = "linux", target_os = "macos"))]

use carapana_protocol::{Autonomy, QueuedMessage, Selection, WorkMode};
use carapana_storage::SessionRegistry;
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::PathBuf,
    process::Command,
    sync::{
        Condvar, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::SystemTime,
};

struct PtyGate {
    available: Mutex<usize>,
    wake: Condvar,
}

static PTY_GATE: PtyGate = PtyGate {
    available: Mutex::new(4),
    wake: Condvar::new(),
};

struct PtyPermit;

impl PtyPermit {
    fn acquire() -> Self {
        let mut available = PTY_GATE.available.lock().expect("pty gate");
        while *available == 0 {
            available = PTY_GATE.wake.wait(available).expect("pty gate");
        }
        *available -= 1;
        Self
    }
}

impl Drop for PtyPermit {
    fn drop(&mut self) {
        let mut available = PTY_GATE.available.lock().expect("pty gate");
        *available += 1;
        PTY_GATE.wake.notify_one();
    }
}

struct PrivateDir(PathBuf);

impl PrivateDir {
    fn new() -> Self {
        static NEXT_ID: AtomicU64 = AtomicU64::new(0);
        let nonce = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let temporary_root = if cfg!(target_os = "macos") {
            PathBuf::from("/tmp")
        } else {
            std::env::temp_dir()
        };
        let path = fs::canonicalize(temporary_root).unwrap().join(format!(
            "carapana-tui-process-{}-{nonce}-{id}",
            std::process::id()
        ));
        fs::create_dir(&path).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        Self(path)
    }
}

impl Drop for PrivateDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn should_choose_paged_destination_in_a_real_tui_terminal() {
    run_tui_process("paged-destination");
}

#[test]
fn should_move_oversized_metadata_item_in_a_real_tui_terminal() {
    run_tui_process("paged-oversized");
}

#[test]
fn should_choose_destination_for_oversized_item_in_a_real_tui_terminal() {
    run_tui_process("paged-oversized-destination");
}

#[test]
fn should_recover_reordered_paged_draft_in_a_real_tui_terminal() {
    run_tui_process("paged-recover");
}

#[test]
fn should_move_paged_queue_in_a_real_tui_terminal() {
    run_tui_process("paged-move");
}

#[test]
fn should_edit_paged_queue_in_a_real_tui_terminal() {
    run_tui_process("paged-edit");
}

#[test]
fn should_reconcile_empty_queue_in_a_real_tui_terminal() {
    run_tui_process("paged-empty");
}

#[test]
fn should_browse_timeline_in_a_real_tui_terminal() {
    run_tui_process("timeline");
}

#[test]
fn should_block_removal_after_real_terminal_resize() {
    run_tui_process("paged-resize");
}

#[test]
fn should_browse_queue_in_a_real_tui_terminal() {
    run_tui_process("paged-queue");
}

#[test]
fn should_initialize_and_restore_a_real_tui_terminal() {
    run_tui_process("inspect");
}

#[test]
fn should_edit_queue_selection_in_a_real_tui_terminal() {
    run_tui_process("edit-selection");
}

#[test]
fn should_keep_last_draft_line_visible_after_scrolling_past_end() {
    run_tui_process("scroll-preview");
}

#[test]
fn should_report_empty_edit_and_keep_original_queue_in_a_real_terminal() {
    run_tui_process("empty-edit");
}

#[test]
fn should_cancel_only_selection_changes_in_a_real_terminal() {
    run_tui_process("cancel-selection");
}

#[test]
fn should_inspect_uncertain_enqueue_before_retry_in_a_real_terminal() {
    run_tui_process("uncertain-enqueue");
}

#[test]
fn should_inspect_uncertain_creation_before_retry_in_a_real_terminal() {
    run_tui_process("uncertain-create");
}

#[test]
fn should_reconcile_lost_hibernation_response_in_a_real_terminal() {
    run_tui_process("uncertain-hibernate");
}

fn run_tui_process(mode: &str) {
    let _permit = PtyPermit::acquire();
    let directory = PrivateDir::new();
    let data_home = directory.0.join("xdg");
    let carapana_data = data_home.join("carapana");
    fs::create_dir(&data_home).unwrap();
    fs::create_dir(&carapana_data).unwrap();
    fs::set_permissions(&carapana_data, fs::Permissions::from_mode(0o700)).unwrap();
    let database_path = carapana_data.join("sessions.sqlite3");
    let mut registry = SessionRegistry::open(&database_path).unwrap();
    registry.create("pty-session", 10).unwrap();
    registry
        .enqueue(
            "pty-session",
            QueuedMessage {
                id: if mode == "paged-resize" {
                    format!("START{}e\u{301}{}TAIL", "界".repeat(114), "界".repeat(120))
                } else {
                    "pty-queued-1".into()
                },
                text: if mode == "scroll-preview" {
                    (0..30)
                        .map(|index| format!("pty-line-{index:02}"))
                        .collect::<Vec<_>>()
                        .join("\n")
                } else {
                    "must remain queued".into()
                },
                origin: "pty-test".into(),
                selection: Selection {
                    profile: "ask".into(),
                    work: WorkMode::Plan,
                    autonomy: Autonomy::Ask,
                    provider: "mock".into(),
                    model: "mock-model".into(),
                    variant: "default".into(),
                },
            },
            11,
        )
        .unwrap();
    if mode == "timeline" {
        for index in 0..20 {
            let mut item = registry.get("pty-session").unwrap().queued_messages[0].clone();
            item.id = format!("private-timeline-{index}");
            item.text = "private-timeline-payload".repeat(256);
            registry.enqueue("pty-session", item, 12).unwrap();
        }
    }
    if mode == "paged-move"
        || mode == "paged-recover"
        || mode == "paged-destination"
        || mode == "paged-oversized"
        || mode == "paged-oversized-destination"
    {
        let mut second = registry.get("pty-session").unwrap().queued_messages[0].clone();
        second.id = "pty-queued-2".into();
        registry.enqueue("pty-session", second, 12).unwrap();
        if mode == "paged-destination" || mode == "paged-oversized-destination" {
            let mut third = registry.get("pty-session").unwrap().queued_messages[0].clone();
            third.id = "pty-queued-3".into();
            registry.enqueue("pty-session", third, 13).unwrap();
        }
    }
    drop(registry);
    if mode == "paged-oversized" || mode == "paged-oversized-destination" {
        let status = Command::new("python3")
            .arg("-c")
            .arg("import sqlite3,sys\nc=sqlite3.connect(sys.argv[1])\nt='z'*(1024*1024+1)\nc.execute(\"UPDATE session_events SET payload_json=json_set(payload_json, '$.message.text', ?) WHERE session_id='pty-session' AND event_type='message_queued' AND json_extract(payload_json, '$.message.id')='pty-queued-1'\", (t,))\nc.execute(\"UPDATE session_snapshots SET state_json=json_set(state_json, '$.queued_messages[0].text', ?) WHERE session_id='pty-session'\", (t,))\nc.commit()")
            .arg(&database_path)
            .status()
            .unwrap();
        assert!(status.success());
    }
    fs::set_permissions(&database_path, fs::Permissions::from_mode(0o600)).unwrap();

    let mut command = Command::new("python3");
    command
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/tui_pty_smoke.py"
        ))
        .arg(env!("CARGO_BIN_EXE_carapanan"))
        .arg(&database_path);
    if mode != "inspect" {
        command.arg(mode);
    }
    let output = command
        .output()
        .expect("Python 3 is required for the Unix PTY integration test");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}
