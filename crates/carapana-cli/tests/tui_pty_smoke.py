"""Exercise carapanan tui in a real controlling terminal using only stdlib."""

import fcntl
import json
import os
import pty
import re
import select
import signal
import shutil
import socket
import sqlite3
import struct
import subprocess
import sys
import tempfile
import termios
import threading
import time
from pathlib import Path


if len(sys.argv) == 4 and sys.argv[1] == "__pty_session__":
    terminal_fd = int(sys.argv[2])
    tui_result = subprocess.run(
        [sys.argv[3], "tui"],
        stdin=terminal_fd,
        stdout=terminal_fd,
        stderr=terminal_fd,
        check=False,
    )
    print(tui_result.returncode, flush=True)
    sys.stdin.readline()
    raise SystemExit(tui_result.returncode)


binary = os.path.abspath(sys.argv[1])
database_path = Path(sys.argv[2])
edit_selection = len(sys.argv) == 4 and sys.argv[3] == "edit-selection"
scroll_preview = len(sys.argv) == 4 and sys.argv[3] == "scroll-preview"
empty_edit = len(sys.argv) == 4 and sys.argv[3] == "empty-edit"
cancel_selection = len(sys.argv) == 4 and sys.argv[3] == "cancel-selection"
uncertain_enqueue = len(sys.argv) == 4 and sys.argv[3] == "uncertain-enqueue"
uncertain_create = len(sys.argv) == 4 and sys.argv[3] == "uncertain-create"
uncertain_hibernate = len(sys.argv) == 4 and sys.argv[3] == "uncertain-hibernate"
paged_empty = len(sys.argv) == 4 and sys.argv[3] == "paged-empty"
paged_edit = len(sys.argv) == 4 and sys.argv[3] == "paged-edit"
paged_move = len(sys.argv) == 4 and sys.argv[3] == "paged-move"
paged_recover = len(sys.argv) == 4 and sys.argv[3] == "paged-recover"
paged_destination = len(sys.argv) == 4 and sys.argv[3] in ("paged-destination", "paged-oversized-destination")
paged_oversized = len(sys.argv) == 4 and sys.argv[3] in ("paged-oversized", "paged-oversized-destination")
paged_resize = len(sys.argv) == 4 and sys.argv[3] == "paged-resize"
timeline = len(sys.argv) == 4 and sys.argv[3] == "timeline"
paged_queue = len(sys.argv) == 4 and sys.argv[3] in ("paged-queue", "paged-empty", "paged-edit", "paged-move", "paged-recover", "paged-destination", "paged-oversized", "paged-oversized-destination", "paged-resize")
temporary_root = os.path.realpath("/tmp" if sys.platform == "darwin" else tempfile.gettempdir())
with tempfile.TemporaryDirectory(prefix="c-", dir=temporary_root) as temporary:
    root = Path(temporary)
    home = root / "home"
    data_home = root / "xdg"
    home.mkdir()
    data_home.mkdir()
    if sys.platform == "darwin":
        carapana_data = home / "Library" / "Application Support" / "Carapana"
    else:
        carapana_data = data_home / "carapana"
    carapana_data.mkdir(mode=0o700, parents=True)
    shutil.copy2(database_path, carapana_data / "sessions.sqlite3")
    environment = os.environ.copy()
    environment.update(
        HOME=str(home),
        XDG_DATA_HOME=str(data_home),
        TERM="xterm-256color",
    )

    socket_path = carapana_data / "daemon.sock"
    if sys.platform == "darwin" and len(os.fsencode(socket_path)) >= 104:
        raise AssertionError("daemon socket path exceeds the Darwin SUN_LEN limit")

    daemon = subprocess.Popen(
        [binary, "daemon"],
        env=environment,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.PIPE,
    )
    terminal_session = None
    master = slave = None
    proxy = None
    proxy_stop = threading.Event()
    intercepted_requests = []
    try:
        deadline = time.monotonic() + 5
        while time.monotonic() < deadline and not socket_path.exists():
            if daemon.poll() is not None:
                raise AssertionError(
                    f"daemon exited before binding socket: "
                    f"{daemon.stderr.read().decode(errors='replace')}"
                )
            time.sleep(0.02)
        assert socket_path.exists(), "daemon did not create its private socket"

        if uncertain_enqueue or uncertain_create or uncertain_hibernate:
            real_socket = carapana_data / "real.sock"
            socket_path.rename(real_socket)
            proxy = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
            proxy.bind(str(socket_path))
            os.chmod(socket_path, 0o600)
            proxy.listen(8)
            proxy.settimeout(0.1)

            def read_frame(stream):
                def read_exact(size):
                    data = bytearray()
                    while len(data) < size:
                        chunk = stream.recv(size - len(data))
                        if not chunk:
                            return None
                        data.extend(chunk)
                    return bytes(data)
                header = read_exact(4)
                if header is None:
                    return None
                body = read_exact(struct.unpack(">I", header)[0])
                return None if body is None else header + body

            def forward(client):
                with client, socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as upstream:
                    upstream.connect(str(real_socket))
                    while True:
                        request = read_frame(client)
                        if request is None:
                            return
                        upstream.sendall(request)
                        response = read_frame(upstream)
                        if response is None:
                            return
                        request_type = json.loads(request[4:])["payload"]["type"]
                        target_type = "create_session" if uncertain_create else ("hibernate_session" if uncertain_hibernate else "enqueue_message")
                        if request_type == target_type:
                            intercepted_requests.append(request)
                            if len(intercepted_requests) == 1:
                                return
                        client.sendall(response)

            def serve_proxy():
                while not proxy_stop.is_set():
                    try:
                        client, _ = proxy.accept()
                    except socket.timeout:
                        continue
                    except OSError:
                        return
                    threading.Thread(target=forward, args=(client,), daemon=True).start()

            threading.Thread(target=serve_proxy, daemon=True).start()

        master, slave = pty.openpty()
        fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 24, 80, 0, 0))
        original_terminal = termios.tcgetattr(slave)

        def acquire_controlling_terminal():
            fcntl.ioctl(slave, termios.TIOCSCTTY, 0)

        terminal_session = subprocess.Popen(
            [
                sys.executable,
                os.path.abspath(__file__),
                "__pty_session__",
                str(slave),
                binary,
            ],
            env=environment,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            start_new_session=True,
            pass_fds=(slave,),
            preexec_fn=acquire_controlling_terminal,
        )

        output = bytearray()

        def visible_text(data):
            without_controls = re.sub(rb"\x1b\[[0-?]*[ -/]*[@-~]", b" ", data)
            return b" ".join(without_controls.split())

        def read_until(predicate, timeout=12):
            deadline = time.monotonic() + timeout
            while time.monotonic() < deadline:
                descriptors = [master]
                if terminal_session.stdout is not None:
                    descriptors.append(terminal_session.stdout)
                ready, _, _ = select.select(descriptors, [], [], 0.05)
                if terminal_session.stdout in ready:
                    exit_status = terminal_session.stdout.readline().strip()
                    raise AssertionError(
                        f"TUI exited before rendering the expected state: {exit_status}"
                    )
                if master in ready:
                    try:
                        chunk = os.read(master, 65536)
                    except OSError:
                        break
                    if not chunk:
                        break
                    output.extend(chunk)
                    if predicate(output):
                        return
                if terminal_session.poll() is not None:
                    break
            raise AssertionError(
                f"TUI did not render expected state; output={bytes(output)!r}"
            )

        def wait_for_quiet(quiet=0.2, timeout=12):
            deadline = time.monotonic() + timeout
            last_byte = time.monotonic()
            while time.monotonic() < deadline:
                remaining = min(0.05, max(0, deadline - time.monotonic()))
                ready, _, _ = select.select([master], [], [], remaining)
                if master in ready:
                    try:
                        chunk = os.read(master, 65536)
                    except OSError:
                        break
                    if not chunk:
                        break
                    output.extend(chunk)
                    last_byte = time.monotonic()
                    continue
                if time.monotonic() - last_byte >= quiet:
                    return
            if time.monotonic() - last_byte >= quiet:
                return
            raise AssertionError(
                f"TUI did not become quiet; output={bytes(output)!r}"
            )

        read_until(lambda data: b"pty-session" in visible_text(data))
        assert b"Local control" in visible_text(output)
        if not uncertain_create and not paged_queue and not timeline:
            os.write(master, b"\r")
            read_until(lambda data: b"Status: Paused" in visible_text(data))
        if timeline:
            start = len(output)
            os.write(master, b"e")
            read_until(lambda data: b"Timeline" in visible_text(data[start:]) and b"message_queued" in visible_text(data[start:]))
            assert b"private-timeline-payload" not in output[start:]
            start = len(output)
            os.write(master, b"n")
            read_until(lambda data: b"21" in visible_text(data[start:]))
            assert b"private-timeline-payload" not in output[start:]
            start = len(output)
            os.write(master, b"p")
            read_until(lambda data: b"ated" in visible_text(data[start:]) and b"message_queued" in visible_text(data[start:]))
            start = len(output)
            os.write(master, b"\x1b")
            read_until(lambda data: len(data) > start)
        elif paged_queue:
            start = len(output)
            os.write(master, b"p")
            read_until(lambda data: b"Queue item 0" in visible_text(data[start:]) and (b"More items: true" if paged_move or paged_recover or paged_destination or paged_oversized else b"More items: false") in visible_text(data[start:]))
            if paged_oversized:
                assert b"Metadata only" in visible_text(output[start:])
            start = len(output)
            os.write(master, b"i" if paged_edit or paged_recover else (b"t" if paged_destination else (b"o" if paged_move or paged_oversized else b"d")))
            read_until(lambda data: (b"Ctrl+S selection" if paged_edit or paged_recover else (b"Move" if paged_move or paged_destination or paged_oversized else b"Remove")) in visible_text(data[start:]))
            if paged_resize:
                # The remove dialog and this character can arrive in the same
                # chunk the previous wait already consumed.
                if "e\u0301".encode() not in output[start:]:
                    read_until(lambda data: "e\u0301".encode() in data[start:])
                start = len(output)
                os.write(master, b"\x1b[C")
                read_until(lambda data: b"2" in visible_text(data[start:]))
                start = len(output)
                os.write(master, b"\x1b[C")
                read_until(lambda data: b"TAIL" in visible_text(data[start:]))
                start = len(output)
                fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 6, 19, 0, 0))
                read_until(lambda data: b"Enlarge" in visible_text(data[start:]))
                start = len(output)
                os.write(master, b"yn")
                read_until(lambda data: b"n/p" in visible_text(data[start:]))
                with sqlite3.connect(carapana_data / "sessions.sqlite3") as db:
                    snapshot = json.loads(db.execute("SELECT state_json FROM session_snapshots WHERE session_id='pty-session'").fetchone()[0])
                assert snapshot["queued_messages"][0]["id"] == "START" + "界" * 114 + "e\u0301" + "界" * 120 + "TAIL"
                start = len(output)
                fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 8, 24, 0, 0))
                read_until(lambda data: b"n/p" in visible_text(data[start:]))
                start = len(output)
                os.write(master, b"d")
                read_until(lambda data: b"y yes" in visible_text(data[start:]))
                os.write(master, b"\x1b[B")
                os.write(master, b"n")
            elif paged_destination:
                start = len(output)
                os.write(master, b"n")
                read_until(lambda data: len(data) > start)
                start = len(output)
                os.write(master, b"n")
                read_until(lambda data: b"false" in visible_text(data[start:]))
                start = len(output)
                os.write(master, b"\r")
                read_until(lambda data: b"y confirm" in visible_text(data[start:]))
                start = len(output)
                os.write(master, b"y")
                read_until(lambda data: b"Move confirmed" in visible_text(data[start:]))
            elif paged_move or paged_oversized:
                start = len(output)
                os.write(master, b"y")
                read_until(lambda data: b"Move confirmed" in visible_text(data[start:]))
            elif paged_edit or paged_recover:
                os.write(master, b"x")
                start = len(output)
                os.write(master, b"\r")
                read_until(lambda data: b"y save" in visible_text(data[start:]))
                if paged_recover:
                    subprocess.run([binary, "queue-move", "pty-session", "pty-queued-1", "--end", "--expected-sequence", "3"], env=environment, check=True, capture_output=True)
                    start = len(output)
                    os.write(master, b"y")
                    read_until(lambda data: b"draft retained" in visible_text(data[start:]))
                    start = len(output)
                    os.write(master, b"r")
                    read_until(lambda data: b"return to draft" in visible_text(data[start:]))
                    start = len(output)
                    os.write(master, b"n")
                    read_until(lambda data: b"false" in visible_text(data[start:]))
                    os.write(master, b"\r")
                    start = len(output)
                    os.write(master, b"e")
                    read_until(lambda data: b"Ctrl+J newline" in visible_text(data[start:]))
                    start = len(output)
                    os.write(master, b"\r")
                    read_until(lambda data: b"y save" in visible_text(data[start:]))
                start = len(output)
                os.write(master, b"y")
                read_until(lambda data: b"Edit confirmed" in visible_text(data[start:]))
            elif paged_empty:
                start = len(output)
                os.write(master, b"y")
                read_until(lambda data: b"Removal confirmed" in visible_text(data[start:]))
                start = len(output)
                os.write(master, b"r")
                read_until(lambda data: b"empty" in visible_text(data[start:]) and b"sequence 3" in visible_text(data[start:]))
            else:
                os.write(master, b"n")
                wait_for_quiet()
            if paged_resize:
                fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 24, 80, 0, 0))
                wait_for_quiet()
            start = len(output)
            os.write(master, b"\x1b")
            read_until(lambda data: b"Sessions" in visible_text(data[start:]))
        elif edit_selection or scroll_preview or empty_edit or cancel_selection or uncertain_enqueue or uncertain_create or uncertain_hibernate:
            def send_and_expect(keys, expected):
                start = len(output)
                os.write(master, keys)
                read_until(lambda data: expected in visible_text(data[start:]))

            def send_and_wait_for_update(keys):
                start = len(output)
                os.write(master, keys)
                read_until(lambda data: len(data) > start)

            if uncertain_hibernate:
                send_and_expect(b"h", b"outcome may be uncertain")
                assert len(intercepted_requests) == 1
                send_and_expect(b"h", b"refresh and inspect this session")
                assert len(intercepted_requests) == 1
                send_and_expect(b"r", b"Hibernated")
                assert len(intercepted_requests) == 1
            elif uncertain_create:
                workspace = root / "workspace"
                workspace.mkdir()
                send_and_expect(b"c", b"workspace root")
                send_and_expect(os.fsencode(workspace) + b"\r", b"outcome uncertain")
                assert len(intercepted_requests) == 1
                os.write(master, b"y")
                send_and_expect(b"r", b"essions (2)")
                assert len(intercepted_requests) == 1
                send_and_expect(b"\r", b"duplicate")
                send_and_expect(b"y", b"Created paused session")
                assert len(intercepted_requests) == 2
                assert all(json.loads(request[4:])["payload"]["workspace_path"] == str(workspace) for request in intercepted_requests)
            elif uncertain_enqueue:
                send_and_expect(b"m", b"Message text")
                send_and_wait_for_update(b"pty retry draft")
                send_and_expect(b"\x1b", b"keep editing")
                send_and_wait_for_update(b"n")
                send_and_expect(
                    b"\rask\rplan\rask\rmock\rmock-model\rdefault\r",
                    b"y queue",
                )
                send_and_expect(b"y", b"discard draft")
                assert len(intercepted_requests) == 1
                send_and_expect(b"\x1b", b"keep draft")
                send_and_wait_for_update(b"n")
                os.write(master, b"y")
                send_and_expect(b"r", b"ueued messages (2)")
                assert len(intercepted_requests) == 1
                send_and_expect(b"\r", b"duplicate")
                send_and_expect(b"y", b"15 bytes")
                assert len(intercepted_requests) == 2
            else:
                send_and_expect(b"i", b"Select message to edit")
                send_and_expect(b"\r", b"Ctrl+S selection")
            if edit_selection:
                send_and_expect(b"\x13", b"Edit selection")
                send_and_wait_for_update(b"\x15pty-profile\r")
                for _ in range(5):
                    send_and_wait_for_update(b"\r")
                send_and_wait_for_update(b"\r")
                send_and_wait_for_update(b"y")
            elif scroll_preview:
                send_and_expect(b"\r", b"y save")
                send_and_expect(b"\x1b[6~" * 25 + b"\x1b", b"draft? y discard")
                fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 24, 79, 0, 0))
                wait_for_quiet()
                # Keeping the draft returns to the save prompt. That prompt is
                # not on the discard dialog, and the last line stays visible.
                start = len(output)
                os.write(master, b"n")
                read_until(
                    lambda data, start=start: b"continue editing"
                    in visible_text(data[start:])
                )
                assert b"pty-line-29" in visible_text(output)
                send_and_expect(b"\x1b", b"draft? y discard")
                send_and_wait_for_update(b"y")
            elif empty_edit:
                send_and_expect(b"\x7f" * len("must remain queued") + b"\r", b"message text cannot be empty")
                send_and_wait_for_update(b"x")
                send_and_expect(b"\r", b"y save")
                send_and_expect(b"\x1b", b"draft? y discard")
                send_and_wait_for_update(b"y")
            elif cancel_selection:
                send_and_expect(b"\x13", b"Edit selection")
                send_and_wait_for_update(b"\x15discard-profile\r")
                send_and_wait_for_update(b"\x18")
                send_and_wait_for_update(b"x")
                send_and_expect(b"\r", b"y save")
                send_and_wait_for_update(b"y")
        else:
            os.write(master, b"e")
            read_until(lambda data: b"Event history" in visible_text(data))
            assert b"Created" in visible_text(output)
        os.write(master, b"q")

        def drain_master(timeout):
            remaining = timeout
            while remaining > 0:
                started = time.monotonic()
                readable, _, _ = select.select([master], [], [], remaining)
                remaining -= time.monotonic() - started
                if master not in readable:
                    return
                try:
                    chunk = os.read(master, 65536)
                except OSError:
                    return
                if not chunk:
                    return
                output.extend(chunk)
                remaining = max(remaining, 0.05)

        deadline = time.monotonic() + 12
        assert terminal_session.stdout is not None
        while time.monotonic() < deadline:
            ready, _, _ = select.select(
                [master, terminal_session.stdout], [], [], 0.05
            )
            if terminal_session.stdout in ready:
                # The wrapper prints the exit code after the TUI has already
                # written the alternate-screen restore. Both descriptors can
                # become readable in the same wait, so drain the terminal
                # before leaving this loop.
                drain_master(0.2)
                break
            if master in ready:
                try:
                    output.extend(os.read(master, 65536))
                except OSError:
                    pass
        assert terminal_session.stdout in ready, "q did not exit the TUI"
        tui_returncode = terminal_session.stdout.readline().strip()
        assert tui_returncode == "0", f"TUI exited with {tui_returncode}"
        assert terminal_session.poll() is None, "PTY session ended before terminal inspection"
        assert b"\x1b[?1049h" in output, "TUI did not enter alternate screen"
        assert b"\x1b[?1049l" in output, "TUI did not restore alternate screen"
        assert termios.tcgetattr(slave) == original_terminal, "TUI did not restore terminal modes"
        assert terminal_session.stdin is not None
        terminal_session.stdin.write("\n")
        terminal_session.stdin.flush()
        terminal_session.wait(timeout=5)
        assert terminal_session.returncode == 0, "PTY session helper did not exit cleanly"

        sessions = subprocess.run(
            [binary, "sessions", "--json"],
            env=environment,
            check=True,
            capture_output=True,
            text=True,
        )
        listed_sessions = json.loads(sessions.stdout)
        assert len(listed_sessions) == (3 if uncertain_create else 1)
        original = next(session for session in listed_sessions if session["session_id"] == "pty-session")
        assert original["status"] == ("hibernated" if uncertain_hibernate else "paused")
        assert original["queued_count"] == (21 if timeline else (3 if uncertain_enqueue or paged_destination else (0 if paged_empty else (2 if paged_move or paged_recover or paged_oversized else 1))))
        assert all(session["attached_clients"] == 0 for session in listed_sessions)
        if uncertain_create:
            assert all(session["status"] == "paused" and session["queued_count"] == 0 for session in listed_sessions if session["session_id"] != "pty-session")
        if timeline:
            with sqlite3.connect(carapana_data / "sessions.sqlite3") as connection:
                row = connection.execute("SELECT state_json FROM session_snapshots WHERE session_id = ?", ("pty-session",)).fetchone()
                stored = json.loads(row[0])["queued_messages"]
                assert len(stored) == 21
                assert stored[-1]["id"] == "private-timeline-19"
            snapshot = None
        elif paged_oversized:
            # Full snapshots exceed the IPC frame; inspect the isolated daemon's actual database.
            with sqlite3.connect(carapana_data / "sessions.sqlite3") as connection:
                row = connection.execute("SELECT state_json FROM session_snapshots WHERE session_id = ?", ("pty-session",)).fetchone()
                assert row is not None
                stored = json.loads(row[0])["queued_messages"]
                expected_ids = ["pty-queued-2", "pty-queued-1", "pty-queued-3"] if paged_destination else ["pty-queued-2", "pty-queued-1"]
                assert [item["id"] for item in stored] == expected_ids
                assert stored[1]["text"] == "z" * (1024 * 1024 + 1)
                assert stored[1]["selection"]["model"] == "mock-model"
            snapshot = None
        else:
            snapshot = subprocess.run(
            [binary, "show", "pty-session", "--json"],
            env=environment,
            check=True,
            capture_output=True,
            text=True,
            )
        session = json.loads(snapshot.stdout)["snapshot"] if snapshot is not None else None
        if session is not None:
            assert session.get("active_message") is None
        queued = session["queued_messages"] if session is not None else []
        if not paged_oversized and not timeline:
            assert len(queued) == (3 if uncertain_enqueue or paged_destination else (0 if paged_empty else (2 if paged_move or paged_recover else 1)))
        if uncertain_enqueue:
            assert [entry["text"] for entry in queued[1:]] == ["pty retry draft", "pty retry draft"]
            assert all(
                entry["selection"] == {
                    "profile": "ask", "work": "plan", "autonomy": "ask",
                    "provider": "mock", "model": "mock-model", "variant": "default",
                }
                for entry in queued[1:]
            )
        if not paged_empty and not paged_oversized and not timeline:
            expected_id = "START" + "界" * 114 + "e\u0301" + "界" * 120 + "TAIL" if paged_resize else ("pty-queued-2" if paged_move or paged_recover or paged_destination else "pty-queued-1")
            assert queued[0]["id"] == expected_id
            if paged_move or paged_recover or paged_destination:
                assert queued[1]["id"] == "pty-queued-1"
            if paged_destination:
                assert queued[2]["id"] == "pty-queued-3"
            if paged_recover:
                assert queued[1]["text"] == "must remain queuedx"
            expected_text = "\n".join(f"pty-line-{index:02}" for index in range(30)) if scroll_preview else "must remain queued"
            if cancel_selection or paged_edit:
                expected_text += "x"
            assert queued[0]["text"] == expected_text
            assert queued[0]["selection"]["profile"] == ("pty-profile" if edit_selection else "ask")
        assert daemon.poll() is None, "read-only TUI unexpectedly stopped the daemon"
        print("real PTY startup, read-only view, q exit and terminal restoration: passed")
    finally:
        proxy_stop.set()
        if proxy is not None:
            proxy.close()
            socket_path.unlink(missing_ok=True)
        if terminal_session is not None and terminal_session.poll() is None:
            try:
                os.killpg(terminal_session.pid, signal.SIGTERM)
            except ProcessLookupError:
                pass
            terminal_session.wait(timeout=5)
        if daemon.poll() is None:
            daemon.send_signal(signal.SIGTERM)
            daemon.wait(timeout=5)
        if not (uncertain_enqueue or uncertain_create or uncertain_hibernate):
            assert not socket_path.exists(), "daemon socket remained after shutdown"
        if master is not None:
            os.close(master)
        if slave is not None:
            os.close(slave)
