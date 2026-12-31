use super::*;
use std::{os::unix::fs::PermissionsExt, path::PathBuf};

struct Fixture(PathBuf);
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// What a turn gives when its saves fail while its reply streams.
struct Outcome {
    final_update: Update,
    saved: Transcript,
    /// The turn went on after the failed save.
    went_on: bool,
}

/// Runs a turn whose saves fail with `error` while its reply streams.
/// Example: the agent runs the tests of a project, and the store reports
/// "database is locked" between two parts of the reply.
fn turn_with_failing_saves(error: &str) -> Outcome {
    let fixture = Fixture(std::env::temp_dir().join(format!(
        "monocode-runtime-save-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    )));
    std::fs::create_dir_all(&fixture.0).unwrap();
    let binary = fixture.0.join("mock-provider");
    std::fs::write(
        &binary,
        r#"#!/usr/bin/env python3
import json, os, sys, time
def send(value):
    print(json.dumps(value), flush=True)
def wait_for(name):
    deadline = time.monotonic() + 10
    while not os.path.exists(name):
        assert time.monotonic() < deadline, name + ' never arrived'
        time.sleep(0.01)
def reply(delta):
    send({'method': 'item/agentMessage/delta', 'params': {'itemId': 'reply', 'delta': delta}})
for line in sys.stdin:
    value = json.loads(line)
    method = value.get('method')
    if method == 'initialize':
        send({'id': value['id'], 'result': {}})
    elif method == 'thread/start':
        send({'id': value['id'], 'result': {'thread': {'id': 'thread'}}})
    elif method == 'turn/start':
        send({'id': value['id'], 'result': {'turn': {'id': 'turn'}}})
        wait_for('saves-fail')
        reply('The tests')
        # Wait for longer than the save interval, so that the next text saves.
        time.sleep(1)
        reply(' run')
        wait_for('saves-work')
        reply(' and pass.')
        send({'method': 'turn/completed', 'params': {'turn': {'status': 'completed'}}})
        break
"#,
    )
    .unwrap();
    std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o700)).unwrap();
    let path = fixture.0.join("sessions.db");
    let store = Store::open_monocode(&path).unwrap();
    let summary = store.create("codex", fixture.0.to_str().unwrap()).unwrap();
    let session = summary.id;
    let store = Arc::new(Mutex::new(store));
    let worker_store = store.clone();
    let (updates, receive) = async_channel::bounded(64);
    let (_controls, control_rx) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || {
        run_turn_using(
            TurnInput {
                summary,
                prompt: "Run the tests".into(),
                settings: Settings {
                    text_only: true,
                    ..Default::default()
                },
            },
            control_rx,
            worker_store,
            Arc::new(AtomicBool::new(false)),
            updates,
            |_| Some(binary),
        );
    });
    let other = rusqlite::Connection::open(&path).unwrap();
    let mut went_on = false;
    let final_update = loop {
        let update = receive
            .recv_blocking()
            .expect("Runtime closed before its final update");
        if update.turn_ready {
            // From now on, each save of the session fails.
            other
                .execute_batch(&format!(
                    "CREATE TRIGGER saves_fail BEFORE UPDATE ON sessions
                     BEGIN SELECT RAISE(ABORT, '{error}'); END;"
                ))
                .unwrap();
            std::fs::write(fixture.0.join("saves-fail"), "fail").unwrap();
        }
        if !update.finished && update.rows.iter().any(|row| row.text == "The tests run") {
            // The save before this update failed, and the turn went on.
            let saved = locked(&store).unwrap().load(session).unwrap();
            assert!(
                saved
                    .rows
                    .iter()
                    .all(|row| !row.text.starts_with("The tests"))
            );
            other.execute_batch("DROP TRIGGER saves_fail;").unwrap();
            went_on = true;
            std::fs::write(fixture.0.join("saves-work"), "work").unwrap();
        }
        if update.finished {
            break update;
        }
    };
    worker.join().unwrap();
    let saved = locked(&store).unwrap().load(session).unwrap();
    Outcome {
        final_update,
        saved,
        went_on,
    }
}

#[test]
fn a_busy_database_keeps_the_turn_running_and_a_later_save_writes_its_rows() {
    // The agent runs the tests of a project. While its reply streams, a save
    // fails, because another connection holds the database for longer than
    // the busy timeout. The turn goes on, and its commands keep running. A
    // later save writes the rows that the failed save missed.
    let outcome = turn_with_failing_saves("database is locked");
    assert!(outcome.went_on);
    assert_eq!(outcome.final_update.status, "Ready");
    assert!(outcome.saved.rows.iter().all(|row| row.role != "error"));
    let reply = outcome.saved.rows.last().unwrap();
    assert_eq!(reply.role, "assistant");
    assert_eq!(reply.text, "The tests run and pass.");
}

#[test]
fn another_failed_save_ends_the_turn() {
    // The store reports a disk error while the reply streams. Only a busy
    // database lets the turn go on, so this turn ends and shows the error.
    let outcome = turn_with_failing_saves("disk I/O error");
    assert!(!outcome.went_on);
    assert!(outcome.final_update.status.starts_with("disk I/O error"));
    let error = outcome
        .final_update
        .rows
        .iter()
        .find(|row| row.role == "error")
        .unwrap();
    assert_eq!(error.text, "disk I/O error");
    assert!(
        outcome
            .final_update
            .rows
            .iter()
            .all(|row| !row.text.ends_with("and pass."))
    );
}
