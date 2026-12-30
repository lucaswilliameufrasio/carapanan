#![cfg(any(target_os = "linux", target_os = "macos"))]

use carapana_protocol::{Autonomy, QueuedMessage, Selection, WorkMode};
use carapana_storage::{SessionRegistry, StoredSessionStatus, WorkspaceMetadata};
use std::{
    fs,
    io::{Read, Write},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::{AtomicU64, Ordering},
    thread,
    time::{Duration, Instant, SystemTime},
};

#[cfg(not(target_os = "macos"))]
use std::os::unix::ffi::OsStringExt;

/// Fake daemon side of the step that must precede every mutation on a connection.
fn answer_operator_step(stream: &mut std::os::unix::net::UnixStream) {
    let mut header = [0; 4];
    stream.read_exact(&mut header).unwrap();
    let mut body = vec![0; u32::from_be_bytes(header) as usize];
    stream.read_exact(&mut body).unwrap();
    let step: carapana_protocol::Envelope<carapana_protocol::DaemonRequest> =
        serde_json::from_slice(&body).unwrap();
    assert!(matches!(
        step.payload,
        carapana_protocol::DaemonRequest::RecordOperatorStep { .. }
    ));
    let recorded =
        carapana_protocol::Envelope::new(carapana_protocol::DaemonResponse::OperatorStepRecorded);
    let frame = serde_json::to_vec(&recorded).unwrap();
    stream
        .write_all(&(frame.len() as u32).to_be_bytes())
        .unwrap();
    stream.write_all(&frame).unwrap();
}

struct DaemonGuard(std::process::Child);

impl std::ops::Deref for DaemonGuard {
    type Target = std::process::Child;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl std::ops::DerefMut for DaemonGuard {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

impl Drop for DaemonGuard {
    fn drop(&mut self) {
        if matches!(self.0.try_wait(), Ok(None)) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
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
        let path = fs::canonicalize(temporary_root)
            .unwrap()
            .join(format!("c{}-{nonce}-{id}", std::process::id()));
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

fn start_daemon(directory: &PrivateDir) -> (std::process::Child, PathBuf) {
    let home = directory.0.join("home");
    let data_home = directory.0.join("xdg");
    fs::create_dir_all(&home).unwrap();
    let child = Command::new(env!("CARGO_BIN_EXE_carapanan"))
        .arg("daemon")
        .env("HOME", home)
        .env("XDG_DATA_HOME", &data_home)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    (child, user_data_directory(directory).join("daemon.sock"))
}

fn user_data_directory(directory: &PrivateDir) -> PathBuf {
    #[cfg(target_os = "linux")]
    {
        return directory.0.join("xdg/carapana");
    }
    #[cfg(target_os = "macos")]
    {
        return directory
            .0
            .join("home/Library/Application Support/Carapana");
    }
    #[allow(unreachable_code)]
    directory.0.join("xdg/carapana")
}

fn stop_with_signal(
    child: &mut std::process::Child,
    signal: &str,
) -> (std::process::ExitStatus, String) {
    let result = Command::new("kill")
        .args([signal, &child.id().to_string()])
        .status()
        .unwrap();
    assert!(result.success(), "could not send {signal} to daemon");
    let status = child.wait().unwrap();
    let mut stderr = String::new();
    child
        .stderr
        .take()
        .unwrap()
        .read_to_string(&mut stderr)
        .unwrap();
    (status, stderr)
}

fn wait_for_socket(child: &mut std::process::Child, socket: &Path) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if socket.exists() {
            return;
        }
        if let Some(status) = child.try_wait().unwrap() {
            let mut stderr = String::new();
            child
                .stderr
                .take()
                .unwrap()
                .read_to_string(&mut stderr)
                .unwrap();
            panic!("daemon exited before binding socket ({status}): {}", stderr);
        }
        thread::sleep(Duration::from_millis(20));
    }
    panic!("daemon did not bind socket before timeout");
}

#[test]
fn should_keep_macos_daemon_process_socket_path_below_sun_len() {
    let directory = PrivateDir::new();
    let socket_path = directory
        .0
        .join("home/Library/Application Support/Carapana/daemon.sock");

    assert!(socket_path.to_str().unwrap().len() < 104);
}

fn assert_cli_reads_and_stops_daemon(signal: &str) {
    let directory = PrivateDir::new();
    let (daemon, socket) = start_daemon(&directory);
    let mut daemon = DaemonGuard(daemon);
    wait_for_socket(&mut daemon, &socket);

    let binary = env!("CARGO_BIN_EXE_carapanan");
    for command in ["sessions", "attention"] {
        let output = Command::new(binary)
            .args([command, "--json"])
            .env("HOME", directory.0.join("home"))
            .env("XDG_DATA_HOME", directory.0.join("xdg"))
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "carapanan {command} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "[]");
    }

    let (status, stderr) = stop_with_signal(&mut daemon, signal);
    assert!(status.success(), "daemon did not stop cleanly: {stderr}");
    assert!(!socket.exists(), "daemon socket remained after shutdown");
}

fn message(id: &str, text: &str) -> QueuedMessage {
    QueuedMessage {
        id: id.into(),
        text: text.into(),
        origin: "daemon-recovery-test".into(),
        selection: Selection {
            profile: "ask".into(),
            work: WorkMode::Plan,
            autonomy: Autonomy::Ask,
            provider: "mock".into(),
            model: "mock-model".into(),
            variant: "default".into(),
        },
    }
}

fn seed_interrupted_and_paused_sessions(directory: &PrivateDir) {
    let data_directory = user_data_directory(directory);
    fs::create_dir_all(&data_directory).unwrap();
    fs::set_permissions(&data_directory, fs::Permissions::from_mode(0o700)).unwrap();
    let database_path = data_directory.join("sessions.sqlite3");
    let mut registry = SessionRegistry::open(&database_path).unwrap();
    registry.create("interrupted", 10).unwrap();
    registry
        .enqueue(
            "interrupted",
            message("active-message", "do not repeat"),
            11,
        )
        .unwrap();
    registry
        .enqueue("interrupted", message("queued-message", "keep queued"), 12)
        .unwrap();
    registry.start_next("interrupted", 13).unwrap();
    registry.create("already-paused", 20).unwrap();
    registry
        .enqueue(
            "already-paused",
            message("paused-queue", "still waiting"),
            21,
        )
        .unwrap();
    drop(registry);
    fs::set_permissions(&database_path, fs::Permissions::from_mode(0o600)).unwrap();
}

fn run_cli(directory: &PrivateDir, arguments: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_carapanan"))
        .args(arguments)
        .env("HOME", directory.0.join("home"))
        .env("XDG_DATA_HOME", directory.0.join("xdg"))
        .output()
        .unwrap()
}

fn wait_for_daemon_ready(directory: &PrivateDir, session_id: &str) {
    // The Unix socket is bound before startup recovery; a completed RPC is the readiness barrier.
    let output = run_cli(directory, &["show", session_id, "--json"]);
    assert!(
        output.status.success(),
        "daemon did not serve readiness request: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn run_cli_with_stdin(
    directory: &PrivateDir,
    arguments: &[&str],
    input: &[u8],
) -> std::process::Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_carapanan"))
        .args(arguments)
        .env("HOME", directory.0.join("home"))
        .env("XDG_DATA_HOME", directory.0.join("xdg"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    child.wait_with_output().unwrap()
}

#[test]
fn should_create_a_paused_session_and_queue_stdin_without_starting_or_echoing_work() {
    let directory = PrivateDir::new();
    let workspace = directory.0.join("workspace");
    fs::create_dir(&workspace).unwrap();
    let (daemon, socket) = start_daemon(&directory);
    let mut daemon = DaemonGuard(daemon);
    wait_for_socket(&mut daemon, &socket);

    let workspace_string = workspace.to_str().unwrap();
    let created = Command::new(env!("CARGO_BIN_EXE_carapanan"))
        .args(["create", "--workspace", "."])
        .current_dir(&workspace)
        .env("HOME", directory.0.join("home"))
        .env("XDG_DATA_HOME", directory.0.join("xdg"))
        .output()
        .unwrap();
    assert!(
        created.status.success(),
        "session creation failed: {}",
        String::from_utf8_lossy(&created.stderr)
    );
    let created_stdout = String::from_utf8(created.stdout).unwrap();
    assert!(!created_stdout.contains(workspace_string));
    let session_id = created_stdout
        .strip_prefix("Created paused session ")
        .and_then(|line| line.strip_suffix(". No provider or tools were started.\n"))
        .expect("creation should return only the generated session id")
        .to_owned();

    let prompt = "private prompt marker must not be echoed by queue";
    let input = format!(
        r#"{{"text":"{prompt}","selection":{{"profile":"operator-choice","work":"plan","autonomy":"ask","provider":"operator-choice","model":"operator-choice","variant":"default"}}}}"#
    );
    let queued = run_cli_with_stdin(&directory, &["queue", &session_id], input.as_bytes());
    assert!(
        queued.status.success(),
        "queue failed: {}",
        String::from_utf8_lossy(&queued.stderr)
    );
    let queued_stdout = String::from_utf8(queued.stdout).unwrap();
    assert!(!queued_stdout.contains("remains paused"));
    assert!(queued_stdout.contains("No provider or tools were started by this request."));
    assert!(!queued_stdout.contains(prompt));
    assert!(!String::from_utf8_lossy(&queued.stderr).contains(prompt));

    let inspected = run_cli(
        &directory,
        &["show", &session_id, "--events-after", "0", "--json"],
    );
    assert!(
        inspected.status.success(),
        "session inspection failed: {}",
        String::from_utf8_lossy(&inspected.stderr)
    );
    let inspected: serde_json::Value = serde_json::from_slice(&inspected.stdout).unwrap();
    assert_eq!(inspected["snapshot"]["status"], "paused");
    assert!(inspected["snapshot"]["active_message"].is_null());
    assert_eq!(
        inspected["snapshot"]["queued_messages"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(inspected["snapshot"]["queued_messages"][0]["text"], prompt);
    assert_eq!(inspected["snapshot"]["queued_messages"][0]["origin"], "cli");
    let events = inspected["events"]["events"].as_array().unwrap();
    assert_eq!(events.len(), 2);
    assert_eq!(events[1]["event"]["type"], "message_queued");
    assert!(
        events
            .iter()
            .all(|event| event["event"]["type"] != "message_started")
    );
    let sequence = inspected["snapshot"]["event_sequence"]
        .as_i64()
        .unwrap()
        .to_string();
    let reason = run_cli(
        &directory,
        &[
            "pause-reason",
            &session_id,
            "--expected-sequence",
            &sequence,
        ],
    );
    assert!(reason.status.success());
    let reason: serde_json::Value = serde_json::from_slice(&reason.stdout).unwrap();
    assert_eq!(
        reason["event_sequence"],
        inspected["snapshot"]["event_sequence"]
    );
    assert!(reason.get("reason").is_none());

    let hibernated = run_cli(&directory, &["hibernate", &session_id]);
    assert!(
        hibernated.status.success(),
        "hibernation failed: {}",
        String::from_utf8_lossy(&hibernated.stderr)
    );
    assert!(
        String::from_utf8_lossy(&hibernated.stdout)
            .contains("no resources or processes were changed")
    );
    let stale = run_cli(
        &directory,
        &[
            "pause-reason",
            &session_id,
            "--expected-sequence",
            &sequence,
        ],
    );
    assert!(!stale.status.success());
    assert!(stale.stdout.is_empty());
    assert!(String::from_utf8_lossy(&stale.stderr).contains("session event sequence changed"));

    let hibernated_state = run_cli(
        &directory,
        &["show", &session_id, "--events-after", "0", "--json"],
    );
    assert!(hibernated_state.status.success());
    let hibernated_state: serde_json::Value =
        serde_json::from_slice(&hibernated_state.stdout).unwrap();
    assert_eq!(hibernated_state["snapshot"]["status"], "hibernated");
    assert_eq!(
        hibernated_state["snapshot"]["queued_messages"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        hibernated_state["events"]["events"][2]["event"]["type"],
        "hibernated"
    );

    let woken = run_cli(&directory, &["wake", &session_id]);
    assert!(
        woken.status.success(),
        "wake failed: {}",
        String::from_utf8_lossy(&woken.stderr)
    );
    assert!(String::from_utf8_lossy(&woken.stdout).contains("no work was started"));

    let woken_state = run_cli(
        &directory,
        &["show", &session_id, "--events-after", "0", "--json"],
    );
    assert!(woken_state.status.success());
    let woken_state: serde_json::Value = serde_json::from_slice(&woken_state.stdout).unwrap();
    assert_eq!(woken_state["snapshot"]["status"], "paused");
    assert_eq!(
        woken_state["snapshot"]["queued_messages"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(woken_state["events"]["events"].as_array().unwrap().len(), 4);
    assert_eq!(woken_state["events"]["events"][3]["event"]["type"], "woken");

    let invalid_workspace = directory.0.join("workspace-that-does-not-exist");
    let rejected = Command::new(env!("CARGO_BIN_EXE_carapanan"))
        .args(["create", "--workspace"])
        .arg(&invalid_workspace)
        .env("HOME", directory.0.join("home"))
        .env("XDG_DATA_HOME", directory.0.join("xdg"))
        .output()
        .unwrap();
    assert!(!rejected.status.success());
    assert!(
        !String::from_utf8_lossy(&rejected.stderr)
            .contains(&invalid_workspace.to_string_lossy().to_string())
    );
}

#[test]
fn should_remove_only_the_versioned_queued_message_via_cli() {
    let directory = PrivateDir::new();
    let data_directory = user_data_directory(&directory);
    fs::create_dir_all(&data_directory).unwrap();
    fs::set_permissions(&data_directory, fs::Permissions::from_mode(0o700)).unwrap();
    let database = data_directory.join("sessions.sqlite3");
    let mut registry = SessionRegistry::open(&database).unwrap();
    registry.create("session-1", 10).unwrap();
    let queued = registry
        .enqueue("session-1", message("m1", "synthetic"), 11)
        .unwrap();
    drop(registry);
    fs::set_permissions(&database, fs::Permissions::from_mode(0o600)).unwrap();
    let (daemon, socket) = start_daemon(&directory);
    let mut daemon = DaemonGuard(daemon);
    wait_for_socket(&mut daemon, &socket);
    wait_for_daemon_ready(&directory, "session-1");
    let sequence = queued.event_sequence.to_string();
    let removed = run_cli(
        &directory,
        &[
            "queue-remove",
            "session-1",
            "m1",
            "--expected-sequence",
            &sequence,
        ],
    );
    assert!(
        removed.status.success(),
        "removal failed: {}",
        String::from_utf8_lossy(&removed.stderr)
    );
    assert!(String::from_utf8_lossy(&removed.stdout).contains("No work was started"));
    let retry = run_cli(
        &directory,
        &[
            "queue-remove",
            "session-1",
            "m1",
            "--expected-sequence",
            &sequence,
        ],
    );
    assert!(!retry.status.success());
    assert!(retry.stdout.is_empty());
    let snapshot = run_cli(&directory, &["show", "session-1", "--json"]);
    assert!(snapshot.status.success());
    let snapshot: serde_json::Value = serde_json::from_slice(&snapshot.stdout).unwrap();
    assert_eq!(
        snapshot["snapshot"]["queued_messages"]
            .as_array()
            .unwrap()
            .len(),
        0
    );
    assert!(snapshot["snapshot"]["active_message"].is_null());
    let (status, _) = stop_with_signal(&mut daemon, "-TERM");
    assert!(status.success());
    let registry = SessionRegistry::open(&database).unwrap();
    assert_eq!(
        registry.get("session-1").unwrap().event_sequence,
        queued.event_sequence + 1
    );
}

#[test]
fn should_move_queued_messages_via_cli_without_starting_work() {
    let directory = PrivateDir::new();
    let data_directory = user_data_directory(&directory);
    fs::create_dir_all(&data_directory).unwrap();
    fs::set_permissions(&data_directory, fs::Permissions::from_mode(0o700)).unwrap();
    let database = data_directory.join("sessions.sqlite3");
    let mut registry = SessionRegistry::open(&database).unwrap();
    registry.create("session-1", 10).unwrap();
    registry
        .enqueue("session-1", message("m1", "first"), 11)
        .unwrap();
    let queued = registry
        .enqueue("session-1", message("m2", "second"), 12)
        .unwrap();
    drop(registry);
    fs::set_permissions(&database, fs::Permissions::from_mode(0o600)).unwrap();
    let (daemon, socket) = start_daemon(&directory);
    let mut daemon = DaemonGuard(daemon);
    wait_for_socket(&mut daemon, &socket);
    wait_for_daemon_ready(&directory, "session-1");
    let sequence = queued.event_sequence.to_string();
    let args = [
        "queue-move",
        "session-1",
        "m2",
        "--before",
        "m1",
        "--expected-sequence",
        &sequence,
    ];
    let moved = run_cli(&directory, &args);
    assert!(
        moved.status.success(),
        "move failed: {}",
        String::from_utf8_lossy(&moved.stderr)
    );
    assert!(String::from_utf8_lossy(&moved.stdout).contains("No work was started"));
    let stale = run_cli(&directory, &args);
    assert!(!stale.status.success());
    assert!(stale.stdout.is_empty());
    let snapshot = run_cli(&directory, &["show", "session-1", "--json"]);
    assert!(snapshot.status.success());
    let snapshot: serde_json::Value = serde_json::from_slice(&snapshot.stdout).unwrap();
    assert_eq!(snapshot["snapshot"]["queued_messages"][0]["id"], "m2");
    assert_eq!(snapshot["snapshot"]["queued_messages"][1]["id"], "m1");
    assert!(snapshot["snapshot"]["active_message"].is_null());
    let next_sequence = snapshot["snapshot"]["event_sequence"]
        .as_i64()
        .unwrap()
        .to_string();
    let to_end = run_cli(
        &directory,
        &[
            "queue-move",
            "session-1",
            "m2",
            "--end",
            "--expected-sequence",
            &next_sequence,
        ],
    );
    assert!(
        to_end.status.success(),
        "move to end failed: {}",
        String::from_utf8_lossy(&to_end.stderr)
    );
    let (status, _) = stop_with_signal(&mut daemon, "-TERM");
    assert!(status.success());
    let registry = SessionRegistry::open(&database).unwrap();
    let session = registry.get("session-1").unwrap();
    assert_eq!(session.queued_messages[0].id, "m1");
    assert_eq!(session.queued_messages[1].id, "m2");
    assert!(session.active_message.is_none());
}

#[test]
#[cfg(target_os = "linux")]
fn account_listing_redacts_other_accounts_tokens_in_text_and_json() {
    use sha2::{Digest, Sha256};

    let directory = PrivateDir::new();
    let data_directory = user_data_directory(&directory);
    fs::create_dir_all(&data_directory).unwrap();
    fs::set_permissions(&data_directory, fs::Permissions::from_mode(0o700)).unwrap();
    let marker = "synthetic-cross-account-secret";
    let records = [
        serde_json::json!({"version": 1, "client_id": "ordinary-client", "subject": "ordinary-subject", "email": "ordinary@example.invalid", "scopes": [], "access_token": marker, "refresh_token": "other-refresh", "id_token": "other-id", "expires_at_unix_seconds": 123}),
        serde_json::json!({"version": 1, "client_id": format!("client-{marker}"), "subject": format!("subject-{marker}"), "email": format!("{marker}@example.invalid"), "scopes": [], "access_token": "second-access", "refresh_token": null, "id_token": "second-id", "expires_at_unix_seconds": 123}),
    ];
    let mut files = Vec::new();
    for record in records {
        let client_id = record["client_id"].as_str().unwrap();
        let digest = Sha256::digest(client_id.as_bytes());
        let mut hex = String::with_capacity(digest.len() * 2);
        for byte in digest {
            hex.push_str(&format!("{byte:02x}"));
        }
        let path = data_directory.join(format!("chatgpt-{hex}.json"));
        let content = serde_json::to_vec(&record).unwrap();
        fs::write(&path, &content).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        files.push((path, content));
    }
    for args in [
        vec!["chatgpt", "accounts"],
        vec!["chatgpt", "accounts", "--json"],
    ] {
        let output = run_cli(&directory, &args);
        assert!(output.status.success(), "account listing failed");
        let text = String::from_utf8(output.stdout).unwrap();
        assert!(!text.contains(marker));
        assert!(text.contains("ordinary-client"));
        assert!(!String::from_utf8_lossy(&output.stderr).contains(marker));
        if args.contains(&"--json") {
            let entries: serde_json::Value = serde_json::from_str(&text).unwrap();
            assert_eq!(entries.as_array().unwrap().len(), 2);
            assert!(
                entries
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|entry| entry["client_id"] == "" && entry["email"].is_null())
            );
        }
    }
    for (path, original) in files {
        assert_eq!(fs::read(path).unwrap(), original);
    }
}

#[test]
fn hibernate_and_wake_reject_wrong_target_and_lost_response() {
    use std::os::unix::net::UnixListener;

    for operation in ["hibernate", "wake"] {
        for mode in 0..3 {
            let directory = PrivateDir::new();
            let data_directory = user_data_directory(&directory);
            fs::create_dir_all(&data_directory).unwrap();
            fs::set_permissions(&data_directory, fs::Permissions::from_mode(0o700)).unwrap();
            let listener = UnixListener::bind(data_directory.join("daemon.sock")).unwrap();
            let server = thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                answer_operator_step(&mut stream);
                let mut header = [0; 4];
                stream.read_exact(&mut header).unwrap();
                let mut body = vec![0; u32::from_be_bytes(header) as usize];
                stream.read_exact(&mut body).unwrap();
                let request: carapana_protocol::Envelope<carapana_protocol::DaemonRequest> =
                    serde_json::from_slice(&body).unwrap();
                match operation {
                    "hibernate" => assert!(matches!(
                        request.payload,
                        carapana_protocol::DaemonRequest::HibernateSession { .. }
                    )),
                    _ => assert!(matches!(
                        request.payload,
                        carapana_protocol::DaemonRequest::WakeSession { .. }
                    )),
                }
                if mode != 1 {
                    let response = if mode == 2 {
                        carapana_protocol::DaemonResponse::Error {
                            code: carapana_protocol::DaemonErrorCode::StorageUnavailable,
                        }
                    } else if operation == "hibernate" {
                        carapana_protocol::DaemonResponse::SessionHibernated {
                            session_id: "synthetic-other-session".into(),
                        }
                    } else {
                        carapana_protocol::DaemonResponse::SessionWoken {
                            session_id: "synthetic-other-session".into(),
                        }
                    };
                    let body =
                        serde_json::to_vec(&carapana_protocol::Envelope::new(response)).unwrap();
                    stream
                        .write_all(&(body.len() as u32).to_be_bytes())
                        .unwrap();
                    stream.write_all(&body).unwrap();
                }
                drop(stream);
                listener
            });
            let output = run_cli(&directory, &[operation, "session-1"]);
            let listener = server.join().unwrap();
            assert!(!output.status.success());
            assert!(output.stdout.is_empty());
            let error = String::from_utf8_lossy(&output.stderr);
            assert!(error.contains("outcome may be uncertain"));
            assert!(error.contains("inspect session before retry"));
            if mode == 2 {
                assert!(error.contains("StorageUnavailable"));
            }
            assert!(!error.contains("synthetic-other-session"));
            listener.set_nonblocking(true).unwrap();
            assert_eq!(
                listener.accept().unwrap_err().kind(),
                std::io::ErrorKind::WouldBlock
            );
        }
    }
}

#[test]
fn recovery_rejects_success_for_a_different_target() {
    use std::os::unix::net::UnixListener;

    for scenario in ["ack", "resume"] {
        let directory = PrivateDir::new();
        let data_directory = user_data_directory(&directory);
        fs::create_dir_all(&data_directory).unwrap();
        fs::set_permissions(&data_directory, fs::Permissions::from_mode(0o700)).unwrap();
        let listener = UnixListener::bind(data_directory.join("daemon.sock")).unwrap();
        let server = thread::spawn(move || {
            let count = if scenario == "resume" { 2 } else { 1 };
            for index in 0..count {
                let (mut stream, _) = listener.accept().unwrap();
                // The workspace review that precedes a resume is a read and records no step.
                if scenario == "ack" || index == 1 {
                    answer_operator_step(&mut stream);
                }
                let mut header = [0; 4];
                stream.read_exact(&mut header).unwrap();
                let mut body = vec![0; u32::from_be_bytes(header) as usize];
                stream.read_exact(&mut body).unwrap();
                let _: carapana_protocol::Envelope<carapana_protocol::DaemonRequest> =
                    serde_json::from_slice(&body).unwrap();
                let response = if scenario == "ack" {
                    carapana_protocol::DaemonResponse::RecoveryPathAcknowledged {
                        path: "synthetic-unrelated-path".into(),
                        status: carapana_protocol::WorkspaceFileReviewStatus::Changed,
                    }
                } else if index == 0 {
                    carapana_protocol::DaemonResponse::WorkspaceReview {
                        review: carapana_protocol::WorkspaceFileReview { files: vec![] },
                    }
                } else {
                    carapana_protocol::DaemonResponse::RecoveryResumed {
                        session_id: "synthetic-unrelated-session".into(),
                    }
                };
                let body = serde_json::to_vec(&carapana_protocol::Envelope::new(response)).unwrap();
                stream
                    .write_all(&(body.len() as u32).to_be_bytes())
                    .unwrap();
                stream.write_all(&body).unwrap();
            }
            listener
        });
        let args = if scenario == "ack" {
            vec![
                "acknowledge-recovery-path",
                "session-1",
                "source.txt",
                "--confirm",
            ]
        } else {
            vec!["resume-recovered", "session-1", "--confirm"]
        };
        let output = run_cli(&directory, &args);
        let listener = server.join().unwrap();
        assert!(!output.status.success());
        assert!(String::from_utf8_lossy(&output.stderr).contains("outcome may be uncertain"));
        assert!(!String::from_utf8_lossy(&output.stdout).contains("synthetic-unrelated"));
        assert!(!String::from_utf8_lossy(&output.stderr).contains("synthetic-unrelated"));
        listener.set_nonblocking(true).unwrap();
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }
}

#[test]
fn recovery_ipc_failures_do_not_echo_or_retry() {
    use std::os::unix::net::UnixListener;

    for (scenario, lost) in [
        ("ack", false),
        ("ack", true),
        ("preflight", false),
        ("resume", false),
        ("resume", true),
    ] {
        let directory = PrivateDir::new();
        let data_directory = user_data_directory(&directory);
        fs::create_dir_all(&data_directory).unwrap();
        fs::set_permissions(&data_directory, fs::Permissions::from_mode(0o700)).unwrap();
        let listener = UnixListener::bind(data_directory.join("daemon.sock")).unwrap();
        let server = thread::spawn(move || {
            let requests = if scenario == "resume" { 2 } else { 1 };
            for index in 0..requests {
                let (mut stream, _) = listener.accept().unwrap();
                // The workspace review that precedes a resume is a read and records no step.
                if scenario == "ack" || index == 1 {
                    answer_operator_step(&mut stream);
                }
                let mut header = [0; 4];
                stream.read_exact(&mut header).unwrap();
                let mut body = vec![0; u32::from_be_bytes(header) as usize];
                stream.read_exact(&mut body).unwrap();
                let request: carapana_protocol::Envelope<carapana_protocol::DaemonRequest> =
                    serde_json::from_slice(&body).unwrap();
                if scenario == "ack" {
                    assert!(matches!(
                        request.payload,
                        carapana_protocol::DaemonRequest::AcknowledgeRecoveryPath { .. }
                    ));
                } else if index == 0 {
                    assert!(matches!(
                        request.payload,
                        carapana_protocol::DaemonRequest::ReviewWorkspace { .. }
                    ));
                } else {
                    assert!(matches!(
                        request.payload,
                        carapana_protocol::DaemonRequest::ResumeRecovered { .. }
                    ));
                }
                if lost && index + 1 == requests {
                    continue;
                }
                let response = if scenario == "resume" && index == 0 {
                    carapana_protocol::DaemonResponse::WorkspaceReview {
                        review: carapana_protocol::WorkspaceFileReview { files: vec![] },
                    }
                } else {
                    carapana_protocol::DaemonResponse::SessionCreated {
                        session_id: "synthetic-private-response".into(),
                    }
                };
                let body = serde_json::to_vec(&carapana_protocol::Envelope::new(response)).unwrap();
                stream
                    .write_all(&(body.len() as u32).to_be_bytes())
                    .unwrap();
                stream.write_all(&body).unwrap();
            }
            listener
        });
        let arguments = if scenario == "ack" {
            vec![
                "acknowledge-recovery-path",
                "session-1",
                "file.txt",
                "--confirm",
            ]
        } else {
            vec!["resume-recovered", "session-1", "--confirm"]
        };
        let output = run_cli(&directory, &arguments);
        let listener = server.join().unwrap();
        assert!(!output.status.success());
        assert!(!String::from_utf8_lossy(&output.stderr).contains("synthetic-private-response"));
        assert!(!String::from_utf8_lossy(&output.stdout).contains("synthetic-private-response"));
        if scenario != "preflight" {
            assert!(String::from_utf8_lossy(&output.stderr).contains("outcome may be uncertain"));
            assert!(String::from_utf8_lossy(&output.stderr).contains("inspect"));
        }
        listener.set_nonblocking(true).unwrap();
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }
}

#[test]
fn unexpected_read_responses_do_not_echo_private_fields() {
    use std::os::unix::net::UnixListener;

    for arguments in [
        vec!["sessions"],
        vec!["attention"],
        vec!["review-workspace", "session-1"],
    ] {
        let directory = PrivateDir::new();
        let data_directory = user_data_directory(&directory);
        fs::create_dir_all(&data_directory).unwrap();
        fs::set_permissions(&data_directory, fs::Permissions::from_mode(0o700)).unwrap();
        let listener = UnixListener::bind(data_directory.join("daemon.sock")).unwrap();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut header = [0; 4];
            stream.read_exact(&mut header).unwrap();
            let mut body = vec![0; u32::from_be_bytes(header) as usize];
            stream.read_exact(&mut body).unwrap();
            let _: carapana_protocol::Envelope<carapana_protocol::DaemonRequest> =
                serde_json::from_slice(&body).unwrap();
            let response = carapana_protocol::DaemonResponse::SessionCreated {
                session_id: "synthetic-private-field".into(),
            };
            let body = serde_json::to_vec(&carapana_protocol::Envelope::new(response)).unwrap();
            stream
                .write_all(&(body.len() as u32).to_be_bytes())
                .unwrap();
            stream.write_all(&body).unwrap();
        });
        let output = run_cli(&directory, &arguments);
        server.join().unwrap();
        assert!(!output.status.success());
        assert!(String::from_utf8_lossy(&output.stderr).contains("unexpected response"));
        assert!(!String::from_utf8_lossy(&output.stdout).contains("synthetic-private-field"));
        assert!(!String::from_utf8_lossy(&output.stderr).contains("synthetic-private-field"));
    }
}

#[test]
fn create_uncertain_response_requires_inspection_without_retry() {
    use std::os::unix::net::UnixListener;

    for kind in ["lost", "incompatible", "empty-id", "error"] {
        let directory = PrivateDir::new();
        let data_directory = user_data_directory(&directory);
        fs::create_dir_all(&data_directory).unwrap();
        fs::set_permissions(&data_directory, fs::Permissions::from_mode(0o700)).unwrap();
        let database = data_directory.join("sessions.sqlite3");
        drop(SessionRegistry::open(&database).unwrap());
        let listener = UnixListener::bind(data_directory.join("daemon.sock")).unwrap();
        let db_path = database.clone();
        let worker = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            answer_operator_step(&mut stream);
            let mut header = [0; 4];
            stream.read_exact(&mut header).unwrap();
            let mut body = vec![0; u32::from_be_bytes(header) as usize];
            stream.read_exact(&mut body).unwrap();
            let request: carapana_protocol::Envelope<carapana_protocol::DaemonRequest> =
                serde_json::from_slice(&body).unwrap();
            assert!(matches!(
                request.payload,
                carapana_protocol::DaemonRequest::CreateSession { .. }
            ));
            SessionRegistry::open(&db_path)
                .unwrap()
                .create("committed", 10)
                .unwrap();
            let response = match kind {
                "lost" => None,
                "incompatible" => Some(carapana_protocol::DaemonResponse::Sessions {
                    sessions: Vec::new(),
                }),
                "empty-id" => Some(carapana_protocol::DaemonResponse::SessionCreated {
                    session_id: String::new(),
                }),
                _ => Some(carapana_protocol::DaemonResponse::Error {
                    code: carapana_protocol::DaemonErrorCode::StorageUnavailable,
                }),
            };
            if let Some(response) = response {
                let body = serde_json::to_vec(&carapana_protocol::Envelope::new(response)).unwrap();
                stream
                    .write_all(&(body.len() as u32).to_be_bytes())
                    .unwrap();
                stream.write_all(&body).unwrap();
            }
            drop(stream);
            listener
        });
        let output = run_cli(
            &directory,
            &["create", "--workspace", "/synthetic-private-workspace"],
        );
        let listener = worker.join().unwrap();
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(error.contains("outcome may be uncertain"));
        assert!(error.contains("inspect sessions before retry"));
        assert!(!error.contains("synthetic-private-workspace"));
        listener.set_nonblocking(true).unwrap();
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
        assert!(
            SessionRegistry::open(&database)
                .unwrap()
                .get("committed")
                .is_ok()
        );
    }
}

#[test]
fn queue_does_not_claim_active_session_is_paused() {
    let directory = PrivateDir::new();
    let data_directory = user_data_directory(&directory);
    fs::create_dir_all(&data_directory).unwrap();
    fs::set_permissions(&data_directory, fs::Permissions::from_mode(0o700)).unwrap();
    let database = data_directory.join("sessions.sqlite3");
    let mut registry = SessionRegistry::open(&database).unwrap();
    registry.create("session-1", 10).unwrap();
    registry
        .enqueue("session-1", message("active", "synthetic active"), 11)
        .unwrap();
    drop(registry);
    fs::set_permissions(&database, fs::Permissions::from_mode(0o600)).unwrap();
    let (daemon, socket) = start_daemon(&directory);
    let mut daemon = DaemonGuard(daemon);
    wait_for_socket(&mut daemon, &socket);
    wait_for_daemon_ready(&directory, "session-1");
    let mut registry = SessionRegistry::open(&database).unwrap();
    registry.start_next("session-1", 20).unwrap();
    let input = br#"{"text":"synthetic queued","selection":{"profile":"ask","work":"plan","autonomy":"ask","provider":"mock","model":"mock-model","variant":"default"}}"#;
    let output = run_cli_with_stdin(&directory, &["queue", "session-1"], input);
    assert!(output.status.success());
    assert!(!String::from_utf8_lossy(&output.stdout).contains("remains paused"));
    let state = registry.get("session-1").unwrap();
    assert_eq!(state.active_message.unwrap().id, "active");
    assert_eq!(state.queued_messages.len(), 1);
    assert_eq!(state.queued_messages[0].text, "synthetic queued");
    let (status, _) = stop_with_signal(&mut daemon, "-TERM");
    assert!(status.success());
}

#[test]
fn enqueue_uncertain_response_reports_inspection_and_does_not_retry() {
    use std::os::unix::net::UnixListener;

    for response_kind in ["lost", "incompatible", "wrong-session", "empty-id", "error"] {
        let directory = PrivateDir::new();
        let data_directory = user_data_directory(&directory);
        fs::create_dir_all(&data_directory).unwrap();
        fs::set_permissions(&data_directory, fs::Permissions::from_mode(0o700)).unwrap();
        let database = data_directory.join("sessions.sqlite3");
        let mut registry = SessionRegistry::open(&database).unwrap();
        registry.create("session-1", 10).unwrap();
        drop(registry);
        let listener = UnixListener::bind(data_directory.join("daemon.sock")).unwrap();
        let db_path = database.clone();
        let worker = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            answer_operator_step(&mut stream);
            let mut header = [0; 4];
            stream.read_exact(&mut header).unwrap();
            let mut frame = vec![0; u32::from_be_bytes(header) as usize];
            stream.read_exact(&mut frame).unwrap();
            let request: carapana_protocol::Envelope<carapana_protocol::DaemonRequest> =
                serde_json::from_slice(&frame).unwrap();
            let carapana_protocol::DaemonRequest::EnqueueMessage {
                session_id,
                text,
                selection,
                origin,
            } = request.payload
            else {
                panic!("unexpected request")
            };
            let message = QueuedMessage {
                id: "committed".into(),
                text,
                selection,
                origin: origin.as_str().into(),
            };
            SessionRegistry::open(&db_path)
                .unwrap()
                .enqueue(&session_id, message, 11)
                .unwrap();
            let response = match response_kind {
                "incompatible" => Some(carapana_protocol::DaemonResponse::Sessions {
                    sessions: Vec::new(),
                }),
                "wrong-session" => Some(carapana_protocol::DaemonResponse::MessageQueued {
                    session_id: "other-session".into(),
                    message_id: "committed".into(),
                }),
                "empty-id" => Some(carapana_protocol::DaemonResponse::MessageQueued {
                    session_id: "session-1".into(),
                    message_id: "".into(),
                }),
                "error" => Some(carapana_protocol::DaemonResponse::Error {
                    code: carapana_protocol::DaemonErrorCode::StorageUnavailable,
                }),
                _ => None,
            };
            if let Some(response) = response {
                let body = serde_json::to_vec(&carapana_protocol::Envelope::new(response)).unwrap();
                stream
                    .write_all(&(body.len() as u32).to_be_bytes())
                    .unwrap();
                stream.write_all(&body).unwrap();
            }
            drop(stream);
            listener
        });
        let input = br#"{"text":"synthetic private intent","selection":{"profile":"ask","work":"plan","autonomy":"ask","provider":"mock","model":"mock-model","variant":"default"}}"#;
        let output = run_cli_with_stdin(&directory, &["queue", "session-1"], input);
        let listener = worker.join().unwrap();
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(error.contains("outcome may be uncertain"));
        assert!(error.contains("inspect session before retry"));
        assert!(!error.contains("synthetic private intent"));
        listener.set_nonblocking(true).unwrap();
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
        let state = SessionRegistry::open(&database)
            .unwrap()
            .get("session-1")
            .unwrap();
        assert_eq!(state.queued_messages.len(), 1);
        assert_eq!(state.queued_messages[0].text, "synthetic private intent");
        assert!(state.active_message.is_none());
    }
}

#[test]
fn queue_mutation_lost_response_reports_uncertain_and_does_not_retry() {
    use std::os::unix::net::UnixListener;

    for (operation, mode) in [
        ("remove", 0),
        ("move", 0),
        ("remove", 1),
        ("move", 1),
        ("remove", 2),
        ("move", 2),
    ] {
        let directory = PrivateDir::new();
        let data_directory = user_data_directory(&directory);
        fs::create_dir_all(&data_directory).unwrap();
        fs::set_permissions(&data_directory, fs::Permissions::from_mode(0o700)).unwrap();
        let database = data_directory.join("sessions.sqlite3");
        let mut registry = SessionRegistry::open(&database).unwrap();
        registry.create("session-1", 10).unwrap();
        registry
            .enqueue("session-1", message("first", "synthetic first"), 11)
            .unwrap();
        let initial = registry
            .enqueue("session-1", message("second", "synthetic second"), 12)
            .unwrap();
        drop(registry);
        let listener = UnixListener::bind(data_directory.join("daemon.sock")).unwrap();
        let db_path = database.clone();
        let worker = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            answer_operator_step(&mut stream);
            let mut header = [0; 4];
            stream.read_exact(&mut header).unwrap();
            let mut frame = vec![0; u32::from_be_bytes(header) as usize];
            stream.read_exact(&mut frame).unwrap();
            let request: carapana_protocol::Envelope<carapana_protocol::DaemonRequest> =
                serde_json::from_slice(&frame).unwrap();
            let mut registry = SessionRegistry::open(&db_path).unwrap();
            match request.payload {
                carapana_protocol::DaemonRequest::RemoveQueuedMessage {
                    session_id,
                    message_id,
                    expected_sequence,
                } => {
                    registry
                        .remove_queued_message(&session_id, &message_id, expected_sequence, 13)
                        .unwrap();
                }
                carapana_protocol::DaemonRequest::MoveQueuedMessage {
                    session_id,
                    message_id,
                    before_message_id,
                    expected_sequence,
                } => {
                    registry
                        .move_queued_message(
                            &session_id,
                            &message_id,
                            before_message_id.as_deref(),
                            expected_sequence,
                            13,
                        )
                        .unwrap();
                }
                _ => panic!("unexpected request"),
            }
            if mode != 0 {
                let payload = if mode == 1 {
                    carapana_protocol::DaemonResponse::Sessions {
                        sessions: Vec::new(),
                    }
                } else {
                    carapana_protocol::DaemonResponse::Error {
                        code: carapana_protocol::DaemonErrorCode::StorageUnavailable,
                    }
                };
                let response = carapana_protocol::Envelope::new(payload);
                let body = serde_json::to_vec(&response).unwrap();
                stream
                    .write_all(&(body.len() as u32).to_be_bytes())
                    .unwrap();
                stream.write_all(&body).unwrap();
            }
            drop(stream);
            listener
        });
        let sequence = initial.event_sequence.to_string();
        let output = if operation == "remove" {
            run_cli(
                &directory,
                &[
                    "queue-remove",
                    "session-1",
                    "first",
                    "--expected-sequence",
                    &sequence,
                ],
            )
        } else {
            run_cli(
                &directory,
                &[
                    "queue-move",
                    "session-1",
                    "second",
                    "--before",
                    "first",
                    "--expected-sequence",
                    &sequence,
                ],
            )
        };
        let listener = worker.join().unwrap();
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(error.contains("outcome may be uncertain"));
        assert!(error.contains("inspect session before retry"));
        listener.set_nonblocking(true).unwrap();
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
        let registry = SessionRegistry::open(&database).unwrap();
        let state = registry.get("session-1").unwrap();
        assert_eq!(state.event_sequence, initial.event_sequence + 1);
        assert_eq!(state.queued_messages[0].id, "second");
        assert_eq!(
            state.queued_messages.len(),
            if operation == "remove" { 1 } else { 2 }
        );
        assert!(state.active_message.is_none());
    }
}

#[test]
fn queue_item_cli_reads_large_queue_and_detects_conflict() {
    let directory = PrivateDir::new();
    let data_directory = user_data_directory(&directory);
    fs::create_dir_all(&data_directory).unwrap();
    fs::set_permissions(&data_directory, fs::Permissions::from_mode(0o700)).unwrap();
    let database = data_directory.join("sessions.sqlite3");
    let mut registry = SessionRegistry::open(&database).unwrap();
    registry.create("session-1", 10).unwrap();
    for index in 0..9 {
        registry
            .enqueue(
                "session-1",
                message(&format!("item-{index}"), &"x".repeat(8192)),
                11,
            )
            .unwrap();
    }
    drop(registry);
    fs::set_permissions(&database, fs::Permissions::from_mode(0o600)).unwrap();
    let (daemon, socket) = start_daemon(&directory);
    let mut daemon = DaemonGuard(daemon);
    wait_for_socket(&mut daemon, &socket);
    let timeline = run_cli(&directory, &["queue-timeline", "session-1"]);
    assert!(timeline.status.success());
    let metadata: serde_json::Value = serde_json::from_slice(&timeline.stdout).unwrap();
    assert_eq!(metadata["events"].as_array().unwrap().len(), 10);
    assert_eq!(metadata["next_sequence"], 10);
    assert_eq!(metadata["has_more"], false);
    let serialized = String::from_utf8(timeline.stdout).unwrap();
    assert!(!serialized.contains("item-0"));
    assert!(!serialized.contains("model-"));
    assert!(!serialized.contains(&"x".repeat(100)));
    let terminal = run_cli(
        &directory,
        &["queue-timeline", "session-1", "--after", "10"],
    );
    assert!(terminal.status.success());
    let terminal: serde_json::Value = serde_json::from_slice(&terminal.stdout).unwrap();
    assert_eq!(terminal["events"].as_array().unwrap().len(), 0);
    let invalid = run_cli(
        &directory,
        &["queue-timeline", "session-1", "--after", "11"],
    );
    assert!(!invalid.status.success());
    assert!(invalid.stdout.is_empty());
    let first = run_cli(
        &directory,
        &["queue-item", "session-1", "--max-bytes", "65536"],
    );
    assert!(first.status.success());
    let page: serde_json::Value = serde_json::from_slice(&first.stdout).unwrap();
    assert_eq!(page["item"]["id"], "item-0");
    assert_eq!(page["item"]["text"].as_str().unwrap().len(), 8192);
    assert_eq!(page["has_more"], true);
    let sequence = page["event_sequence"].as_i64().unwrap();
    for options in [&["--text"][..], &["--text", "--ipc-page"][..]] {
        let mut args = vec!["queue-identities", "session-1", "--limit", "2"];
        args.extend_from_slice(options);
        let result = run_cli(&directory, &args);
        assert!(result.status.success());
        let text = String::from_utf8(result.stdout).unwrap();
        assert!(text.contains("0\titem-0"));
        assert!(text.contains("1\titem-1"));
        assert!(text.contains("Next index: 2"));
        assert!(!text.contains("model-"));
        assert!(!text.contains(&"x".repeat(100)));
    }
    let mut start = 0;
    let mut collected = Vec::new();
    loop {
        let start_text = start.to_string();
        let sequence_text = sequence.to_string();
        let result = run_cli(
            &directory,
            &[
                "queue-identities",
                "session-1",
                "--index",
                &start_text,
                "--expected-sequence",
                &sequence_text,
                "--limit",
                "4",
            ],
        );
        assert!(result.status.success());
        let identities: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
        assert_eq!(identities["event_sequence"], sequence);
        assert_eq!(identities["index"], start);
        assert!(identities.get("text").is_none());
        assert!(identities.get("selection").is_none());
        for id in identities["message_ids"].as_array().unwrap() {
            collected.push(id.as_str().unwrap().to_string());
        }
        if !identities["has_more"].as_bool().unwrap() {
            assert!(identities.get("next_index").is_none());
            break;
        }
        start = identities["next_index"].as_u64().unwrap();
    }
    assert_eq!(
        collected,
        (0..9)
            .map(|index| format!("item-{index}"))
            .collect::<Vec<_>>()
    );
    let mut batch_start = 0;
    let mut batch_ids = Vec::new();
    loop {
        let start_text = batch_start.to_string();
        let sequence_text = sequence.to_string();
        let result = run_cli(
            &directory,
            &[
                "queue-identities",
                "session-1",
                "--index",
                &start_text,
                "--expected-sequence",
                &sequence_text,
                "--limit",
                "4",
                "--ipc-page",
            ],
        );
        assert!(result.status.success());
        let page: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
        assert_eq!(page["event_sequence"], sequence);
        for id in page["message_ids"].as_array().unwrap() {
            batch_ids.push(id.as_str().unwrap().to_string());
        }
        if !page["has_more"].as_bool().unwrap() {
            break;
        }
        batch_start = page["next_index"].as_u64().unwrap();
    }
    assert_eq!(batch_ids, collected);
    let identity = run_cli(
        &directory,
        &[
            "queue-identity",
            "session-1",
            "--index",
            "1",
            "--expected-sequence",
            &sequence.to_string(),
        ],
    );
    assert!(identity.status.success());
    let metadata: serde_json::Value = serde_json::from_slice(&identity.stdout).unwrap();
    assert_eq!(metadata["message_id"], "item-1");
    assert_eq!(metadata["index"], 1);
    assert_eq!(metadata["event_sequence"], sequence);
    assert_eq!(metadata["has_more"], true);
    assert!(metadata.get("text").is_none());
    assert!(metadata.get("selection").is_none());
    let terminal = run_cli(
        &directory,
        &[
            "queue-item",
            "session-1",
            "--index",
            "9",
            "--expected-sequence",
            &sequence.to_string(),
            "--max-bytes",
            "65536",
        ],
    );
    assert!(terminal.status.success());
    let end: serde_json::Value = serde_json::from_slice(&terminal.stdout).unwrap();
    assert_eq!(end["event_sequence"], sequence);
    assert_eq!(end["index"], 9);
    assert_eq!(end["has_more"], false);
    assert!(end.get("item").is_none());
    let sequence_text = sequence.to_string();
    for arguments in [
        vec!["--index", "9", "--max-bytes", "65536"],
        vec![
            "--index",
            "10",
            "--expected-sequence",
            sequence_text.as_str(),
            "--max-bytes",
            "65536",
        ],
    ] {
        let mut args = vec!["queue-item", "session-1"];
        args.extend(arguments);
        let invalid = run_cli(&directory, &args);
        assert!(!invalid.status.success());
        assert!(invalid.stdout.is_empty());
    }
    let mut registry = SessionRegistry::open(&database).unwrap();
    registry
        .enqueue("session-1", message("later", "new"), 12)
        .unwrap();
    let stale_identity = run_cli(
        &directory,
        &[
            "queue-identity",
            "session-1",
            "--index",
            "1",
            "--expected-sequence",
            &sequence.to_string(),
        ],
    );
    assert!(!stale_identity.status.success());
    assert!(stale_identity.stdout.is_empty());
    let stale_terminal = run_cli(
        &directory,
        &[
            "queue-item",
            "session-1",
            "--index",
            "9",
            "--expected-sequence",
            &sequence.to_string(),
            "--max-bytes",
            "65536",
        ],
    );
    assert!(!stale_terminal.status.success());
    assert!(stale_terminal.stdout.is_empty());
    let conflict = run_cli(
        &directory,
        &[
            "queue-item",
            "session-1",
            "--index",
            "1",
            "--expected-sequence",
            &sequence.to_string(),
            "--max-bytes",
            "65536",
        ],
    );
    assert!(!conflict.status.success());
    assert!(conflict.stdout.is_empty());
    assert!(String::from_utf8_lossy(&conflict.stderr).contains("Conflict"));
    assert_eq!(registry.get("session-1").unwrap().queued_messages.len(), 10);
}

#[test]
fn queue_identity_cli_starts_without_sequence_for_oversized_first_item() {
    let directory = PrivateDir::new();
    let data_directory = user_data_directory(&directory);
    fs::create_dir_all(&data_directory).unwrap();
    fs::set_permissions(&data_directory, fs::Permissions::from_mode(0o700)).unwrap();
    let database = data_directory.join("sessions.sqlite3");
    let mut registry = SessionRegistry::open(&database).unwrap();
    registry.create("session-1", 10).unwrap();
    registry
        .enqueue("session-1", message("first", "original"), 11)
        .unwrap();
    drop(registry);
    let status = Command::new("python3").arg("-c").arg("import sqlite3,sys\nc=sqlite3.connect(sys.argv[1])\nt='x'*(1024*1024+1)\nc.execute(\"UPDATE session_events SET payload_json=json_set(payload_json, '$.message.text', ?) WHERE session_id='session-1' AND event_type='message_queued'\", (t,))\nc.execute(\"UPDATE session_snapshots SET state_json=json_set(state_json, '$.queued_messages[0].text', ?) WHERE session_id='session-1'\", (t,))\nc.commit()").arg(&database).status().unwrap();
    assert!(status.success());
    fs::set_permissions(&database, fs::Permissions::from_mode(0o600)).unwrap();
    let (daemon, socket) = start_daemon(&directory);
    let mut daemon = DaemonGuard(daemon);
    wait_for_socket(&mut daemon, &socket);
    let result = run_cli(&directory, &["queue-identity", "session-1", "--index", "0"]);
    assert!(result.status.success());
    let identity: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(identity["message_id"], "first");
    assert_eq!(identity["event_sequence"], 2);
    assert!(identity.get("text").is_none());
    assert!(identity.get("selection").is_none());
    let invalid = run_cli(&directory, &["queue-identity", "session-1", "--index", "1"]);
    assert!(!invalid.status.success());
    assert!(invalid.stdout.is_empty());
    let registry = SessionRegistry::open(&database).unwrap();
    assert_eq!(
        registry.get("session-1").unwrap().queued_messages[0]
            .text
            .len(),
        1024 * 1024 + 1
    );
}

#[test]
fn queue_identities_cli_does_not_emit_partial_page_on_conflict() {
    use carapana_protocol::{DaemonRequest, DaemonResponse, Envelope, QueueItemIdentityResult};
    use std::os::unix::net::UnixListener;
    let directory = PrivateDir::new();
    let data_directory = user_data_directory(&directory);
    fs::create_dir_all(&data_directory).unwrap();
    fs::set_permissions(&data_directory, fs::Permissions::from_mode(0o700)).unwrap();
    let listener = UnixListener::bind(data_directory.join("daemon.sock")).unwrap();
    let worker = thread::spawn(move || {
        for turn in 0..2 {
            let (mut stream, _) = listener.accept().unwrap();
            let mut header = [0; 4];
            stream.read_exact(&mut header).unwrap();
            let mut bytes = vec![0; u32::from_be_bytes(header) as usize];
            stream.read_exact(&mut bytes).unwrap();
            let request: Envelope<DaemonRequest> = serde_json::from_slice(&bytes).unwrap();
            let result = if turn == 0 {
                assert!(matches!(
                    request.payload,
                    DaemonRequest::QueueHeadIdentity { .. }
                ));
                QueueItemIdentityResult::Found {
                    event_sequence: 10,
                    index: 0,
                    message_id: "first".into(),
                    has_more: true,
                }
            } else {
                assert!(matches!(
                    request.payload,
                    DaemonRequest::QueueItemIdentity {
                        index: 1,
                        expected_sequence: 10,
                        ..
                    }
                ));
                QueueItemIdentityResult::Conflict
            };
            let encoded =
                serde_json::to_vec(&Envelope::new(DaemonResponse::QueueItemIdentity { result }))
                    .unwrap();
            stream
                .write_all(&(encoded.len() as u32).to_be_bytes())
                .unwrap();
            stream.write_all(&encoded).unwrap();
        }
    });
    let result = run_cli(
        &directory,
        &["queue-identities", "session-1", "--limit", "4"],
    );
    worker.join().unwrap();
    assert!(!result.status.success());
    assert!(result.stdout.is_empty());
}

#[test]
fn queue_identity_cli_initial_request_contains_no_fragment_request() {
    use carapana_protocol::{DaemonRequest, DaemonResponse, Envelope, QueueItemIdentityResult};
    use std::os::unix::net::UnixListener;
    let directory = PrivateDir::new();
    let data_directory = user_data_directory(&directory);
    fs::create_dir_all(&data_directory).unwrap();
    fs::set_permissions(&data_directory, fs::Permissions::from_mode(0o700)).unwrap();
    let listener = UnixListener::bind(data_directory.join("daemon.sock")).unwrap();
    let worker = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut header = [0; 4];
        stream.read_exact(&mut header).unwrap();
        let mut request = vec![0; u32::from_be_bytes(header) as usize];
        stream.read_exact(&mut request).unwrap();
        let decoded: Envelope<DaemonRequest> = serde_json::from_slice(&request).unwrap();
        assert!(matches!(
            decoded.payload,
            DaemonRequest::QueueHeadIdentity { .. }
        ));
        let response = DaemonResponse::QueueItemIdentity {
            result: QueueItemIdentityResult::Conflict,
        };
        let bytes = serde_json::to_vec(&Envelope::new(response)).unwrap();
        stream
            .write_all(&(bytes.len() as u32).to_be_bytes())
            .unwrap();
        stream.write_all(&bytes).unwrap();
    });
    let result = run_cli(&directory, &["queue-identity", "session-1", "--index", "0"]);
    worker.join().unwrap();
    assert!(!result.status.success());
    assert!(result.stdout.is_empty());
}

#[test]
fn queue_identities_ipc_page_rejects_incompatible_response_without_fallback() {
    use carapana_protocol::{DaemonRequest, DaemonResponse, Envelope, QueueIdentitiesPageResult};
    use std::os::unix::net::UnixListener;
    let directory = PrivateDir::new();
    let data_directory = user_data_directory(&directory);
    fs::create_dir_all(&data_directory).unwrap();
    fs::set_permissions(&data_directory, fs::Permissions::from_mode(0o700)).unwrap();
    let listener = UnixListener::bind(data_directory.join("daemon.sock")).unwrap();
    let worker = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut header = [0; 4];
        stream.read_exact(&mut header).unwrap();
        let mut bytes = vec![0; u32::from_be_bytes(header) as usize];
        stream.read_exact(&mut bytes).unwrap();
        let request: Envelope<DaemonRequest> = serde_json::from_slice(&bytes).unwrap();
        assert!(matches!(
            request.payload,
            DaemonRequest::QueueIdentitiesPage { .. }
        ));
        let response = Envelope::new(DaemonResponse::QueueIdentitiesPage {
            result: QueueIdentitiesPageResult::Page {
                event_sequence: 10,
                index: 0,
                message_ids: vec![],
                has_more: true,
            },
        });
        let encoded = serde_json::to_vec(&response).unwrap();
        stream
            .write_all(&(encoded.len() as u32).to_be_bytes())
            .unwrap();
        stream.write_all(&encoded).unwrap();
    });
    let result = run_cli(
        &directory,
        &[
            "queue-identities",
            "session-1",
            "--limit",
            "4",
            "--ipc-page",
        ],
    );
    worker.join().unwrap();
    assert!(!result.status.success());
    assert!(result.stdout.is_empty());
}

#[test]
fn pause_reason_rejects_invalid_sequence_and_success_from_peer() {
    use carapana_protocol::{DaemonRequest, DaemonResponse, Envelope, Outcome};
    use std::os::unix::net::UnixListener;
    for (sequence, reason) in [(0, None), (-1, None), (1, Some(Outcome::Success))] {
        let directory = PrivateDir::new();
        let data_directory = user_data_directory(&directory);
        fs::create_dir_all(&data_directory).unwrap();
        fs::set_permissions(&data_directory, fs::Permissions::from_mode(0o700)).unwrap();
        let listener = UnixListener::bind(data_directory.join("daemon.sock")).unwrap();
        let worker = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut header = [0; 4];
            stream.read_exact(&mut header).unwrap();
            let mut bytes = vec![0; u32::from_be_bytes(header) as usize];
            stream.read_exact(&mut bytes).unwrap();
            let request: Envelope<DaemonRequest> = serde_json::from_slice(&bytes).unwrap();
            assert!(matches!(
                request.payload,
                DaemonRequest::InspectPauseReason { .. }
            ));
            let response = Envelope::new(DaemonResponse::PauseReason {
                event_sequence: sequence,
                reason,
            });
            let bytes = serde_json::to_vec(&response).unwrap();
            stream
                .write_all(&(bytes.len() as u32).to_be_bytes())
                .unwrap();
            stream.write_all(&bytes).unwrap();
        });
        let result = run_cli(&directory, &["pause-reason", "session-1"]);
        worker.join().unwrap();
        assert!(!result.status.success());
        assert!(result.stdout.is_empty());
    }
}

#[test]
fn queue_timeline_paginates_without_attachment_or_event_payloads() {
    let directory = PrivateDir::new();
    let data_directory = user_data_directory(&directory);
    fs::create_dir_all(&data_directory).unwrap();
    fs::set_permissions(&data_directory, fs::Permissions::from_mode(0o700)).unwrap();
    let database = data_directory.join("sessions.sqlite3");
    let mut registry = SessionRegistry::open(&database).unwrap();
    registry.create("session-1", 10).unwrap();
    for index in 0..20 {
        registry
            .enqueue(
                "session-1",
                message(&format!("private-{index}"), &"x".repeat(8192)),
                11,
            )
            .unwrap();
    }
    drop(registry);
    fs::set_permissions(&database, fs::Permissions::from_mode(0o600)).unwrap();
    let (daemon, socket) = start_daemon(&directory);
    let mut daemon = DaemonGuard(daemon);
    wait_for_socket(&mut daemon, &socket);
    let first = run_cli(&directory, &["queue-timeline", "session-1"]);
    assert!(first.status.success());
    let first: serde_json::Value = serde_json::from_slice(&first.stdout).unwrap();
    assert_eq!(first["events"].as_array().unwrap().len(), 16);
    assert_eq!(first["next_sequence"], 16);
    assert_eq!(first["has_more"], true);
    let filtered = run_cli(
        &directory,
        &["queue-timeline", "session-1", "--event-type", "paused"],
    );
    assert!(filtered.status.success());
    let filtered: serde_json::Value = serde_json::from_slice(&filtered.stdout).unwrap();
    assert!(filtered["events"].as_array().unwrap().is_empty());
    assert_eq!(filtered["next_sequence"], 16);
    assert_eq!(filtered["has_more"], true);
    let selected = run_cli(
        &directory,
        &[
            "queue-timeline",
            "session-1",
            "--event-type",
            "created",
            "--text",
        ],
    );
    assert!(selected.status.success());
    let selected = String::from_utf8(selected.stdout).unwrap();
    assert!(selected.contains("1\t10\tcreated"));
    assert!(!selected.contains("message_queued"));
    assert!(selected.contains("Next sequence: 16 · More: true"));
    let invalid = run_cli(
        &directory,
        &["queue-timeline", "session-1", "--event-type", "unknown"],
    );
    assert!(!invalid.status.success());
    assert!(invalid.stdout.is_empty());
    let human = run_cli(&directory, &["queue-timeline", "session-1", "--text"]);
    assert!(human.status.success());
    let human = String::from_utf8(human.stdout).unwrap();
    assert!(human.contains("1\t10\tcreated"));
    assert!(human.contains("16\t11\tmessage_queued"));
    assert!(human.contains("Next sequence: 16 · More: true"));
    assert!(!human.contains("private-"));
    assert!(!human.contains(&"x".repeat(100)));
    let second = run_cli(
        &directory,
        &["queue-timeline", "session-1", "--after", "16"],
    );
    assert!(second.status.success());
    assert!(
        !second
            .stdout
            .windows(b"private-".len())
            .any(|window| window == b"private-")
    );
    let second: serde_json::Value = serde_json::from_slice(&second.stdout).unwrap();
    assert_eq!(second["events"].as_array().unwrap().len(), 5);
    assert_eq!(second["events"][0]["sequence"], 17);
    assert_eq!(second["next_sequence"], 21);
    assert_eq!(second["has_more"], false);
    let empty = run_cli(
        &directory,
        &["queue-timeline", "session-1", "--after", "21", "--text"],
    );
    assert!(empty.status.success());
    let empty = String::from_utf8(empty.stdout).unwrap();
    assert!(empty.contains("Next sequence: 21 · More: false"));
    assert!(!empty.contains("message_queued"));
    let sessions = run_cli(&directory, &["sessions", "--json"]);
    assert!(sessions.status.success());
    let sessions: serde_json::Value = serde_json::from_slice(&sessions.stdout).unwrap();
    assert_eq!(sessions[0]["attached_clients"], 0);
}

#[test]
fn queue_timeline_rejects_invalid_peer_without_output() {
    use carapana_protocol::{
        DaemonRequest, DaemonResponse, Envelope, QueueTimelineBatch, QueueTimelineEntry,
    };
    use std::os::unix::net::UnixListener;

    for case in 0..3 {
        let directory = PrivateDir::new();
        let data_directory = user_data_directory(&directory);
        fs::create_dir_all(&data_directory).unwrap();
        fs::set_permissions(&data_directory, fs::Permissions::from_mode(0o700)).unwrap();
        let listener = UnixListener::bind(data_directory.join("daemon.sock")).unwrap();
        let worker = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut header = [0; 4];
            stream.read_exact(&mut header).unwrap();
            let mut request = vec![0; u32::from_be_bytes(header) as usize];
            stream.read_exact(&mut request).unwrap();
            let decoded: Envelope<DaemonRequest> = serde_json::from_slice(&request).unwrap();
            assert!(matches!(
                decoded.payload,
                DaemonRequest::QueueTimeline {
                    after_sequence: 0,
                    ..
                }
            ));
            let response = DaemonResponse::QueueTimeline {
                batch: QueueTimelineBatch {
                    events: vec![QueueTimelineEntry {
                        sequence: if case == 0 { 2 } else { 1 },
                        occurred_at_ms: 10,
                        event_type: if case == 1 {
                            "untrusted".into()
                        } else {
                            "created".into()
                        },
                    }],
                    next_sequence: if case == 2 { 2 } else { 1 },
                    has_more: false,
                },
            };
            let bytes = serde_json::to_vec(&Envelope::new(response)).unwrap();
            stream
                .write_all(&(bytes.len() as u32).to_be_bytes())
                .unwrap();
            stream.write_all(&bytes).unwrap();
        });
        let result = run_cli(&directory, &["queue-timeline", "session-1"]);
        worker.join().unwrap();
        assert!(!result.status.success());
        assert!(result.stdout.is_empty());
    }
}

#[test]
fn queue_identities_ipc_page_reports_conflict_and_legacy_peer_without_output() {
    use carapana_protocol::{
        DaemonRequest, DaemonResponse, Envelope, QueueIdentitiesPageResult, QueueItemIdentityResult,
    };
    use std::os::unix::net::UnixListener;

    for case in 0..3 {
        let directory = PrivateDir::new();
        let data_directory = user_data_directory(&directory);
        fs::create_dir_all(&data_directory).unwrap();
        fs::set_permissions(&data_directory, fs::Permissions::from_mode(0o700)).unwrap();
        let listener = UnixListener::bind(data_directory.join("daemon.sock")).unwrap();
        let worker = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut header = [0; 4];
            stream.read_exact(&mut header).unwrap();
            let mut bytes = vec![0; u32::from_be_bytes(header) as usize];
            stream.read_exact(&mut bytes).unwrap();
            let request: Envelope<DaemonRequest> = serde_json::from_slice(&bytes).unwrap();
            assert!(matches!(
                request.payload,
                DaemonRequest::QueueIdentitiesPage {
                    index: 1,
                    expected_sequence: Some(10),
                    ..
                }
            ));
            let payload = match case {
                0 => DaemonResponse::QueueIdentitiesPage {
                    result: QueueIdentitiesPageResult::Conflict,
                },
                1 => DaemonResponse::QueueIdentitiesPage {
                    result: QueueIdentitiesPageResult::IdentityTooLarge,
                },
                _ => DaemonResponse::QueueItemIdentity {
                    result: QueueItemIdentityResult::InvalidCursor,
                },
            };
            let encoded = serde_json::to_vec(&Envelope::new(payload)).unwrap();
            stream
                .write_all(&(encoded.len() as u32).to_be_bytes())
                .unwrap();
            stream.write_all(&encoded).unwrap();
        });
        let result = run_cli(
            &directory,
            &[
                "queue-identities",
                "session-1",
                "--index",
                "1",
                "--expected-sequence",
                "10",
                "--limit",
                "4",
                "--ipc-page",
            ],
        );
        worker.join().unwrap();
        assert!(!result.status.success());
        assert!(result.stdout.is_empty());
        let stderr = String::from_utf8_lossy(&result.stderr);
        let expected = match case {
            0 => "Conflict",
            1 => "IdentityTooLarge",
            _ => "InvalidPage",
        };
        assert!(stderr.contains(expected));
        let guidance = match case {
            0 => "restart inspection at index zero",
            1 => "stored data was not changed",
            _ => "no automatic fallback was attempted",
        };
        assert!(stderr.contains(guidance));
    }
}

#[test]
fn queue_identity_cli_rejects_incompatible_peer_response() {
    use carapana_protocol::{DaemonResponse, Envelope, QueueItemIdentityResult};
    use std::os::unix::net::UnixListener;
    for case in 0..4 {
        let directory = PrivateDir::new();
        let data_directory = user_data_directory(&directory);
        fs::create_dir_all(&data_directory).unwrap();
        fs::set_permissions(&data_directory, fs::Permissions::from_mode(0o700)).unwrap();
        let listener = UnixListener::bind(data_directory.join("daemon.sock")).unwrap();
        let worker = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut header = [0; 4];
            stream.read_exact(&mut header).unwrap();
            let mut request = vec![0; u32::from_be_bytes(header) as usize];
            stream.read_exact(&mut request).unwrap();
            let result = if case == 3 {
                QueueItemIdentityResult::Empty { event_sequence: 10 }
            } else {
                QueueItemIdentityResult::Found {
                    event_sequence: if case == 0 { 11 } else { 10 },
                    index: if case == 1 { 2 } else { 1 },
                    message_id: if case == 2 { " ".into() } else { "item".into() },
                    has_more: false,
                }
            };
            let response = Envelope::new(DaemonResponse::QueueItemIdentity { result });
            let encoded = serde_json::to_vec(&response).unwrap();
            stream
                .write_all(&(encoded.len() as u32).to_be_bytes())
                .unwrap();
            stream.write_all(&encoded).unwrap();
        });
        let result = run_cli(
            &directory,
            &[
                "queue-identity",
                "session-1",
                "--index",
                "1",
                "--expected-sequence",
                "10",
            ],
        );
        worker.join().unwrap();
        assert!(!result.status.success());
        assert!(result.stdout.is_empty());
    }
}

#[test]
fn queue_item_cli_reports_versioned_empty_queue() {
    let directory = PrivateDir::new();
    let data_directory = user_data_directory(&directory);
    fs::create_dir_all(&data_directory).unwrap();
    fs::set_permissions(&data_directory, fs::Permissions::from_mode(0o700)).unwrap();
    let database = data_directory.join("sessions.sqlite3");
    let mut registry = SessionRegistry::open(&database).unwrap();
    registry.create("session-1", 10).unwrap();
    drop(registry);
    fs::set_permissions(&database, fs::Permissions::from_mode(0o600)).unwrap();
    let (daemon, socket) = start_daemon(&directory);
    let mut daemon = DaemonGuard(daemon);
    wait_for_socket(&mut daemon, &socket);
    let result = run_cli(
        &directory,
        &["queue-item", "session-1", "--max-bytes", "65536"],
    );
    assert!(result.status.success());
    let page: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(page["event_sequence"], 1);
    assert_eq!(page["index"], 0);
    assert_eq!(page["has_more"], false);
    assert!(page.get("item").is_none());
    let identity = run_cli(&directory, &["queue-identity", "session-1", "--index", "0"]);
    assert!(identity.status.success());
    let empty: serde_json::Value = serde_json::from_slice(&identity.stdout).unwrap();
    assert_eq!(empty["event_sequence"], 1);
    assert_eq!(empty["index"], 0);
    assert_eq!(empty["has_more"], false);
    assert!(empty.get("message_id").is_none());
    let identities = run_cli(
        &directory,
        &["queue-identities", "session-1", "--limit", "4"],
    );
    assert!(identities.status.success());
    let identities: serde_json::Value = serde_json::from_slice(&identities.stdout).unwrap();
    assert_eq!(identities["event_sequence"], 1);
    assert_eq!(identities["message_ids"].as_array().unwrap().len(), 0);
    assert_eq!(identities["has_more"], false);
    assert!(identities.get("next_index").is_none());
    let invalid_limit = run_cli(
        &directory,
        &["queue-identities", "session-1", "--limit", "65"],
    );
    assert!(!invalid_limit.status.success());
    assert!(invalid_limit.stdout.is_empty());
    let continuation = run_cli(
        &directory,
        &[
            "queue-identity",
            "session-1",
            "--index",
            "0",
            "--expected-sequence",
            "1",
        ],
    );
    assert!(!continuation.status.success());
    assert!(continuation.stdout.is_empty());
    let stale = run_cli(
        &directory,
        &[
            "queue-item",
            "session-1",
            "--expected-sequence",
            "2",
            "--max-bytes",
            "65536",
        ],
    );
    assert!(!stale.status.success());
    assert!(stale.stdout.is_empty());
    let registry = SessionRegistry::open(&database).unwrap();
    let state = registry.get("session-1").unwrap();
    assert_eq!(state.event_sequence, 1);
    assert!(state.queued_messages.is_empty());
}

#[test]
fn queue_item_cli_rejects_inconsistent_empty_page() {
    use carapana_protocol::{
        DaemonResponse, Envelope, QueueItemFragmentResult, QueueItemPageResult,
    };
    use std::os::unix::net::UnixListener;
    let directory = PrivateDir::new();
    let data_directory = user_data_directory(&directory);
    fs::create_dir_all(&data_directory).unwrap();
    fs::set_permissions(&data_directory, fs::Permissions::from_mode(0o700)).unwrap();
    let listener = UnixListener::bind(data_directory.join("daemon.sock")).unwrap();
    let worker = thread::spawn(move || {
        for payload in [
            DaemonResponse::QueueItemFragment {
                result: QueueItemFragmentResult::NotQueued,
            },
            DaemonResponse::QueueItemPage {
                result: QueueItemPageResult::Page {
                    event_sequence: 1,
                    index: 0,
                    item: None,
                    has_more: true,
                },
            },
        ] {
            let (mut stream, _) = listener.accept().unwrap();
            let mut header = [0; 4];
            stream.read_exact(&mut header).unwrap();
            let mut request = vec![0; u32::from_be_bytes(header) as usize];
            stream.read_exact(&mut request).unwrap();
            let response = serde_json::to_vec(&Envelope::new(payload)).unwrap();
            stream
                .write_all(&(response.len() as u32).to_be_bytes())
                .unwrap();
            stream.write_all(&response).unwrap();
        }
    });
    let result = run_cli(
        &directory,
        &["queue-item", "session-1", "--max-bytes", "65536"],
    );
    worker.join().unwrap();
    assert!(!result.status.success());
    assert!(result.stdout.is_empty());
    assert!(String::from_utf8_lossy(&result.stderr).contains("incompatible"));
}

#[test]
fn queue_commands_reject_success_with_invalid_sequence() {
    use std::os::unix::net::UnixListener;
    for operation in ["edit", "move", "remove"] {
        for returned in [3, 5, i64::MAX] {
            let directory = PrivateDir::new();
            let data_directory = user_data_directory(&directory);
            fs::create_dir_all(&data_directory).unwrap();
            fs::set_permissions(&data_directory, fs::Permissions::from_mode(0o700)).unwrap();
            let draft_path = directory.0.join("draft.json");
            let draft = br#"{"text":"synthetic private draft","selection":{"profile":"ask","work":"plan","autonomy":"ask","provider":"mock","model":"mock-model","variant":"default"}}"#;
            fs::write(&draft_path, draft).unwrap();
            fs::set_permissions(&draft_path, fs::Permissions::from_mode(0o600)).unwrap();
            let listener = UnixListener::bind(data_directory.join("daemon.sock")).unwrap();
            let worker = thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                answer_operator_step(&mut stream);
                let mut header = [0; 4];
                stream.read_exact(&mut header).unwrap();
                let mut body = vec![0; u32::from_be_bytes(header) as usize];
                stream.read_exact(&mut body).unwrap();
                let request: carapana_protocol::Envelope<carapana_protocol::DaemonRequest> =
                    serde_json::from_slice(&body).unwrap();
                let payload = match (operation, request.payload) {
                    ("edit", carapana_protocol::DaemonRequest::EditQueuedMessage { .. }) => {
                        carapana_protocol::DaemonResponse::QueueEdit {
                            result: carapana_protocol::QueueEditResult::Edited {
                                event_sequence: returned,
                            },
                        }
                    }
                    ("move", carapana_protocol::DaemonRequest::MoveQueuedMessage { .. }) => {
                        carapana_protocol::DaemonResponse::QueueMove {
                            result: carapana_protocol::QueueMoveResult::Moved {
                                event_sequence: returned,
                            },
                        }
                    }
                    ("remove", carapana_protocol::DaemonRequest::RemoveQueuedMessage { .. }) => {
                        carapana_protocol::DaemonResponse::QueueRemoval {
                            result: carapana_protocol::QueueRemovalResult::Removed {
                                event_sequence: returned,
                            },
                        }
                    }
                    _ => panic!("unexpected request"),
                };
                let frame = serde_json::to_vec(&carapana_protocol::Envelope::new(payload)).unwrap();
                stream
                    .write_all(&(frame.len() as u32).to_be_bytes())
                    .unwrap();
                stream.write_all(&frame).unwrap();
                drop(stream);
                listener
            });
            let output = match operation {
                "edit" => run_cli(
                    &directory,
                    &[
                        "queue-edit",
                        "session-1",
                        "first",
                        "--expected-sequence",
                        "3",
                        "--draft-file",
                        draft_path.to_str().unwrap(),
                    ],
                ),
                "move" => run_cli(
                    &directory,
                    &[
                        "queue-move",
                        "session-1",
                        "second",
                        "--before",
                        "first",
                        "--expected-sequence",
                        "3",
                    ],
                ),
                _ => run_cli(
                    &directory,
                    &[
                        "queue-remove",
                        "session-1",
                        "first",
                        "--expected-sequence",
                        "3",
                    ],
                ),
            };
            let listener = worker.join().unwrap();
            assert!(!output.status.success(), "{operation} {returned}");
            assert!(output.stdout.is_empty());
            let error = String::from_utf8_lossy(&output.stderr);
            assert!(error.contains("outcome may be uncertain"));
            assert!(error.contains("inspect session before retry"));
            assert!(!error.contains("synthetic private draft"));
            assert_eq!(fs::read(&draft_path).unwrap(), draft);
            listener.set_nonblocking(true).unwrap();
            assert_eq!(
                listener.accept().unwrap_err().kind(),
                std::io::ErrorKind::WouldBlock
            );
        }
    }
}

#[test]
fn queue_edit_typed_error_after_commit_preserves_draft_and_reports_uncertainty() {
    use std::os::unix::net::UnixListener;

    let directory = PrivateDir::new();
    let data_directory = user_data_directory(&directory);
    fs::create_dir_all(&data_directory).unwrap();
    fs::set_permissions(&data_directory, fs::Permissions::from_mode(0o700)).unwrap();
    let database = data_directory.join("sessions.sqlite3");
    let mut registry = SessionRegistry::open(&database).unwrap();
    registry.create("session-1", 10).unwrap();
    let initial = registry
        .enqueue("session-1", message("m1", "original"), 11)
        .unwrap();
    drop(registry);
    let draft_path = directory.0.join("draft.json");
    let draft = br#"{"text":"synthetic private draft","selection":{"profile":"ask","work":"plan","autonomy":"ask","provider":"mock","model":"mock-model","variant":"default"}}"#;
    fs::write(&draft_path, draft).unwrap();
    fs::set_permissions(&draft_path, fs::Permissions::from_mode(0o600)).unwrap();
    let listener = UnixListener::bind(data_directory.join("daemon.sock")).unwrap();
    let db_path = database.clone();
    let worker = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        answer_operator_step(&mut stream);
        let mut header = [0; 4];
        stream.read_exact(&mut header).unwrap();
        let mut frame = vec![0; u32::from_be_bytes(header) as usize];
        stream.read_exact(&mut frame).unwrap();
        let request: carapana_protocol::Envelope<carapana_protocol::DaemonRequest> =
            serde_json::from_slice(&frame).unwrap();
        let carapana_protocol::DaemonRequest::EditQueuedMessage {
            session_id,
            message_id,
            text,
            selection,
            expected_sequence,
        } = request.payload
        else {
            panic!("unexpected request");
        };
        SessionRegistry::open(&db_path)
            .unwrap()
            .edit_queued_message(
                &session_id,
                &message_id,
                &text,
                &selection,
                expected_sequence,
                12,
            )
            .unwrap();
        let response = carapana_protocol::Envelope::new(carapana_protocol::DaemonResponse::Error {
            code: carapana_protocol::DaemonErrorCode::StorageUnavailable,
        });
        let body = serde_json::to_vec(&response).unwrap();
        stream
            .write_all(&(body.len() as u32).to_be_bytes())
            .unwrap();
        stream.write_all(&body).unwrap();
        drop(stream);
        listener
    });
    let sequence = initial.event_sequence.to_string();
    let output = run_cli(
        &directory,
        &[
            "queue-edit",
            "session-1",
            "m1",
            "--expected-sequence",
            &sequence,
            "--draft-file",
            draft_path.to_str().unwrap(),
        ],
    );
    let listener = worker.join().unwrap();
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(error.contains("outcome may be uncertain"));
    assert!(error.contains("inspect session before retry"));
    assert!(!error.contains("synthetic private draft"));
    assert_eq!(fs::read(&draft_path).unwrap(), draft);
    listener.set_nonblocking(true).unwrap();
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    let state = SessionRegistry::open(&database)
        .unwrap()
        .get("session-1")
        .unwrap();
    assert_eq!(state.event_sequence, initial.event_sequence + 1);
    assert_eq!(state.queued_messages[0].text, "synthetic private draft");
    assert!(state.active_message.is_none());
}

#[test]
fn queue_edit_retains_private_draft_after_message_starts() {
    let directory = PrivateDir::new();
    let data_directory = user_data_directory(&directory);
    fs::create_dir_all(&data_directory).unwrap();
    fs::set_permissions(&data_directory, fs::Permissions::from_mode(0o700)).unwrap();
    let database = data_directory.join("sessions.sqlite3");
    let mut registry = SessionRegistry::open(&database).unwrap();
    registry.create("session-1", 10).unwrap();
    let queued = registry
        .enqueue("session-1", message("m1", "original"), 11)
        .unwrap();
    drop(registry);
    fs::set_permissions(&database, fs::Permissions::from_mode(0o600)).unwrap();
    let draft_path = directory.0.join("draft.json");
    let draft = br#"{"text":"synthetic private draft","selection":{"profile":"ask","work":"plan","autonomy":"ask","provider":"mock","model":"mock-model","variant":"default"}}"#;
    fs::write(&draft_path, draft).unwrap();
    fs::set_permissions(&draft_path, fs::Permissions::from_mode(0o600)).unwrap();
    let (daemon, socket) = start_daemon(&directory);
    let mut daemon = DaemonGuard(daemon);
    wait_for_socket(&mut daemon, &socket);
    wait_for_daemon_ready(&directory, "session-1");
    let seq = queued.event_sequence.to_string();
    let path = draft_path.to_str().unwrap();
    let edited = run_cli(
        &directory,
        &[
            "queue-edit",
            "session-1",
            "m1",
            "--expected-sequence",
            &seq,
            "--draft-file",
            path,
        ],
    );
    assert!(
        edited.status.success(),
        "edit failed: {}",
        String::from_utf8_lossy(&edited.stderr)
    );
    assert_eq!(fs::read(&draft_path).unwrap(), draft);
    let late_draft = br#"{"text":"synthetic late private draft","selection":{"profile":"ask","work":"plan","autonomy":"ask","provider":"mock","model":"mock-model","variant":"default"}}"#;
    fs::write(&draft_path, late_draft).unwrap();
    let mut registry = SessionRegistry::open(&database).unwrap();
    let state = registry.get("session-1").unwrap();
    let started = registry
        .start_next("session-1", state.updated_at_ms)
        .unwrap()
        .unwrap();
    let started_seq = started.event_sequence.to_string();
    let late = run_cli(
        &directory,
        &[
            "queue-edit",
            "session-1",
            "m1",
            "--expected-sequence",
            &started_seq,
            "--draft-file",
            path,
        ],
    );
    assert!(!late.status.success());
    assert!(late.stdout.is_empty());
    assert!(!String::from_utf8_lossy(&late.stderr).contains("synthetic late private draft"));
    assert_eq!(fs::read(&draft_path).unwrap(), late_draft);
    assert_eq!(
        registry
            .get("session-1")
            .unwrap()
            .active_message
            .unwrap()
            .text,
        "synthetic private draft"
    );
    let (status, _) = stop_with_signal(&mut daemon, "-TERM");
    assert!(status.success());
}

#[test]
fn queue_history_pages_changes_without_message_content() {
    let directory = PrivateDir::new();
    let data_directory = user_data_directory(&directory);
    fs::create_dir_all(&data_directory).unwrap();
    fs::set_permissions(&data_directory, fs::Permissions::from_mode(0o700)).unwrap();
    let database = data_directory.join("sessions.sqlite3");
    let mut registry = SessionRegistry::open(&database).unwrap();
    registry.create("session-1", 10).unwrap();
    let mut state = registry
        .enqueue("session-1", message("m0", "synthetic hidden original"), 11)
        .unwrap();
    for index in 1..17 {
        state = registry
            .enqueue(
                "session-1",
                message(&format!("m{index}"), "synthetic queued content"),
                11,
            )
            .unwrap();
    }
    let selection = state.queued_messages[0].selection.clone();
    state = registry
        .edit_queued_message(
            "session-1",
            "m0",
            "synthetic hidden edit",
            &selection,
            state.event_sequence,
            12,
        )
        .unwrap();
    state = registry
        .move_queued_message("session-1", "m0", Some("m2"), state.event_sequence, 13)
        .unwrap();
    state = registry
        .move_queued_message("session-1", "m0", None, state.event_sequence, 13)
        .unwrap();
    registry
        .remove_queued_message("session-1", "m0", state.event_sequence, 14)
        .unwrap();
    registry.start_next("session-1", 15).unwrap();
    registry
        .complete("session-1", carapana_protocol::Outcome::Success, 16)
        .unwrap();
    let second_started = registry.start_next("session-1", 17).unwrap().unwrap();
    registry
        .complete(
            "session-1",
            carapana_protocol::Outcome::ValidationIncomplete,
            18,
        )
        .unwrap();
    registry
        .enqueue("session-1", message("later", "synthetic later content"), 19)
        .unwrap();
    registry.create("manual", 10).unwrap();
    registry
        .enqueue("manual", message("manual-message", "synthetic manual"), 11)
        .unwrap();
    registry.start_next("manual", 12).unwrap();
    registry.pause("manual", 13).unwrap();
    drop(registry);
    fs::set_permissions(&database, fs::Permissions::from_mode(0o600)).unwrap();
    let (daemon, socket) = start_daemon(&directory);
    let mut daemon = DaemonGuard(daemon);
    wait_for_socket(&mut daemon, &socket);
    wait_for_daemon_ready(&directory, "session-1");
    let first = run_cli(&directory, &["queue-history", "session-1", "--after", "0"]);
    assert!(
        first.status.success(),
        "history failed: {}",
        String::from_utf8_lossy(&first.stderr)
    );
    assert!(!String::from_utf8_lossy(&first.stdout).contains("synthetic"));
    let first: serde_json::Value = serde_json::from_slice(&first.stdout).unwrap();
    assert_eq!(first["events"][0]["type"], "message_queued");
    assert_eq!(first["events"][0]["message_id"], "m0");
    assert_eq!(first["has_more"], true);
    let enriched_first = run_cli(
        &directory,
        &[
            "queue-history",
            "session-1",
            "--after",
            "0",
            "--pause-outcomes",
        ],
    );
    assert!(enriched_first.status.success());
    let enriched_first: serde_json::Value = serde_json::from_slice(&enriched_first.stdout).unwrap();
    assert_eq!(enriched_first, first);
    let cursor = first["next_sequence"].as_i64().unwrap().to_string();
    let filtered = run_cli(
        &directory,
        &["queue-history", "session-1", "--message-id", "m0"],
    );
    assert!(filtered.status.success());
    let filtered: serde_json::Value = serde_json::from_slice(&filtered.stdout).unwrap();
    assert_eq!(filtered["next_sequence"], first["next_sequence"]);
    assert_eq!(filtered["has_more"], first["has_more"]);
    assert!(
        filtered["events"]
            .as_array()
            .unwrap()
            .iter()
            .all(|event| event["message_id"] == "m0")
    );
    assert_eq!(filtered["events"].as_array().unwrap().len(), 1);
    let no_match = run_cli(
        &directory,
        &[
            "queue-history",
            "session-1",
            "--message-id",
            "not-present",
            "--text",
        ],
    );
    assert!(no_match.status.success());
    let no_match = std::str::from_utf8(&no_match.stdout).unwrap();
    assert!(no_match.contains("No queue events on this page."));
    assert!(no_match.contains(&format!("Next sequence: {cursor} · More: true")));
    let enriched = run_cli(
        &directory,
        &[
            "queue-history",
            "session-1",
            "--message-id",
            "m0",
            "--pause-outcomes",
        ],
    );
    assert!(enriched.status.success());
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&enriched.stdout).unwrap(),
        filtered
    );
    let first_text = run_cli(&directory, &["queue-history", "session-1", "--text"]);
    assert!(first_text.status.success());
    let first_text = std::str::from_utf8(&first_text.stdout).unwrap();
    assert!(first_text.contains(&format!("Next sequence: {cursor} · More: true")));
    assert!(first_text.contains("2\t11\tmessage_queued\tmessage_id=m0"));
    let second = run_cli(
        &directory,
        &["queue-history", "session-1", "--after", &cursor],
    );
    assert!(second.status.success());
    assert!(!String::from_utf8_lossy(&second.stdout).contains("synthetic"));
    let second: serde_json::Value = serde_json::from_slice(&second.stdout).unwrap();
    let second_text = run_cli(
        &directory,
        &["queue-history", "session-1", "--after", &cursor, "--text"],
    );
    assert!(second_text.status.success());
    let second_text = std::str::from_utf8(&second_text.stdout).unwrap();
    assert!(second_text.contains("message_edited\tmessage_id=m0"));
    assert!(second_text.contains("message_moved\tmessage_id=m0\tbefore_message_id=m2"));
    assert!(second_text.contains("message_moved\tmessage_id=m0\tdestination=end"));
    assert!(second_text.contains("message_outcome\tmessage_id=m1\toutcome=success"));
    assert!(!second_text.contains("synthetic"));
    let filtered_second = run_cli(
        &directory,
        &[
            "queue-history",
            "session-1",
            "--after",
            &cursor,
            "--message-id",
            "m0",
            "--text",
        ],
    );
    assert!(filtered_second.status.success());
    let filtered_second = std::str::from_utf8(&filtered_second.stdout).unwrap();
    assert!(filtered_second.contains("message_edited\tmessage_id=m0"));
    assert!(filtered_second.contains("message_moved\tmessage_id=m0\tbefore_message_id=m2"));
    assert!(!filtered_second.contains("message_id=m1"));
    assert!(!filtered_second.contains("session_paused"));
    let events = second["events"].as_array().unwrap();
    assert!(
        events
            .iter()
            .any(|event| event["type"] == "message_edited" && event["message_id"] == "m0")
    );
    assert!(events.iter().any(|event| event["type"] == "message_moved"
        && event["message_id"] == "m0"
        && event["before_message_id"] == "m2"));
    assert!(events.iter().any(|event| event["type"] == "message_moved"
        && event["message_id"] == "m0"
        && event.get("before_message_id").is_none()));
    assert!(
        events
            .iter()
            .any(|event| event["type"] == "message_removed" && event["message_id"] == "m0")
    );
    assert!(
        events
            .iter()
            .any(|event| event["type"] == "message_started" && event["message_id"] == "m1")
    );
    assert!(events.iter().any(|event| event["type"] == "message_outcome"
        && event["message_id"] == "m1"
        && event["outcome"] == "success"));
    assert!(events.iter().any(|event| event["type"] == "session_paused"
        && event.get("message_id").is_none()
        && event.get("outcome").is_none()));
    assert!(
        !events
            .iter()
            .any(|event| event["type"] == "message_outcome" && event["message_id"] == "m2")
    );
    assert_eq!(second["has_more"], false);
    let pause_cursor = second_started.event_sequence.to_string();
    let enriched = run_cli(
        &directory,
        &[
            "queue-history",
            "session-1",
            "--after",
            &pause_cursor,
            "--pause-outcomes",
        ],
    );
    assert!(
        enriched.status.success(),
        "enriched history failed: {}",
        String::from_utf8_lossy(&enriched.stderr)
    );
    assert!(!String::from_utf8_lossy(&enriched.stdout).contains("synthetic"));
    let enriched: serde_json::Value = serde_json::from_slice(&enriched.stdout).unwrap();
    assert!(
        enriched["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|event| event["type"] == "message_paused_for_outcome"
                && event["message_id"] == "m2"
                && event["outcome"] == "validation_incomplete")
    );
    assert!(
        enriched["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|event| event["type"] == "message_queued" && event["message_id"] == "later")
    );
    let manual = run_cli(&directory, &["queue-history", "manual", "--pause-outcomes"]);
    assert!(manual.status.success());
    let manual: serde_json::Value = serde_json::from_slice(&manual.stdout).unwrap();
    assert!(
        manual["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|event| event["type"] == "session_paused"
                && event.get("message_id").is_none()
                && event.get("outcome").is_none())
    );
    let invalid = run_cli(
        &directory,
        &["queue-history", "session-1", "--after", "999999"],
    );
    assert!(!invalid.status.success());
    assert!(invalid.stdout.is_empty());
    let (status, _) = stop_with_signal(&mut daemon, "-TERM");
    assert!(status.success());
}

#[test]
fn show_json_escapes_bidi_controls_without_changing_decoded_content() {
    let directory = PrivateDir::new();
    let data_directory = user_data_directory(&directory);
    fs::create_dir_all(&data_directory).unwrap();
    fs::set_permissions(&data_directory, fs::Permissions::from_mode(0o700)).unwrap();
    let database = data_directory.join("sessions.sqlite3");
    let mut registry = SessionRegistry::open(&database).unwrap();
    registry.create("session-1", 10).unwrap();
    let text = "synthetic-\\u202e-\u{061c}\u{200e}\u{200f}\u{202a}\u{202b}\u{202c}\u{202d}\u{202e}\u{2066}\u{2067}\u{2068}\u{2069}-fim";
    registry
        .enqueue("session-1", message("queued", text), 11)
        .unwrap();
    drop(registry);
    fs::set_permissions(&database, fs::Permissions::from_mode(0o600)).unwrap();
    let (daemon, socket) = start_daemon(&directory);
    let mut daemon = DaemonGuard(daemon);
    wait_for_socket(&mut daemon, &socket);
    wait_for_daemon_ready(&directory, "session-1");
    let output = run_cli(&directory, &["show", "session-1", "--json"]);
    assert!(output.status.success());
    let raw = std::str::from_utf8(&output.stdout).unwrap();
    for control in [
        '\u{061c}', '\u{200e}', '\u{200f}', '\u{202a}', '\u{202b}', '\u{202c}', '\u{202d}',
        '\u{202e}', '\u{2066}', '\u{2067}', '\u{2068}', '\u{2069}',
    ] {
        assert!(!raw.contains(control));
    }
    assert!(raw.contains("\\u202e"));
    let json: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(json["snapshot"]["queued_messages"][0]["text"], text);
    let (status, _) = stop_with_signal(&mut daemon, "-TERM");
    assert!(status.success());
}

#[test]
fn show_text_lists_active_and_queued_ids_without_message_content() {
    let directory = PrivateDir::new();
    let data_directory = user_data_directory(&directory);
    fs::create_dir_all(&data_directory).unwrap();
    fs::set_permissions(&data_directory, fs::Permissions::from_mode(0o700)).unwrap();
    let database = data_directory.join("sessions.sqlite3");
    let mut registry = SessionRegistry::open(&database).unwrap();
    registry.create("session-1", 10).unwrap();
    registry
        .enqueue(
            "session-1",
            message("active", "synthetic hidden active"),
            11,
        )
        .unwrap();
    registry.start_next("session-1", 12).unwrap();
    registry
        .enqueue(
            "session-1",
            message("first\u{202e}id", "synthetic hidden first"),
            13,
        )
        .unwrap();
    registry
        .enqueue(
            "session-1",
            message("second", "synthetic hidden second"),
            14,
        )
        .unwrap();
    drop(registry);
    fs::set_permissions(&database, fs::Permissions::from_mode(0o600)).unwrap();
    let (daemon, socket) = start_daemon(&directory);
    let mut daemon = DaemonGuard(daemon);
    wait_for_socket(&mut daemon, &socket);
    wait_for_daemon_ready(&directory, "session-1");
    let output = run_cli(&directory, &["show", "session-1"]);
    assert!(output.status.success());
    let text = std::str::from_utf8(&output.stdout).unwrap();
    assert!(text.contains("Active message: active"));
    assert!(text.contains("1. first\\u{202e}id"));
    assert!(text.contains("2. second"));
    assert!(!text.contains('\u{202e}'));
    assert!(!text.contains("synthetic hidden"));
    assert!(!text.contains("mock-model"));
    let events = run_cli(&directory, &["show", "session-1", "--events-after", "0"]);
    assert!(events.status.success());
    let text = std::str::from_utf8(&events.stdout).unwrap();
    assert!(text.contains("MessageQueued: active"));
    assert!(text.contains("MessageQueued: first\\u{202e}id"));
    assert!(text.contains("MessageQueued: second"));
    assert!(!text.contains('\u{202e}'));
    assert!(!text.contains("synthetic hidden"));
    assert!(!text.contains("mock-model"));
    let (status, _) = stop_with_signal(&mut daemon, "-TERM");
    assert!(status.success());
}

#[test]
fn queue_history_json_escapes_directional_controls_in_ids() {
    let directory = PrivateDir::new();
    let data_directory = user_data_directory(&directory);
    fs::create_dir_all(&data_directory).unwrap();
    fs::set_permissions(&data_directory, fs::Permissions::from_mode(0o700)).unwrap();
    let database = data_directory.join("sessions.sqlite3");
    let mut registry = SessionRegistry::open(&database).unwrap();
    registry.create("session-1", 10).unwrap();
    let id = "synthetic-\u{202e}-identifier";
    registry
        .enqueue("session-1", message(id, "synthetic text"), 11)
        .unwrap();
    drop(registry);
    fs::set_permissions(&database, fs::Permissions::from_mode(0o600)).unwrap();
    let (daemon, socket) = start_daemon(&directory);
    let mut daemon = DaemonGuard(daemon);
    wait_for_socket(&mut daemon, &socket);
    wait_for_daemon_ready(&directory, "session-1");
    let initial = SessionRegistry::open(&database)
        .unwrap()
        .get("session-1")
        .unwrap();
    for args in [
        vec!["queue-history", "session-1"],
        vec!["queue-history", "session-1", "--pause-outcomes"],
    ] {
        let output = run_cli(&directory, &args);
        assert!(output.status.success());
        let raw = std::str::from_utf8(&output.stdout).unwrap();
        assert!(!raw.contains('\u{202e}'));
        let json: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(json["events"][0]["message_id"], id);
    }
    for args in [
        vec!["queue-history", "session-1", "--text"],
        vec!["queue-history", "session-1", "--pause-outcomes", "--text"],
    ] {
        let output = run_cli(&directory, &args);
        assert!(output.status.success());
        let text = std::str::from_utf8(&output.stdout).unwrap();
        assert!(text.contains("message_queued"));
        assert!(text.contains("synthetic-\\u{202e}-identifier"));
        assert!(text.contains("Next sequence:"));
        assert!(!text.contains('\u{202e}'));
        assert!(!text.contains("synthetic text"));
        assert!(!text.contains("mock-model"));
    }
    let empty = run_cli(
        &directory,
        &["queue-history", "session-1", "--after", "2", "--text"],
    );
    assert!(empty.status.success());
    assert!(
        std::str::from_utf8(&empty.stdout)
            .unwrap()
            .contains("No queue events on this page.")
    );
    assert_eq!(
        SessionRegistry::open(&database)
            .unwrap()
            .get("session-1")
            .unwrap(),
        initial
    );
    let (status, _) = stop_with_signal(&mut daemon, "-TERM");
    assert!(status.success());
}

#[test]
fn should_run_read_only_cli_against_daemon_and_shutdown_on_sigterm() {
    assert_cli_reads_and_stops_daemon("-TERM");
}

#[test]
fn should_run_read_only_cli_against_daemon_and_shutdown_on_sigint() {
    assert_cli_reads_and_stops_daemon("-INT");
}

#[test]
fn should_recover_only_interrupted_work_before_serving_real_cli_requests() {
    let directory = PrivateDir::new();
    seed_interrupted_and_paused_sessions(&directory);
    let (daemon, socket) = start_daemon(&directory);
    let mut daemon = DaemonGuard(daemon);
    wait_for_socket(&mut daemon, &socket);

    let sessions = run_cli(&directory, &["sessions", "--json"]);
    assert!(
        sessions.status.success(),
        "sessions failed: {}",
        String::from_utf8_lossy(&sessions.stderr)
    );
    let sessions: serde_json::Value = serde_json::from_slice(&sessions.stdout).unwrap();
    let recovered = sessions
        .as_array()
        .unwrap()
        .iter()
        .find(|session| session["session_id"] == "interrupted")
        .unwrap();
    assert_eq!(recovered["status"], "paused");
    assert_eq!(recovered["queued_count"], 1);
    assert!(recovered["has_active_message"].as_bool().unwrap());
    assert!(recovered["recovery_needs_revalidation"].as_bool().unwrap());
    assert!(recovered["active_work_uncertain"].as_bool().unwrap());
    assert_eq!(recovered["attached_clients"], 0);

    let normal = sessions
        .as_array()
        .unwrap()
        .iter()
        .find(|session| session["session_id"] == "already-paused")
        .unwrap();
    assert_eq!(normal["status"], "paused");
    assert_eq!(normal["queued_count"], 1);
    assert!(!normal["recovery_needs_revalidation"].as_bool().unwrap());
    assert!(!normal["active_work_uncertain"].as_bool().unwrap());

    for (session_id, expected) in [("interrupted", "true"), ("already-paused", "false")] {
        let output = run_cli(&directory, &["show", session_id]);
        assert!(output.status.success());
        let text = std::str::from_utf8(&output.stdout).unwrap();
        assert!(text.contains(&format!("Recovery needs revalidation: {expected}")));
    }

    let attention = run_cli(&directory, &["attention", "--json"]);
    assert!(attention.status.success());
    let attention: serde_json::Value = serde_json::from_slice(&attention.stdout).unwrap();
    assert_eq!(attention.as_array().unwrap().len(), 1);
    assert_eq!(attention[0]["session_id"], "interrupted");
    assert!(attention[0]["active_work_uncertain"].as_bool().unwrap());

    let detail = run_cli(
        &directory,
        &["show", "interrupted", "--events-after", "0", "--json"],
    );
    assert!(detail.status.success());
    let detail: serde_json::Value = serde_json::from_slice(&detail.stdout).unwrap();
    let snapshot = &detail["snapshot"];
    assert_eq!(snapshot["status"], "paused");
    assert_eq!(snapshot["active_message"]["id"], "active-message");
    assert_eq!(snapshot["active_message"]["text"], "do not repeat");
    assert_eq!(snapshot["queued_messages"][0]["id"], "queued-message");
    assert_eq!(snapshot["queued_messages"][0]["text"], "keep queued");
    assert_eq!(snapshot["attached_clients"], 1);
    assert!(snapshot["recovery_needs_revalidation"].as_bool().unwrap());
    let events = detail["events"]["events"].as_array().unwrap();
    assert_eq!(events.last().unwrap()["event"]["type"], "recovered_paused");
    assert_eq!(
        events.last().unwrap()["event"]["active_message_id"],
        "active-message"
    );
    assert_eq!(detail["events"]["has_more"], false);

    let invalid_event_query = run_cli(
        &directory,
        &["show", "interrupted", "--events-after", "999", "--json"],
    );
    assert!(!invalid_event_query.status.success());
    assert!(
        String::from_utf8_lossy(&invalid_event_query.stderr).contains("InvalidEventCursor"),
        "CLI did not surface the invalid cursor error: {}",
        String::from_utf8_lossy(&invalid_event_query.stderr)
    );

    let sessions_after_show = run_cli(&directory, &["sessions", "--json"]);
    assert!(sessions_after_show.status.success());
    let sessions_after_show: serde_json::Value =
        serde_json::from_slice(&sessions_after_show.stdout).unwrap();
    let recovered_after_show = sessions_after_show
        .as_array()
        .unwrap()
        .iter()
        .find(|session| session["session_id"] == "interrupted")
        .unwrap();
    assert_eq!(recovered_after_show["attached_clients"], 0);

    let valid_event_query = run_cli(
        &directory,
        &["show", "interrupted", "--events-after", "0", "--json"],
    );
    assert!(valid_event_query.status.success());
    let valid_event_query: serde_json::Value =
        serde_json::from_slice(&valid_event_query.stdout).unwrap();
    assert_eq!(
        valid_event_query["snapshot"]["event_sequence"],
        snapshot["event_sequence"]
    );
    assert_eq!(
        valid_event_query["events"]["events"]
            .as_array()
            .unwrap()
            .len(),
        events.len()
    );

    let (status, stderr) = stop_with_signal(&mut daemon, "-TERM");
    assert!(status.success(), "daemon did not stop cleanly: {stderr}");
    assert!(!socket.exists(), "daemon socket remained after shutdown");
}

#[test]
fn should_keep_recovered_work_paused_after_unchanged_cli_workspace_review() {
    let directory = PrivateDir::new();
    let data_directory = user_data_directory(&directory);
    fs::create_dir_all(&data_directory).unwrap();
    fs::set_permissions(&data_directory, fs::Permissions::from_mode(0o700)).unwrap();
    let database_path = data_directory.join("sessions.sqlite3");
    let workspace_path = directory.0.join("workspace");
    fs::create_dir(&workspace_path).unwrap();
    fs::write(workspace_path.join("source.txt"), b"before crash").unwrap();
    {
        let mut registry = SessionRegistry::open(&database_path).unwrap();
        registry
            .create_with_workspace(
                "recovery-review",
                WorkspaceMetadata::capture(&workspace_path).unwrap(),
                10,
            )
            .unwrap();
        registry
            .observe_workspace_file("recovery-review", "source.txt", 11)
            .unwrap();
        registry
            .enqueue(
                "recovery-review",
                message("active-work", "must remain paused"),
                12,
            )
            .unwrap();
        registry
            .enqueue(
                "recovery-review",
                message("queued-work", "must remain queued"),
                13,
            )
            .unwrap();
        registry.start_next("recovery-review", 14).unwrap();
    }
    fs::set_permissions(&database_path, fs::Permissions::from_mode(0o600)).unwrap();

    let (daemon, socket) = start_daemon(&directory);
    let mut daemon = DaemonGuard(daemon);
    wait_for_socket(&mut daemon, &socket);
    wait_for_daemon_ready(&directory, "recovery-review");

    let registry = SessionRegistry::open(&database_path).unwrap();
    let before_review = registry.get("recovery-review").unwrap();
    assert_eq!(before_review.status, StoredSessionStatus::Paused);
    assert!(before_review.recovery_needs_revalidation);
    assert!(before_review.active_work_uncertain);

    let review_output = run_cli(
        &directory,
        &["review-workspace", "recovery-review", "--json"],
    );
    assert!(
        review_output.status.success(),
        "workspace review failed: {}",
        String::from_utf8_lossy(&review_output.stderr)
    );
    let review_stdout =
        String::from_utf8(review_output.stdout).expect("review JSON must be valid UTF-8");
    let review: serde_json::Value = serde_json::from_str(&review_stdout).unwrap();
    assert_eq!(review.as_array().unwrap().len(), 1);
    assert_eq!(review[0]["path"], "source.txt");
    assert_eq!(review[0]["status"], "unchanged");
    assert_eq!(review[0].as_object().unwrap().len(), 2);
    assert!(!review_stdout.contains("before crash"));

    let repeated_review_output = run_cli(
        &directory,
        &["review-workspace", "recovery-review", "--json"],
    );
    assert!(
        repeated_review_output.status.success(),
        "repeated workspace review failed: {}",
        String::from_utf8_lossy(&repeated_review_output.stderr)
    );
    let repeated_review: serde_json::Value =
        serde_json::from_slice(&repeated_review_output.stdout).unwrap();
    assert_eq!(repeated_review, review);

    let inspected = run_cli(&directory, &["show", "recovery-review", "--json"]);
    assert!(inspected.status.success());
    let inspected: serde_json::Value = serde_json::from_slice(&inspected.stdout).unwrap();
    let snapshot = &inspected["snapshot"];
    assert_eq!(snapshot["status"], "paused");
    assert!(snapshot["recovery_needs_revalidation"].as_bool().unwrap());
    assert!(snapshot["active_work_uncertain"].as_bool().unwrap());
    assert_eq!(snapshot["active_message"]["id"], "active-work");
    assert_eq!(snapshot["queued_messages"][0]["id"], "queued-work");

    let after_review = registry.get("recovery-review").unwrap();
    assert_eq!(after_review.status, before_review.status);
    assert_eq!(
        after_review.recovery_needs_revalidation,
        before_review.recovery_needs_revalidation
    );
    assert_eq!(
        after_review.active_work_uncertain,
        before_review.active_work_uncertain
    );
    assert_eq!(after_review.active_message, before_review.active_message);
    assert_eq!(after_review.queued_messages, before_review.queued_messages);
    assert_eq!(after_review.event_sequence, before_review.event_sequence);
    let observation = after_review
        .workspace_files
        .iter()
        .find(|observation| observation.relative_path().as_path() == Path::new("source.txt"))
        .expect("the explicit stat-only workspace observation should remain persisted");
    assert_eq!(observation.content_sha256(), None);

    let (status, stderr) = stop_with_signal(&mut daemon, "-TERM");
    assert!(status.success(), "daemon did not stop cleanly: {stderr}");
    assert!(!socket.exists(), "daemon socket remained after shutdown");
}

#[test]
fn should_fail_workspace_review_without_workspace_without_changing_recovery_state() {
    let directory = PrivateDir::new();
    let data_directory = user_data_directory(&directory);
    fs::create_dir_all(&data_directory).unwrap();
    fs::set_permissions(&data_directory, fs::Permissions::from_mode(0o700)).unwrap();
    let database_path = data_directory.join("sessions.sqlite3");
    {
        let mut registry = SessionRegistry::open(&database_path).unwrap();
        registry.create("no-workspace-review", 10).unwrap();
        registry
            .enqueue(
                "no-workspace-review",
                message("active-work", "must remain paused"),
                11,
            )
            .unwrap();
        registry
            .enqueue(
                "no-workspace-review",
                message("queued-work", "must remain queued"),
                12,
            )
            .unwrap();
        registry.start_next("no-workspace-review", 13).unwrap();
    }
    fs::set_permissions(&database_path, fs::Permissions::from_mode(0o600)).unwrap();

    let (daemon, socket) = start_daemon(&directory);
    let mut daemon = DaemonGuard(daemon);
    wait_for_socket(&mut daemon, &socket);

    let mut registry = SessionRegistry::open(&database_path).unwrap();
    let before_review = registry.get("no-workspace-review").unwrap();
    assert_eq!(before_review.status, StoredSessionStatus::Paused);
    assert!(before_review.recovery_needs_revalidation);
    assert!(before_review.active_work_uncertain);
    assert!(before_review.workspace_files.is_empty());
    let (before_events, before_event_cursor, before_has_more) = registry
        .session_events_after("no-workspace-review", 0, 100)
        .unwrap();
    assert!(!before_has_more);
    assert_eq!(before_event_cursor, before_review.event_sequence);

    let review = run_cli(
        &directory,
        &["review-workspace", "no-workspace-review", "--json"],
    );
    assert!(!review.status.success());
    assert!(review.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&review.stderr);
    assert!(stderr.contains("WorkspaceReviewUnavailable"));
    assert!(!stderr.contains("WorkspaceNotConfigured"));
    assert!(!stderr.contains("workspace"));

    let resume = run_cli(
        &directory,
        &["resume-recovered", "no-workspace-review", "--confirm"],
    );
    assert!(!resume.status.success());
    assert!(resume.stdout.is_empty());
    let resume_stderr = String::from_utf8_lossy(&resume.stderr);
    assert!(resume_stderr.contains("WorkspaceReviewUnavailable"));
    assert!(!resume_stderr.contains("WorkspaceNotConfigured"));

    let inspected = run_cli(&directory, &["show", "no-workspace-review", "--json"]);
    assert!(inspected.status.success());
    let inspected: serde_json::Value = serde_json::from_slice(&inspected.stdout).unwrap();
    let snapshot = &inspected["snapshot"];
    assert_eq!(snapshot["status"], "paused");
    assert!(snapshot["recovery_needs_revalidation"].as_bool().unwrap());
    assert!(snapshot["active_work_uncertain"].as_bool().unwrap());
    assert_eq!(snapshot["active_message"]["id"], "active-work");
    assert_eq!(snapshot["queued_messages"][0]["id"], "queued-work");

    let after_review = registry.get("no-workspace-review").unwrap();
    assert_eq!(after_review.status, before_review.status);
    assert_eq!(
        after_review.recovery_needs_revalidation,
        before_review.recovery_needs_revalidation
    );
    assert_eq!(
        after_review.active_work_uncertain,
        before_review.active_work_uncertain
    );
    assert_eq!(after_review.active_message, before_review.active_message);
    assert_eq!(after_review.queued_messages, before_review.queued_messages);
    assert_eq!(after_review.workspace_files, before_review.workspace_files);
    assert_eq!(after_review.event_sequence, before_review.event_sequence);
    let (after_events, after_event_cursor, after_has_more) = registry
        .session_events_after("no-workspace-review", 0, 100)
        .unwrap();
    assert!(!after_has_more);
    assert_eq!(after_events, before_events);
    assert_eq!(after_event_cursor, before_event_cursor);

    let (status, stderr) = stop_with_signal(&mut daemon, "-TERM");
    assert!(status.success(), "daemon did not stop cleanly: {stderr}");
    assert!(!socket.exists(), "daemon socket remained after shutdown");
}

#[test]
fn should_require_explicit_path_acknowledgment_and_final_resume_confirmation_over_cli() {
    let directory = PrivateDir::new();
    let data_directory = user_data_directory(&directory);
    fs::create_dir_all(&data_directory).unwrap();
    fs::set_permissions(&data_directory, fs::Permissions::from_mode(0o700)).unwrap();
    let database_path = data_directory.join("sessions.sqlite3");
    let workspace_path = directory.0.join("workspace");
    fs::create_dir(&workspace_path).unwrap();
    fs::write(
        workspace_path.join("source.txt"),
        b"before interrupted work",
    )
    .unwrap();
    {
        let mut registry = SessionRegistry::open(&database_path).unwrap();
        registry
            .create_with_workspace(
                "confirmed-recovery",
                WorkspaceMetadata::capture(&workspace_path).unwrap(),
                10,
            )
            .unwrap();
        registry
            .observe_workspace_file_with_hash("confirmed-recovery", "source.txt", 11)
            .unwrap();
        registry
            .enqueue(
                "confirmed-recovery",
                message("active-work", "preserve interrupted work"),
                12,
            )
            .unwrap();
        registry
            .enqueue(
                "confirmed-recovery",
                message("queued-work", "preserve queued work"),
                13,
            )
            .unwrap();
        registry.start_next("confirmed-recovery", 14).unwrap();
    }
    fs::set_permissions(&database_path, fs::Permissions::from_mode(0o600)).unwrap();
    fs::write(
        workspace_path.join("source.txt"),
        b"operator reviewed new contents",
    )
    .unwrap();

    let (daemon, socket) = start_daemon(&directory);
    let mut daemon = DaemonGuard(daemon);
    wait_for_socket(&mut daemon, &socket);

    let preflight = run_cli(&directory, &["resume-recovered", "confirmed-recovery"]);
    assert!(
        preflight.status.success(),
        "resume preflight failed: {}",
        String::from_utf8_lossy(&preflight.stderr)
    );
    let preflight_stdout = String::from_utf8_lossy(&preflight.stdout);
    assert!(preflight_stdout.contains("\"source.txt\"\tchanged"));
    assert!(preflight_stdout.contains("Session remains paused"));
    let before_ack = run_cli(&directory, &["show", "confirmed-recovery", "--json"]);
    assert!(before_ack.status.success());
    let before_ack: serde_json::Value = serde_json::from_slice(&before_ack.stdout).unwrap();
    assert_eq!(before_ack["snapshot"]["status"], "paused");
    assert_eq!(before_ack["snapshot"]["event_sequence"], 6);

    let missing_confirmation = run_cli(
        &directory,
        &[
            "acknowledge-recovery-path",
            "confirmed-recovery",
            "source.txt",
        ],
    );
    assert!(!missing_confirmation.status.success());
    let still_before_ack = run_cli(&directory, &["show", "confirmed-recovery", "--json"]);
    let still_before_ack: serde_json::Value =
        serde_json::from_slice(&still_before_ack.stdout).unwrap();
    assert_eq!(still_before_ack["snapshot"]["event_sequence"], 6);

    let acknowledgment = run_cli(
        &directory,
        &[
            "acknowledge-recovery-path",
            "confirmed-recovery",
            "source.txt",
            "--confirm",
        ],
    );
    assert!(
        acknowledgment.status.success(),
        "path acknowledgment failed: {}",
        String::from_utf8_lossy(&acknowledgment.stderr)
    );
    assert!(String::from_utf8_lossy(&acknowledgment.stdout).contains("does not resume"));

    let post_ack_preflight = run_cli(&directory, &["resume-recovered", "confirmed-recovery"]);
    assert!(post_ack_preflight.status.success());
    assert!(String::from_utf8_lossy(&post_ack_preflight.stdout).contains("Session remains paused"));
    let before_resume = run_cli(&directory, &["show", "confirmed-recovery", "--json"]);
    let before_resume: serde_json::Value = serde_json::from_slice(&before_resume.stdout).unwrap();
    assert_eq!(before_resume["snapshot"]["status"], "paused");
    assert!(
        before_resume["snapshot"]["recovery_needs_revalidation"]
            .as_bool()
            .unwrap()
    );

    let resumed = run_cli(
        &directory,
        &["resume-recovered", "confirmed-recovery", "--confirm"],
    );
    assert!(
        resumed.status.success(),
        "explicit recovery resume failed: {}",
        String::from_utf8_lossy(&resumed.stderr)
    );
    let resumed_stdout = String::from_utf8_lossy(&resumed.stdout);
    assert!(resumed_stdout.contains("\"source.txt\"\tchanged"));
    assert!(resumed_stdout.contains("Recovery resumed"));
    assert!(resumed_stdout.contains("No provider or tools were started"));

    let after_resume_output = run_cli(
        &directory,
        &[
            "show",
            "confirmed-recovery",
            "--json",
            "--events-after",
            "0",
        ],
    );
    assert!(
        after_resume_output.status.success(),
        "{}",
        String::from_utf8_lossy(&after_resume_output.stderr)
    );
    let after_resume_text = String::from_utf8_lossy(&after_resume_output.stdout);
    let after_resume: serde_json::Value =
        serde_json::from_slice(&after_resume_output.stdout).unwrap();
    assert_eq!(after_resume["snapshot"]["status"], "active");
    assert!(
        !after_resume["snapshot"]["recovery_needs_revalidation"]
            .as_bool()
            .unwrap()
    );
    assert!(
        !after_resume["snapshot"]["active_work_uncertain"]
            .as_bool()
            .unwrap()
    );
    assert_eq!(
        after_resume["snapshot"]["active_message"]["id"],
        "active-work"
    );
    assert_eq!(
        after_resume["snapshot"]["queued_messages"][0]["id"],
        "queued-work"
    );
    let events = after_resume["events"]["events"].as_array().unwrap();
    assert!(events.iter().any(|event| {
        event["event"]["type"] == "recovery_path_acknowledged"
            && event["event"]["path"] == "source.txt"
            && event["event"]["status"] == "changed"
    }));
    assert!(events.iter().any(|event| {
        event["event"]["type"] == "recovery_resumed"
            && event["event"]["active_message_id"] == "active-work"
    }));
    assert!(!after_resume_text.contains("before interrupted work"));
    assert!(!after_resume_text.contains("operator reviewed new contents"));

    let (status, stderr) = stop_with_signal(&mut daemon, "-TERM");
    assert!(status.success(), "daemon did not stop cleanly: {stderr}");
    assert!(!socket.exists(), "daemon socket remained after shutdown");
}

#[test]
fn should_fail_closed_without_leaking_workspace_path_when_root_identity_changes() {
    use std::os::unix::fs::symlink;

    let directory = PrivateDir::new();
    let data_directory = user_data_directory(&directory);
    fs::create_dir_all(&data_directory).unwrap();
    fs::set_permissions(&data_directory, fs::Permissions::from_mode(0o700)).unwrap();
    let database_path = data_directory.join("sessions.sqlite3");
    let workspace_path = directory.0.join(".SSH/workspace");
    fs::create_dir_all(&workspace_path).unwrap();
    fs::write(workspace_path.join("source.txt"), b"original").unwrap();
    {
        let mut registry = SessionRegistry::open(&database_path).unwrap();
        registry
            .create_with_workspace(
                "root-changed",
                WorkspaceMetadata::capture(&workspace_path).unwrap(),
                10,
            )
            .unwrap();
        registry
            .observe_workspace_file("root-changed", "source.txt", 11)
            .unwrap();
        registry
            .enqueue(
                "root-changed",
                message("active-work", "preserve active work"),
                12,
            )
            .unwrap();
        registry
            .enqueue(
                "root-changed",
                message("queued-work", "preserve queued work"),
                13,
            )
            .unwrap();
        registry.start_next("root-changed", 14).unwrap();
    }
    fs::set_permissions(&database_path, fs::Permissions::from_mode(0o600)).unwrap();

    let moved_workspace = workspace_path.with_extension("moved");
    fs::rename(&workspace_path, &moved_workspace).unwrap();
    symlink(&moved_workspace, &workspace_path).unwrap();

    let (daemon, socket) = start_daemon(&directory);
    let mut daemon = DaemonGuard(daemon);
    wait_for_socket(&mut daemon, &socket);
    wait_for_daemon_ready(&directory, "root-changed");

    let registry = SessionRegistry::open(&database_path).unwrap();
    let before_review = registry.get("root-changed").unwrap();
    assert_eq!(before_review.status, StoredSessionStatus::Paused);
    assert!(before_review.recovery_needs_revalidation);
    assert!(before_review.active_work_uncertain);

    let review = run_cli(&directory, &["review-workspace", "root-changed", "--json"]);
    assert!(!review.status.success());
    let stderr = String::from_utf8_lossy(&review.stderr);
    assert!(stderr.contains("WorkspaceReviewUnavailable"));
    assert!(!stderr.contains(workspace_path.to_string_lossy().as_ref()));
    assert!(!stderr.contains(moved_workspace.to_string_lossy().as_ref()));
    assert!(review.stdout.is_empty());

    let inspected = run_cli(&directory, &["show", "root-changed", "--json"]);
    assert!(inspected.status.success());
    let inspected: serde_json::Value = serde_json::from_slice(&inspected.stdout).unwrap();
    let snapshot = &inspected["snapshot"];
    assert_eq!(snapshot["status"], "paused");
    assert!(snapshot["recovery_needs_revalidation"].as_bool().unwrap());
    assert!(snapshot["active_work_uncertain"].as_bool().unwrap());
    assert_eq!(snapshot["active_message"]["id"], "active-work");
    assert_eq!(snapshot["queued_messages"][0]["id"], "queued-work");

    let after_review = registry.get("root-changed").unwrap();
    assert_eq!(after_review.status, before_review.status);
    assert_eq!(
        after_review.recovery_needs_revalidation,
        before_review.recovery_needs_revalidation
    );
    assert_eq!(
        after_review.active_work_uncertain,
        before_review.active_work_uncertain
    );
    assert_eq!(after_review.active_message, before_review.active_message);
    assert_eq!(after_review.queued_messages, before_review.queued_messages);
    assert_eq!(after_review.event_sequence, before_review.event_sequence);

    let (status, stderr) = stop_with_signal(&mut daemon, "-TERM");
    assert!(status.success(), "daemon did not stop cleanly: {stderr}");
    assert!(!socket.exists(), "daemon socket remained after shutdown");
}

#[test]
fn should_report_each_workspace_file_status_without_changing_recovery_state() {
    use std::os::unix::fs::symlink;

    let directory = PrivateDir::new();
    let data_directory = user_data_directory(&directory);
    fs::create_dir_all(&data_directory).unwrap();
    fs::set_permissions(&data_directory, fs::Permissions::from_mode(0o700)).unwrap();
    let database_path = data_directory.join("sessions.sqlite3");
    let workspace_path = directory.0.join("workspace");
    fs::create_dir(&workspace_path).unwrap();
    for (name, contents) in [
        ("unchanged.txt", b"unchanged".as_slice()),
        ("stat-changed.txt", b"stat baseline".as_slice()),
        ("changed.txt", b"original hash".as_slice()),
        ("missing.txt", b"will be removed".as_slice()),
        ("linked.txt", b"will become a symlink".as_slice()),
        ("large.txt", b"small baseline".as_slice()),
        ("target.txt", b"symlink target".as_slice()),
        (
            "unreadable.txt",
            b"synthetic unreadable file contents".as_slice(),
        ),
    ] {
        fs::write(workspace_path.join(name), contents).unwrap();
    }
    fs::create_dir(workspace_path.join("non-directory-parent")).unwrap();
    fs::write(
        workspace_path.join("non-directory-parent/file.txt"),
        b"directory will be replaced",
    )
    .unwrap();
    fs::write(
        workspace_path.join("max-hash.txt"),
        vec![b'm'; carapana_storage::MAX_WORKSPACE_FILE_HASH_BYTES],
    )
    .unwrap();
    {
        let mut registry = SessionRegistry::open(&database_path).unwrap();
        registry
            .create_with_workspace(
                "status-review",
                WorkspaceMetadata::capture(&workspace_path).unwrap(),
                10,
            )
            .unwrap();
        registry
            .observe_workspace_file("status-review", "unchanged.txt", 11)
            .unwrap();
        registry
            .observe_workspace_file("status-review", "stat-changed.txt", 12)
            .unwrap();
        registry
            .observe_workspace_file_with_hash("status-review", "changed.txt", 13)
            .unwrap();
        registry
            .observe_workspace_file("status-review", "missing.txt", 14)
            .unwrap();
        registry
            .observe_workspace_file("status-review", "linked.txt", 15)
            .unwrap();
        registry
            .observe_workspace_file_with_hash("status-review", "large.txt", 16)
            .unwrap();
        registry
            .observe_workspace_file_with_hash("status-review", "max-hash.txt", 17)
            .unwrap();
        registry
            .observe_workspace_file_with_hash("status-review", "unreadable.txt", 18)
            .unwrap();
        registry
            .observe_workspace_file("status-review", "non-directory-parent/file.txt", 19)
            .unwrap();
        registry
            .enqueue(
                "status-review",
                message("active-work", "preserve active work"),
                20,
            )
            .unwrap();
        registry
            .enqueue(
                "status-review",
                message("queued-work", "preserve queued work"),
                21,
            )
            .unwrap();
        registry.start_next("status-review", 22).unwrap();
    }
    fs::set_permissions(&database_path, fs::Permissions::from_mode(0o600)).unwrap();
    fs::write(
        workspace_path.join("stat-changed.txt"),
        b"stat metadata changed after capture",
    )
    .unwrap();
    fs::write(workspace_path.join("changed.txt"), b"operator changed file").unwrap();
    fs::remove_file(workspace_path.join("missing.txt")).unwrap();
    fs::remove_file(workspace_path.join("linked.txt")).unwrap();
    symlink(
        workspace_path.join("target.txt"),
        workspace_path.join("linked.txt"),
    )
    .unwrap();
    fs::write(
        workspace_path.join("large.txt"),
        vec![b'x'; carapana_storage::MAX_WORKSPACE_FILE_HASH_BYTES + 1],
    )
    .unwrap();
    fs::remove_dir_all(workspace_path.join("non-directory-parent")).unwrap();
    fs::write(
        workspace_path.join("non-directory-parent"),
        b"a regular file replacing the observed directory",
    )
    .unwrap();
    fs::set_permissions(
        workspace_path.join("unreadable.txt"),
        fs::Permissions::from_mode(0o000),
    )
    .unwrap();

    let (daemon, socket) = start_daemon(&directory);
    let mut daemon = DaemonGuard(daemon);
    wait_for_socket(&mut daemon, &socket);

    let mut registry = SessionRegistry::open(&database_path).unwrap();
    let before_review = registry.get("status-review").unwrap();
    let (before_events, before_event_cursor, before_has_more) = registry
        .session_events_after("status-review", 0, 100)
        .unwrap();
    assert!(!before_has_more);
    assert_eq!(before_event_cursor, before_review.event_sequence);
    assert_eq!(before_review.status, StoredSessionStatus::Paused);
    assert!(before_review.recovery_needs_revalidation);
    assert!(before_review.active_work_uncertain);

    let review_output = run_cli(&directory, &["review-workspace", "status-review", "--json"]);
    assert!(
        review_output.status.success(),
        "workspace review failed: {}",
        String::from_utf8_lossy(&review_output.stderr)
    );
    let review_stdout =
        String::from_utf8(review_output.stdout).expect("review JSON must be valid UTF-8");
    let review: serde_json::Value = serde_json::from_str(&review_stdout).unwrap();
    let files = review.as_array().unwrap();
    assert_eq!(files.len(), 9);
    for (index, (path, status)) in [
        ("unchanged.txt", "unchanged"),
        ("stat-changed.txt", "changed"),
        ("changed.txt", "changed"),
        ("missing.txt", "missing"),
        ("linked.txt", "unsafe"),
        ("large.txt", "too_large"),
        ("max-hash.txt", "unchanged"),
        ("unreadable.txt", "unreadable"),
        ("non-directory-parent/file.txt", "unsafe"),
    ]
    .into_iter()
    .enumerate()
    {
        assert_eq!(files[index]["path"], path);
        assert_eq!(files[index]["status"], status);
        assert_eq!(files[index].as_object().unwrap().len(), 2);
    }
    assert!(!review_stdout.contains("operator changed file"));
    assert!(!review_stdout.contains("stat metadata changed after capture"));
    assert!(!review_stdout.contains("content_sha256"));
    assert!(!review_stdout.contains("mtime"));
    assert!(!review_stdout.contains("synthetic unreadable file contents"));
    assert!(!review_stdout.contains(workspace_path.to_string_lossy().as_ref()));

    assert_eq!(
        fs::read(workspace_path.join("unchanged.txt")).unwrap(),
        b"unchanged"
    );
    assert_eq!(
        fs::read(workspace_path.join("stat-changed.txt")).unwrap(),
        b"stat metadata changed after capture"
    );
    assert_eq!(
        fs::read(workspace_path.join("changed.txt")).unwrap(),
        b"operator changed file"
    );
    assert!(!workspace_path.join("missing.txt").exists());
    let linked_metadata = fs::symlink_metadata(workspace_path.join("linked.txt")).unwrap();
    assert!(linked_metadata.file_type().is_symlink());
    assert_eq!(
        fs::read_link(workspace_path.join("linked.txt")).unwrap(),
        workspace_path.join("target.txt")
    );
    assert_eq!(
        fs::read(workspace_path.join("target.txt")).unwrap(),
        b"symlink target"
    );
    assert_eq!(
        fs::metadata(workspace_path.join("large.txt"))
            .unwrap()
            .len(),
        (carapana_storage::MAX_WORKSPACE_FILE_HASH_BYTES + 1) as u64
    );
    assert_eq!(
        fs::metadata(workspace_path.join("unreadable.txt"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0
    );
    assert_eq!(
        fs::read(workspace_path.join("non-directory-parent")).unwrap(),
        b"a regular file replacing the observed directory"
    );

    let after_review = registry.get("status-review").unwrap();
    assert_eq!(after_review.status, before_review.status);
    assert_eq!(
        after_review.recovery_needs_revalidation,
        before_review.recovery_needs_revalidation
    );
    assert_eq!(
        after_review.active_work_uncertain,
        before_review.active_work_uncertain
    );
    assert_eq!(after_review.active_message, before_review.active_message);
    assert_eq!(after_review.queued_messages, before_review.queued_messages);
    assert_eq!(after_review.event_sequence, before_review.event_sequence);
    let (after_events, after_event_cursor, after_has_more) = registry
        .session_events_after("status-review", 0, 100)
        .unwrap();
    assert!(!after_has_more);
    assert_eq!(after_events, before_events);
    assert_eq!(after_event_cursor, before_event_cursor);
    let unreadable_digest = after_review
        .workspace_files
        .iter()
        .find(|observation| observation.relative_path().as_path() == Path::new("unreadable.txt"))
        .and_then(|observation| observation.content_sha256())
        .expect("the explicitly hashed unreadable fixture should retain its local digest");
    assert!(!review_stdout.contains(unreadable_digest));
    let stat_only_observation = after_review
        .workspace_files
        .iter()
        .find(|observation| observation.relative_path().as_path() == Path::new("stat-changed.txt"))
        .expect("the stat-only fixture should remain persisted");
    assert_eq!(stat_only_observation.content_sha256(), None);
    let expected_digest = after_review
        .workspace_files
        .iter()
        .find(|observation| observation.relative_path().as_path() == Path::new("max-hash.txt"))
        .and_then(|observation| observation.content_sha256())
        .expect("the explicitly hashed fixture should have a persisted digest");
    assert!(!review_stdout.contains(expected_digest));
    let (status, stderr) = stop_with_signal(&mut daemon, "-TERM");
    assert!(status.success(), "daemon did not stop cleanly: {stderr}");
    assert!(!socket.exists(), "daemon socket remained after shutdown");
}

#[test]
fn should_keep_sensitive_root_workspace_review_relative_and_read_only_over_daemon_cli() {
    use std::os::unix::fs::symlink;

    let directory = PrivateDir::new();
    let data_directory = user_data_directory(&directory);
    fs::create_dir_all(&data_directory).unwrap();
    fs::set_permissions(&data_directory, fs::Permissions::from_mode(0o700)).unwrap();
    let database_path = data_directory.join("sessions.sqlite3");
    let workspace_path = directory.0.join(".SSH/workspace");
    fs::create_dir_all(&workspace_path).unwrap();
    fs::write(
        workspace_path.join("selected.txt"),
        b"synthetic initial contents",
    )
    .unwrap();
    let external_target = directory.0.join("outside-target.txt");
    fs::write(&external_target, b"synthetic external target contents").unwrap();

    {
        let mut registry = SessionRegistry::open(&database_path).unwrap();
        registry
            .create_with_workspace(
                "sensitive-review",
                WorkspaceMetadata::capture(&workspace_path).unwrap(),
                10,
            )
            .unwrap();
        registry
            .observe_workspace_file("sensitive-review", "selected.txt", 11)
            .unwrap();
        registry
            .enqueue(
                "sensitive-review",
                message("active-work", "preserve paused work"),
                12,
            )
            .unwrap();
        registry
            .enqueue(
                "sensitive-review",
                message("queued-work", "preserve queued work"),
                13,
            )
            .unwrap();
        registry.start_next("sensitive-review", 14).unwrap();
    }
    fs::set_permissions(&database_path, fs::Permissions::from_mode(0o600)).unwrap();
    fs::write(
        workspace_path.join("selected.txt"),
        b"changed synthetic private contents with a different size",
    )
    .unwrap();
    symlink(&external_target, workspace_path.join("unobserved-link.txt")).unwrap();

    let (daemon, socket) = start_daemon(&directory);
    let mut daemon = DaemonGuard(daemon);
    wait_for_socket(&mut daemon, &socket);

    let registry = SessionRegistry::open(&database_path).unwrap();
    let before_review = registry.get("sensitive-review").unwrap();
    assert_eq!(before_review.status, StoredSessionStatus::Paused);
    assert!(before_review.recovery_needs_revalidation);
    assert!(before_review.active_work_uncertain);
    assert_eq!(
        before_review.active_message,
        Some(message("active-work", "preserve paused work"))
    );
    assert_eq!(
        before_review.queued_messages,
        vec![message("queued-work", "preserve queued work")]
    );

    let review_output = run_cli(
        &directory,
        &["review-workspace", "sensitive-review", "--json"],
    );
    assert!(
        review_output.status.success(),
        "workspace review failed: {}",
        String::from_utf8_lossy(&review_output.stderr)
    );
    let review_stdout = String::from_utf8(review_output.stdout)
        .expect("sensitive workspace review JSON must be valid UTF-8");
    let review: serde_json::Value = serde_json::from_str(&review_stdout).unwrap();
    let files = review.as_array().unwrap();
    assert_eq!(files.len(), 1);
    assert_eq!(files[0]["path"], "selected.txt");
    assert_eq!(files[0]["status"], "changed");
    assert_eq!(files[0].as_object().unwrap().len(), 2);
    for private_value in [
        workspace_path.to_string_lossy().into_owned(),
        external_target.to_string_lossy().into_owned(),
        "synthetic initial contents".to_owned(),
        "changed synthetic private contents".to_owned(),
        "synthetic external target contents".to_owned(),
        "content_sha256".to_owned(),
        "mtime".to_owned(),
    ] {
        assert!(!review_stdout.contains(&private_value));
    }

    let after_review = registry.get("sensitive-review").unwrap();
    assert_eq!(after_review.status, StoredSessionStatus::Paused);
    assert!(after_review.recovery_needs_revalidation);
    assert_eq!(
        after_review.active_work_uncertain,
        before_review.active_work_uncertain
    );
    assert_eq!(after_review.active_message, before_review.active_message);
    assert_eq!(after_review.queued_messages, before_review.queued_messages);
    assert_eq!(after_review.event_sequence, before_review.event_sequence);

    let (status, stderr) = stop_with_signal(&mut daemon, "-TERM");
    assert!(status.success(), "daemon did not stop cleanly: {stderr}");
    assert!(!socket.exists(), "daemon socket remained after shutdown");
}

#[test]
#[cfg(not(target_os = "macos"))]
fn should_report_a_missing_non_utf8_workspace_name_as_relative_valid_json() {
    let directory = PrivateDir::new();
    let data_directory = user_data_directory(&directory);
    fs::create_dir_all(&data_directory).unwrap();
    fs::set_permissions(&data_directory, fs::Permissions::from_mode(0o700)).unwrap();
    let database_path = data_directory.join("sessions.sqlite3");
    let workspace_path = directory.0.join("workspace");
    fs::create_dir(&workspace_path).unwrap();

    let relative_path = PathBuf::from(std::ffi::OsString::from_vec(vec![
        b'n', 0xff, b'a', b'm', b'e', b'.', b't', b'x', b't',
    ]));
    fs::write(
        workspace_path.join(&relative_path),
        b"synthetic non-UTF-8 filename fixture contents",
    )
    .unwrap();
    {
        let mut registry = SessionRegistry::open(&database_path).unwrap();
        registry
            .create_with_workspace(
                "non-utf8-review",
                WorkspaceMetadata::capture(&workspace_path).unwrap(),
                10,
            )
            .unwrap();
        registry
            .observe_workspace_file("non-utf8-review", &relative_path, 11)
            .unwrap();
    }
    fs::set_permissions(&database_path, fs::Permissions::from_mode(0o600)).unwrap();
    fs::remove_file(workspace_path.join(&relative_path)).unwrap();

    let (daemon, socket) = start_daemon(&directory);
    let mut daemon = DaemonGuard(daemon);
    wait_for_socket(&mut daemon, &socket);

    let output = run_cli(
        &directory,
        &["review-workspace", "non-utf8-review", "--json"],
    );
    assert!(
        output.status.success(),
        "workspace review failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8(output.stdout).expect("review JSON must be valid UTF-8");
    let review: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(review.as_array().unwrap().len(), 1);
    assert_eq!(review[0]["path"], relative_path.to_string_lossy().as_ref());
    assert_eq!(review[0]["status"], "missing");
    assert_eq!(review[0].as_object().unwrap().len(), 2);
    assert!(!stdout.contains(&workspace_path.to_string_lossy().into_owned()));
    assert!(!stdout.contains("synthetic non-UTF-8 filename fixture contents"));

    let registry = SessionRegistry::open(&database_path).unwrap();
    let session = registry.get("non-utf8-review").unwrap();
    assert_eq!(session.event_sequence, 2);
    assert_eq!(session.workspace_files.len(), 1);
    assert_eq!(session.status, StoredSessionStatus::Paused);

    let (status, stderr) = stop_with_signal(&mut daemon, "-TERM");
    assert!(status.success(), "daemon did not stop cleanly: {stderr}");
    assert!(!socket.exists(), "daemon socket remained after shutdown");
}

#[test]
fn should_close_only_oversized_workspace_review_response_without_mutating_session() {
    let directory = PrivateDir::new();
    let data_directory = user_data_directory(&directory);
    fs::create_dir_all(&data_directory).unwrap();
    fs::set_permissions(&data_directory, fs::Permissions::from_mode(0o700)).unwrap();
    let database_path = data_directory.join("sessions.sqlite3");
    let workspace_path = directory.0.join("workspace");
    let long_directory_name = "d".repeat(180);
    let files_directory = workspace_path.join(&long_directory_name);
    fs::create_dir_all(&files_directory).unwrap();
    let long_file_suffix = "x".repeat(220);
    {
        let mut registry = SessionRegistry::open(&database_path).unwrap();
        registry
            .create_with_workspace(
                "oversized-review",
                WorkspaceMetadata::capture(&workspace_path).unwrap(),
                10,
            )
            .unwrap();
        for index in 0..200 {
            let file_name = format!("item-{index:04}-{long_file_suffix}");
            fs::write(files_directory.join(&file_name), b"selected file").unwrap();
            registry
                .observe_workspace_file(
                    "oversized-review",
                    format!("{long_directory_name}/{file_name}"),
                    11 + index,
                )
                .unwrap();
        }
        registry
            .enqueue(
                "oversized-review",
                message("active-work", "preserve active work"),
                211,
            )
            .unwrap();
        registry
            .enqueue(
                "oversized-review",
                message("queued-work", "preserve queued work"),
                212,
            )
            .unwrap();
        registry.start_next("oversized-review", 213).unwrap();
    }
    fs::set_permissions(&database_path, fs::Permissions::from_mode(0o600)).unwrap();

    let (daemon, socket) = start_daemon(&directory);
    let mut daemon = DaemonGuard(daemon);
    wait_for_socket(&mut daemon, &socket);

    let before_output = run_cli(&directory, &["show", "oversized-review", "--json"]);
    assert!(before_output.status.success());
    let before: serde_json::Value = serde_json::from_slice(&before_output.stdout).unwrap();
    let before_snapshot = before["snapshot"].clone();
    assert_eq!(before_snapshot["status"], "paused");
    assert!(
        before_snapshot["recovery_needs_revalidation"]
            .as_bool()
            .unwrap()
    );
    assert!(before_snapshot["active_work_uncertain"].as_bool().unwrap());

    let review = run_cli(
        &directory,
        &["review-workspace", "oversized-review", "--json"],
    );
    assert!(!review.status.success());
    assert!(review.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&review.stderr);
    assert!(!stderr.contains(workspace_path.to_string_lossy().as_ref()));
    assert!(!stderr.contains("item-0000"));
    assert!(
        daemon.try_wait().unwrap().is_none(),
        "daemon exited on oversized response"
    );

    let after_output = run_cli(&directory, &["show", "oversized-review", "--json"]);
    assert!(
        after_output.status.success(),
        "daemon did not serve a subsequent request: {}",
        String::from_utf8_lossy(&after_output.stderr)
    );
    let after: serde_json::Value = serde_json::from_slice(&after_output.stdout).unwrap();
    assert_eq!(after["snapshot"], before_snapshot);

    let registry = SessionRegistry::open(&database_path).unwrap();
    let session = registry.get("oversized-review").unwrap();
    assert_eq!(session.status, StoredSessionStatus::Paused);
    assert!(session.recovery_needs_revalidation);
    assert!(session.active_work_uncertain);
    assert_eq!(
        session.active_message,
        Some(message("active-work", "preserve active work"))
    );
    assert_eq!(
        session.queued_messages,
        vec![message("queued-work", "preserve queued work")]
    );
    assert_eq!(
        session.event_sequence,
        before_snapshot["event_sequence"].as_i64().unwrap()
    );

    let (status, stderr) = stop_with_signal(&mut daemon, "-TERM");
    assert!(status.success(), "daemon did not stop cleanly: {stderr}");
    assert!(!socket.exists(), "daemon socket remained after shutdown");
}

#[test]
fn should_return_complete_workspace_review_near_the_ipc_frame_limit() {
    let directory = PrivateDir::new();
    let data_directory = user_data_directory(&directory);
    fs::create_dir_all(&data_directory).unwrap();
    fs::set_permissions(&data_directory, fs::Permissions::from_mode(0o700)).unwrap();
    let database_path = data_directory.join("sessions.sqlite3");
    let workspace_path = directory.0.join("workspace");
    let long_directory_name = "d".repeat(250);
    let files_directory = workspace_path.join(&long_directory_name);
    fs::create_dir_all(&files_directory).unwrap();
    let long_file_suffix = "x".repeat(245);
    {
        let mut registry = SessionRegistry::open(&database_path).unwrap();
        registry
            .create_with_workspace(
                "near-limit-review",
                WorkspaceMetadata::capture(&workspace_path).unwrap(),
                100,
            )
            .unwrap();
        for index in 0..110 {
            let file_name = format!("item-{index:04}-{long_file_suffix}");
            fs::write(files_directory.join(&file_name), b"selected file").unwrap();
            registry
                .observe_workspace_file(
                    "near-limit-review",
                    format!("{long_directory_name}/{file_name}"),
                    101 + index,
                )
                .unwrap();
        }
        registry
            .enqueue(
                "near-limit-review",
                message("active-work", "preserve active work"),
                211,
            )
            .unwrap();
        registry
            .enqueue(
                "near-limit-review",
                message("queued-work", "preserve queued work"),
                212,
            )
            .unwrap();
        registry.start_next("near-limit-review", 213).unwrap();
    }
    fs::set_permissions(&database_path, fs::Permissions::from_mode(0o600)).unwrap();

    let (daemon, socket) = start_daemon(&directory);
    let mut daemon = DaemonGuard(daemon);
    wait_for_socket(&mut daemon, &socket);

    let before_output = run_cli(&directory, &["show", "near-limit-review", "--json"]);
    assert!(before_output.status.success());
    let before: serde_json::Value = serde_json::from_slice(&before_output.stdout).unwrap();
    let before_snapshot = before["snapshot"].clone();
    assert_eq!(before_snapshot["status"], "paused");
    assert!(
        before_snapshot["recovery_needs_revalidation"]
            .as_bool()
            .unwrap()
    );
    assert!(before_snapshot["active_work_uncertain"].as_bool().unwrap());

    let review = run_cli(
        &directory,
        &["review-workspace", "near-limit-review", "--json"],
    );
    assert!(
        review.status.success(),
        "near-limit review failed: {}",
        String::from_utf8_lossy(&review.stderr)
    );
    assert!(review.stdout.len() > 56 * 1024);
    let files: serde_json::Value = serde_json::from_slice(&review.stdout).unwrap();
    let files = files.as_array().unwrap();
    assert_eq!(files.len(), 110);
    let compact_report = serde_json::to_vec(files).unwrap();
    assert!(compact_report.len() > 56 * 1024);
    assert!(compact_report.len() < 64 * 1024 - 256);
    assert_eq!(
        files[0]["path"],
        format!("{long_directory_name}/item-0000-{long_file_suffix}")
    );
    assert_eq!(
        files[109]["path"],
        format!("{long_directory_name}/item-0109-{long_file_suffix}")
    );
    assert!(files.iter().all(|file| file["status"] == "unchanged"));
    assert!(
        files
            .iter()
            .all(|file| file.as_object().is_some_and(|object| object.len() == 2))
    );
    assert!(!String::from_utf8_lossy(&review.stdout).contains("selected file"));
    assert!(!String::from_utf8_lossy(&review.stdout).contains("content_sha256"));
    assert!(
        !String::from_utf8_lossy(&review.stdout)
            .contains(workspace_path.to_string_lossy().as_ref())
    );

    let after_output = run_cli(&directory, &["show", "near-limit-review", "--json"]);
    assert!(after_output.status.success());
    let after: serde_json::Value = serde_json::from_slice(&after_output.stdout).unwrap();
    assert_eq!(after["snapshot"], before_snapshot);

    let registry = SessionRegistry::open(&database_path).unwrap();
    let session = registry.get("near-limit-review").unwrap();
    assert_eq!(session.status, StoredSessionStatus::Paused);
    assert!(session.recovery_needs_revalidation);
    assert!(session.active_work_uncertain);
    assert_eq!(
        session.active_message,
        Some(message("active-work", "preserve active work"))
    );
    assert_eq!(
        session.queued_messages,
        vec![message("queued-work", "preserve queued work")]
    );
    assert_eq!(
        session.event_sequence,
        before_snapshot["event_sequence"].as_i64().unwrap()
    );

    let (status, stderr) = stop_with_signal(&mut daemon, "-TERM");
    assert!(status.success(), "daemon did not stop cleanly: {stderr}");
    assert!(!socket.exists(), "daemon socket remained after shutdown");
}

#[test]
fn should_refuse_public_database_directory_without_recovering_or_serving() {
    let directory = PrivateDir::new();
    seed_interrupted_and_paused_sessions(&directory);

    let data_directory = user_data_directory(&directory);
    let database_path = data_directory.join("sessions.sqlite3");
    let registry = SessionRegistry::open(&database_path).unwrap();
    let before = registry.get("interrupted").unwrap();
    assert_eq!(before.status, StoredSessionStatus::Active);
    let before_sequence = before.event_sequence;
    drop(registry);

    fs::set_permissions(&data_directory, fs::Permissions::from_mode(0o755)).unwrap();
    let (daemon, socket) = start_daemon(&directory);
    let mut daemon = DaemonGuard(daemon);
    let deadline = Instant::now() + Duration::from_secs(5);
    let status = loop {
        if let Some(status) = daemon.try_wait().unwrap() {
            break status;
        }
        if Instant::now() >= deadline {
            panic!("daemon did not reject the public database directory");
        }
        thread::sleep(Duration::from_millis(20));
    };
    let mut stderr = String::new();
    daemon
        .stderr
        .take()
        .unwrap()
        .read_to_string(&mut stderr)
        .unwrap();

    assert!(
        !status.success(),
        "daemon accepted a public database directory"
    );
    assert!(
        stderr.contains("non-private or unexpected database path"),
        "daemon did not report the unsafe path: {stderr}"
    );
    assert!(
        !socket.exists(),
        "daemon created a socket for unsafe storage"
    );
    assert_eq!(
        fs::metadata(&data_directory).unwrap().permissions().mode() & 0o777,
        0o755,
        "daemon should not silently change operator-owned permissions"
    );

    let registry = SessionRegistry::open(&database_path).unwrap();
    let after = registry.get("interrupted").unwrap();
    assert_eq!(after.status, StoredSessionStatus::Active);
    assert_eq!(after.active_message, before.active_message);
    assert_eq!(after.queued_messages, before.queued_messages);
    assert_eq!(after.event_sequence, before_sequence);
    assert!(!after.recovery_needs_revalidation);
    assert!(!after.active_work_uncertain);
}

#[test]
fn should_refuse_database_symlink_without_recovering_or_serving() {
    use std::os::unix::fs::symlink;

    let directory = PrivateDir::new();
    let data_directory = user_data_directory(&directory);
    fs::create_dir_all(&data_directory).unwrap();
    fs::set_permissions(&data_directory, fs::Permissions::from_mode(0o700)).unwrap();

    let database_path = directory.0.join("external.sqlite3");
    let mut registry = SessionRegistry::open(&database_path).unwrap();
    registry.create("external-session", 10).unwrap();
    registry
        .enqueue(
            "external-session",
            message("active-message", "must not be recovered through a link"),
            11,
        )
        .unwrap();
    registry.start_next("external-session", 12).unwrap();
    let before = registry.get("external-session").unwrap();
    let before_sequence = before.event_sequence;
    drop(registry);
    fs::set_permissions(&database_path, fs::Permissions::from_mode(0o600)).unwrap();

    let linked_database = data_directory.join("sessions.sqlite3");
    symlink(&database_path, &linked_database).unwrap();
    let (daemon, socket) = start_daemon(&directory);
    let mut daemon = DaemonGuard(daemon);
    let deadline = Instant::now() + Duration::from_secs(5);
    let status = loop {
        if let Some(status) = daemon.try_wait().unwrap() {
            break status;
        }
        if Instant::now() >= deadline {
            panic!("daemon did not reject the symlinked database path");
        }
        thread::sleep(Duration::from_millis(20));
    };
    let mut stderr = String::new();
    daemon
        .stderr
        .take()
        .unwrap()
        .read_to_string(&mut stderr)
        .unwrap();

    assert!(
        !status.success(),
        "daemon followed a symlinked database path"
    );
    assert!(
        stderr.contains("non-private or unexpected database path"),
        "daemon did not report the unsafe path: {stderr}"
    );
    assert!(
        !socket.exists(),
        "daemon created a socket for a symlinked database"
    );
    assert!(
        fs::symlink_metadata(&linked_database)
            .unwrap()
            .file_type()
            .is_symlink(),
        "daemon replaced or removed the operator's symlink"
    );

    let registry = SessionRegistry::open(&database_path).unwrap();
    let after = registry.get("external-session").unwrap();
    assert_eq!(after.status, StoredSessionStatus::Active);
    assert_eq!(after.active_message, before.active_message);
    assert_eq!(after.queued_messages, before.queued_messages);
    assert_eq!(after.event_sequence, before_sequence);
    assert!(!after.recovery_needs_revalidation);
    assert!(!after.active_work_uncertain);
}

#[test]
fn should_refuse_a_symlinked_database_path_ancestor_without_mutating_its_target() {
    use std::os::unix::fs::symlink;

    let directory = PrivateDir::new();
    let home = directory.0.join("home");
    fs::create_dir_all(&home).unwrap();
    let external = directory.0.join("external");
    fs::create_dir(&external).unwrap();
    fs::set_permissions(&external, fs::Permissions::from_mode(0o700)).unwrap();

    #[cfg(target_os = "linux")]
    symlink(&external, directory.0.join("xdg")).unwrap();
    #[cfg(target_os = "macos")]
    symlink(&external, home.join("Library")).unwrap();

    let (daemon, socket) = start_daemon(&directory);
    let mut daemon = DaemonGuard(daemon);
    let deadline = Instant::now() + Duration::from_secs(5);
    let status = loop {
        if let Some(status) = daemon.try_wait().unwrap() {
            break status;
        }
        if Instant::now() >= deadline {
            panic!("daemon did not reject the symlinked database path ancestor");
        }
        thread::sleep(Duration::from_millis(20));
    };
    let mut stderr = String::new();
    daemon
        .stderr
        .take()
        .unwrap()
        .read_to_string(&mut stderr)
        .unwrap();

    assert!(
        !status.success(),
        "daemon accepted a symlinked path ancestor"
    );
    assert!(stderr.contains("refusing to use a non-private or unexpected database path"));
    assert!(
        !socket.exists(),
        "daemon created a socket through the symlink"
    );
    assert_eq!(fs::read_dir(&external).unwrap().count(), 0);
    #[cfg(target_os = "linux")]
    assert!(
        fs::symlink_metadata(directory.0.join("xdg"))
            .unwrap()
            .file_type()
            .is_symlink()
    );
    #[cfg(target_os = "macos")]
    assert!(
        fs::symlink_metadata(home.join("Library"))
            .unwrap()
            .file_type()
            .is_symlink()
    );
}

#[test]
fn should_refuse_a_newer_database_schema_without_rewriting_or_serving() {
    let directory = PrivateDir::new();
    let data_directory = user_data_directory(&directory);
    fs::create_dir_all(&data_directory).unwrap();
    fs::set_permissions(&data_directory, fs::Permissions::from_mode(0o700)).unwrap();
    let database_path = data_directory.join("sessions.sqlite3");

    let seed = Command::new("python3")
        .args([
            "-c",
            "import sqlite3, sys; connection = sqlite3.connect(sys.argv[1]); connection.execute('PRAGMA user_version = 99'); connection.close()",
        ])
        .arg(&database_path)
        .status()
        .unwrap();
    assert!(
        seed.success(),
        "could not create the future-schema SQLite fixture"
    );
    fs::set_permissions(&database_path, fs::Permissions::from_mode(0o600)).unwrap();

    let (daemon, socket) = start_daemon(&directory);
    let mut daemon = DaemonGuard(daemon);
    let deadline = Instant::now() + Duration::from_secs(5);
    let status = loop {
        if let Some(status) = daemon.try_wait().unwrap() {
            break status;
        }
        if Instant::now() >= deadline {
            panic!("daemon did not reject the newer database schema");
        }
        thread::sleep(Duration::from_millis(20));
    };
    let mut stderr = String::new();
    daemon
        .stderr
        .take()
        .unwrap()
        .read_to_string(&mut stderr)
        .unwrap();

    assert!(!status.success(), "daemon accepted a newer database schema");
    assert!(
        stderr.contains("unsupported SQLite schema version: 99"),
        "daemon did not report the unsupported schema: {stderr}"
    );
    assert!(
        !socket.exists(),
        "daemon created a socket for an unsupported database schema"
    );
    assert_eq!(
        fs::metadata(&database_path).unwrap().permissions().mode() & 0o777,
        0o600
    );

    let inspect = Command::new("python3")
        .args([
            "-c",
            "import sqlite3, sys; connection = sqlite3.connect(sys.argv[1]); print(connection.execute('PRAGMA user_version').fetchone()[0]); print(connection.execute('PRAGMA journal_mode').fetchone()[0]); connection.close()",
        ])
        .arg(&database_path)
        .output()
        .unwrap();
    assert!(inspect.status.success());
    assert_eq!(
        String::from_utf8_lossy(&inspect.stdout).trim(),
        "99\ndelete"
    );
}
