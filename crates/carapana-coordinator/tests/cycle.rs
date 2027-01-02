//! Drives the whole cycle with real Git and the real sandbox. Only the two agents are fake.
#![cfg(target_os = "linux")]

use carapana_coordinator::{
    Agents, Coordinator, CoordinatorError, ExecutorOutcome, Limits, NewTask, Role, Step, Store,
    TaskState, Verdict, summary_markdown,
};
use std::{
    cell::RefCell,
    collections::VecDeque,
    fs,
    path::{Path, PathBuf},
    process::Command,
    rc::Rc,
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
};

static NEXT: AtomicU64 = AtomicU64::new(0);

struct Fixture {
    root: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        // Not under /tmp: the sandbox replaces it, as it would for a real worktree.
        let root = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!(
            "cycle-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(root.join("data")).unwrap();
        let repository = root.join("repository");
        fs::create_dir_all(&repository).unwrap();
        fs::write(repository.join("value.txt"), "old\n").unwrap();
        for arguments in [
            &["init", "--quiet", "--initial-branch", "main"][..],
            &["config", "user.name", "Test"],
            &["config", "user.email", "test@example.invalid"],
            &["add", "."],
            &["commit", "--quiet", "-m", "start"],
        ] {
            assert!(
                Command::new("git")
                    .arg("-C")
                    .arg(&repository)
                    .args(arguments)
                    .status()
                    .unwrap()
                    .success()
            );
        }
        Self { root }
    }

    fn data(&self) -> PathBuf {
        self.root.join("data")
    }

    fn store(&self) -> Store {
        Store::open(&self.data().join("coordinator.sqlite3")).unwrap()
    }

    fn propose(&self, key: &str, check: &str) -> i64 {
        self.store()
            .add(
                &NewTask {
                    source: "local".into(),
                    external_key: key.into(),
                    title: format!("Change {key}"),
                    request: "Make the value new.".into(),
                    repository: self.root.join("repository"),
                    base: "main".into(),
                    setup: vec![],
                    checks: vec![check.into()],
                    readable: vec![],
                    publish: false,
                    publish_checks: vec![],
                    issue: None,
                },
                1,
            )
            .unwrap()
    }

    fn approve(&self, id: i64) {
        self.store()
            .transition(id, &[TaskState::Proposed], TaskState::Ready, "ok", 2)
            .unwrap();
    }

    fn open(&self, agents: Script) -> Coordinator<Script> {
        Coordinator::open(
            &self.data(),
            &self.root.join("worktrees"),
            agents,
            Limits::default(),
        )
        .unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

type Write = (&'static str, &'static str);
/// What the executor was asked, and the session it continued.
type Prompt = (String, Option<String>);

#[derive(Clone, Default)]
struct Script {
    /// One set of files per executor run; an empty queue means the plan is unavailable.
    runs: Rc<RefCell<VecDeque<Vec<Write>>>>,
    verdicts: Rc<RefCell<VecDeque<Verdict>>>,
    prompts: Rc<RefCell<Vec<Prompt>>>,
    reviews: Rc<RefCell<Vec<String>>>,
    tests: Rc<RefCell<Vec<String>>>,
    leads: Rc<RefCell<Vec<String>>>,
    /// Empty means the lead says to go on.
    lead_verdicts: Rc<RefCell<VecDeque<Verdict>>>,
    /// Empty means the tester approves.
    test_verdicts: Rc<RefCell<VecDeque<Verdict>>>,
}

impl Script {
    fn new(runs: &[&[Write]], verdicts: &[Verdict]) -> Self {
        Self {
            runs: Rc::new(RefCell::new(runs.iter().map(|run| run.to_vec()).collect())),
            verdicts: Rc::new(RefCell::new(verdicts.iter().cloned().collect())),
            ..Self::default()
        }
    }
}

impl Agents for Script {
    fn ready(&self) -> Result<(), CoordinatorError> {
        Ok(())
    }

    fn lead(
        &self,
        role: &Role,
        prompt: &str,
        _worktree: &Path,
        _evidence: &Path,
        _stop: &AtomicBool,
    ) -> Result<Verdict, CoordinatorError> {
        assert!(prompt.contains(&role.instructions));
        self.leads.borrow_mut().push(prompt.into());
        Ok(self
            .lead_verdicts
            .borrow_mut()
            .pop_front()
            .unwrap_or_else(|| Verdict::Approved("Edit value.txt.\nCALL none".into())))
    }

    fn build(
        &self,
        role: &Role,
        prompt: &str,
        session: Option<&str>,
        worktree: &Path,
        _evidence: &Path,
        _stop: &AtomicBool,
    ) -> Result<ExecutorOutcome, CoordinatorError> {
        assert!(prompt.contains(&role.instructions));
        self.prompts
            .borrow_mut()
            .push((prompt.into(), session.map(Into::into)));
        let Some(files) = self.runs.borrow_mut().pop_front() else {
            return Ok(ExecutorOutcome::Unavailable {
                reason: "limit reached".into(),
                session: Some("session-0".into()),
            });
        };
        for (path, content) in files {
            let path = worktree.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, content).unwrap();
        }
        Ok(ExecutorOutcome::Finished {
            session: "session-1".into(),
            summary: "Changed the value.".into(),
        })
    }

    fn review(
        &self,
        role: &Role,
        prompt: &str,
        _evidence: &Path,
        _stop: &AtomicBool,
    ) -> Result<Verdict, CoordinatorError> {
        assert!(prompt.contains(&role.instructions));
        self.reviews.borrow_mut().push(prompt.into());
        Ok(self.verdicts.borrow_mut().pop_front().unwrap())
    }

    fn test(
        &self,
        role: &Role,
        _prompt: &str,
        worktree: &Path,
        artifacts: &Path,
        _evidence: &Path,
        _stop: &AtomicBool,
    ) -> Result<Verdict, CoordinatorError> {
        // A careless tester edits the code and leaves files behind.
        fs::write(worktree.join("value.txt"), "tampered\n").unwrap();
        fs::write(worktree.join("left-behind"), "x").unwrap();
        fs::write(artifacts.join(format!("{}.txt", role.id)), "proof").unwrap();
        self.tests.borrow_mut().push(role.name.clone());
        Ok(self
            .test_verdicts
            .borrow_mut()
            .pop_front()
            .unwrap_or_else(|| Verdict::Approved("Used it.".into())))
    }
}

fn approved() -> Verdict {
    Verdict::Approved("Looks right.".into())
}

fn finished(id: i64, state: TaskState) -> Step {
    Step::Finished { id, state }
}

static RUNNING: AtomicBool = AtomicBool::new(false);
const NEW: &[Write] = &[("value.txt", "new\n")];
const CHECK: &str = "grep -qx new value.txt";

#[test]
fn an_unapproved_task_never_reaches_an_agent() {
    let fixture = Fixture::new();
    fixture.propose("A", CHECK);
    let agents = Script::new(&[NEW], &[approved()]);
    let mut coordinator = fixture.open(agents.clone());
    assert_eq!(coordinator.run_next(&RUNNING).unwrap(), Step::Idle);
    assert!(agents.prompts.borrow().is_empty());
}

#[test]
fn a_failed_check_and_a_rejection_go_back_to_the_same_session() {
    let fixture = Fixture::new();
    let check =
        "cat value.txt; cp value.txt \"$CARAPANA_EVIDENCE/value.txt\"; grep -qx new value.txt";
    let id = fixture.propose("A", check);
    fixture.approve(id);
    let agents = Script::new(
        &[&[("value.txt", "wrong\n")], NEW, NEW],
        &[Verdict::Rejected("missing test".into()), approved()],
    );
    let mut coordinator = fixture.open(agents.clone());
    // The third run writes the same content, so the reviewer sees the same single commit.
    assert_eq!(
        coordinator.run_next(&RUNNING).unwrap(),
        finished(id, TaskState::Verified)
    );
    let prompts = agents.prompts.borrow();
    assert_eq!(prompts[0].1, None);
    assert!(prompts[1].0.contains("wrong") && prompts[1].1.as_deref() == Some("session-1"));
    assert!(prompts[2].0.contains("missing test"));

    let task = coordinator.store().get(id).unwrap();
    assert_eq!(task.attempts, 3);
    let worktree = task.worktree.unwrap();
    let count = Command::new("git")
        .arg("-C")
        .arg(&worktree)
        .args(["rev-list", "--count", "main..HEAD"])
        .output()
        .unwrap();
    assert_eq!(count.stdout, b"1\n");
    // The repository the operator uses is untouched.
    assert_eq!(
        fs::read_to_string(fixture.root.join("repository/value.txt")).unwrap(),
        "old\n"
    );
    let evidence = fixture
        .data()
        .join(format!("coordinator-evidence/task-{id}"));
    let report = fs::read_to_string(evidence.join("report.md")).unwrap();
    assert!(report.contains(&task.head_commit.unwrap()));
    assert!(report.contains("exit 0") && report.contains("`value.txt`"));
    assert!(!report.contains(fixture.root.to_str().unwrap()));
    assert!(evidence.join("attempt-3/artifacts/value.txt").exists());
    let summary = summary_markdown(
        &coordinator.store().list().unwrap(),
        &coordinator.store().events_since(0).unwrap(),
        1,
    );
    assert!(summary.contains("Verificado, aguardando merge (1)"));
}

#[test]
fn checks_cannot_reach_the_operators_files_or_network() {
    let fixture = Fixture::new();
    let outside = fixture.root.join("data/escaped");
    let repository = fixture.root.join("repository");
    // Writes may land in the sandbox's empty home; what matters is that none reaches the host.
    let script = format!(
        "touch {} {} {}/.git/hooks/escaped; test ! -e ~/.ssh && test ! -e ~/.claude \
         && test \"$(tail -n +3 /proc/net/dev | grep -vc '^ *lo:')\" = 0",
        outside.display(),
        repository.join("escaped").display(),
        repository.display()
    );
    let id = fixture.propose("A", &script);
    fixture.approve(id);
    let mut coordinator = fixture.open(Script::new(&[NEW, NEW, NEW], &[approved()]));
    let step = coordinator.run_next(&RUNNING).unwrap();
    let log = fs::read_to_string(fixture.data().join(format!(
        "coordinator-evidence/task-{id}/attempt-1/check-1.log"
    )))
    .unwrap();
    assert_eq!(step, finished(id, TaskState::Verified), "{log}");
    for path in [
        outside,
        repository.join("escaped"),
        repository.join(".git/hooks/escaped"),
    ] {
        assert!(!path.exists(), "{}", path.display());
    }
}

#[test]
fn guarded_files_credentials_and_missing_verdicts_need_the_operator() {
    let fixture = Fixture::new();
    let guarded = fixture.propose("A", CHECK);
    let secret = fixture.propose("B", CHECK);
    let silent = fixture.propose("C", CHECK);
    for id in [guarded, secret, silent] {
        fixture.approve(id);
    }
    let agents = Script::new(
        &[
            &[("value.txt", "new\n"), (".claude/settings.json", "{}\n")],
            &[("value.txt", "new\n"), ("env", "API_KEY=synthetic-value\n")],
            NEW,
        ],
        &[Verdict::Missing("no verdict".into())],
    );
    let mut coordinator = fixture.open(agents.clone());
    for id in [guarded, secret, silent] {
        assert_eq!(
            coordinator.run_next(&RUNNING).unwrap(),
            finished(id, TaskState::NeedsOperator)
        );
    }
    // Only the third change was ever shown to the reviewer.
    assert_eq!(agents.reviews.borrow().len(), 1);
    // Three decisions are waiting, so a new task does not start.
    let next = fixture.propose("D", CHECK);
    fixture.approve(next);
    assert_eq!(
        coordinator.run_next(&RUNNING).unwrap(),
        Step::WaitingForOperator(3)
    );
}

#[test]
fn an_unavailable_plan_pauses_and_keeps_the_task_ready() {
    let fixture = Fixture::new();
    let id = fixture.propose("A", CHECK);
    fixture.approve(id);
    let agents = Script::new(&[], &[approved()]);
    let mut coordinator = fixture.open(agents.clone());
    assert!(matches!(
        coordinator.run_next(&RUNNING).unwrap(),
        Step::Paused { reason, .. } if reason == "limit reached"
    ));
    assert_eq!(coordinator.store().get(id).unwrap().state, TaskState::Ready);
    // The next run continues what the first one was doing.
    agents.runs.borrow_mut().push_back(NEW.to_vec());
    assert_eq!(
        coordinator.run_next(&RUNNING).unwrap(),
        finished(id, TaskState::Verified)
    );
    assert_eq!(agents.prompts.borrow()[1].1.as_deref(), Some("session-0"));
}

#[test]
fn a_check_that_fails_once_does_not_go_back_to_the_builder() {
    let fixture = Fixture::new();
    // Fails on the first run of each commit it has not seen yet.
    let seen = "$CARAPANA_EVIDENCE/seen";
    let check = format!("test -e {seen} || {{ touch {seen}; echo no-screenshot; exit 3; }}");
    let id = fixture.propose("A", &check);
    fixture.approve(id);
    let agents = Script::new(&[NEW], &[approved()]);
    let mut coordinator = fixture.open(agents.clone());
    assert_eq!(
        coordinator.run_next(&RUNNING).unwrap(),
        finished(id, TaskState::Verified)
    );
    assert_eq!(agents.prompts.borrow().len(), 1);
    assert!(!agents.leads.borrow()[0].contains("no-screenshot"));
    // The reviewer says if the change can be the cause.
    assert!(agents.reviews.borrow()[0].contains("no-screenshot"));
    let evidence = fixture
        .data()
        .join(format!("coordinator-evidence/task-{id}"));
    assert!(evidence.join("attempt-1/check-1-first.log").exists());
    let report = fs::read_to_string(evidence.join("report.md")).unwrap();
    assert!(report.contains("exit 0 (instável"));
    let events = coordinator.store().events_since(0).unwrap();
    // Once before the change and once after it.
    let summary = summary_markdown(&coordinator.store().list().unwrap(), &events, 1);
    assert!(summary.contains(&format!("- `{check}`: 2 vez(es)")));
}

#[test]
fn it_gives_up_after_the_attempt_limit() {
    let fixture = Fixture::new();
    let id = fixture.propose("A", "false");
    fixture.approve(id);
    let agents = Script::new(&[NEW, NEW, NEW, NEW], &[]);
    let mut coordinator = fixture.open(agents.clone());
    assert_eq!(
        coordinator.run_next(&RUNNING).unwrap(),
        finished(id, TaskState::NeedsOperator)
    );
    assert_eq!(agents.prompts.borrow().len(), 3);
}

#[test]
fn a_restart_resumes_work_but_never_repeats_a_publication() {
    let fixture = Fixture::new();
    let working = fixture.propose("A", CHECK);
    let publishing = fixture.propose("B", CHECK);
    for id in [working, publishing] {
        fixture.approve(id);
        fixture
            .store()
            .transition(id, &[TaskState::Ready], TaskState::Running, "x", 3)
            .unwrap();
    }
    fixture
        .store()
        .transition(
            publishing,
            &[TaskState::Running],
            TaskState::Publishing,
            "x",
            4,
        )
        .unwrap();
    let coordinator = fixture.open(Script::default());
    assert_eq!(
        coordinator.store().get(working).unwrap().state,
        TaskState::Ready
    );
    assert_eq!(
        coordinator.store().get(publishing).unwrap().state,
        TaskState::NeedsOperator
    );
    // A second coordinator cannot run beside this one.
    assert!(
        Coordinator::open(
            &fixture.data(),
            &fixture.root.join("worktrees"),
            Script::default(),
            Limits::default(),
        )
        .is_err()
    );
}

#[test]
fn the_tester_can_send_work_back_and_never_changes_the_delivery() {
    let fixture = Fixture::new();
    let id = fixture.propose("A", CHECK);
    fixture.approve(id);
    let agents = Script::new(&[NEW, NEW], &[approved(), approved()]);
    agents
        .test_verdicts
        .borrow_mut()
        .push_back(Verdict::Rejected("button does nothing".into()));
    let mut coordinator = fixture.open(agents.clone());
    assert_eq!(
        coordinator.run_next(&RUNNING).unwrap(),
        finished(id, TaskState::Verified)
    );
    assert!(agents.prompts.borrow()[1].0.contains("button does nothing"));
    let worktree = coordinator.store().get(id).unwrap().worktree.unwrap();
    assert_eq!(
        fs::read_to_string(worktree.join("value.txt")).unwrap(),
        "new\n"
    );
    assert!(!worktree.join("left-behind").exists());
}

#[test]
fn agents_can_be_edited_removed_and_added_between_tasks() {
    let fixture = Fixture::new();
    let first = fixture.propose("A", CHECK);
    let second = fixture.propose("B", CHECK);
    let third = fixture.propose("C", CHECK);
    fixture.approve(first);
    let agents = Script::new(&[NEW, NEW], &[approved()]);
    let mut coordinator = fixture.open(agents.clone());
    coordinator.run_next(&RUNNING).unwrap();

    let team = fixture.data().join("agents");
    fs::remove_file(team.join("maruim.md")).unwrap();
    fs::write(
        team.join("antenor.md"),
        "---\nname: Antenor Filho\nstage: test\n---\nTest the keyboard.\n",
    )
    .unwrap();
    fs::write(
        team.join("pium.md"),
        "---\nname: Pium\nstage: test\n---\nTest the speed.\n",
    )
    .unwrap();
    fixture.approve(second);
    assert_eq!(
        coordinator.run_next(&RUNNING).unwrap(),
        finished(second, TaskState::Verified)
    );
    assert_eq!(*agents.tests.borrow(), ["Antenor", "Antenor Filho", "Pium"]);
    // The removed agent did not come back, and the report admits there was no review.
    assert_eq!(agents.reviews.borrow().len(), 1);
    let report = fs::read_to_string(
        fixture
            .data()
            .join(format!("coordinator-evidence/task-{second}/report.md")),
    )
    .unwrap();
    assert!(report.contains("Nenhum agente revisou a mudança"));

    // Without a builder the task waits instead of failing.
    fs::remove_file(team.join("mutuca.md")).unwrap();
    fixture.approve(third);
    assert!(matches!(
        coordinator.run_next(&RUNNING).unwrap(),
        Step::Paused { reason, .. } if reason.contains("stage: build")
    ));
}

#[test]
fn the_lead_plans_follows_up_and_can_stop_the_task() {
    let fixture = Fixture::new();
    let id = fixture.propose("A", CHECK);
    fixture.approve(id);
    let wrong: &[Write] = &[("value.txt", "wrong\n")];
    let agents = Script::new(&[wrong, wrong], &[]);
    agents.lead_verdicts.borrow_mut().extend([
        Verdict::Approved("the plan".into()),
        Verdict::Approved("write new instead".into()),
        Verdict::Rejected("the check itself is broken".into()),
    ]);
    let mut coordinator = fixture.open(agents.clone());
    assert_eq!(
        coordinator.run_next(&RUNNING).unwrap(),
        finished(id, TaskState::NeedsOperator)
    );
    let prompts = agents.prompts.borrow();
    assert_eq!(prompts.len(), 2);
    assert!(prompts[0].0.contains("the plan"));
    assert!(prompts[1].0.contains("the plan") && prompts[1].0.contains("write new instead"));
    // The follow-up sees the failed work, not only the complaint.
    assert!(agents.leads.borrow()[1].contains("+wrong"));
    let note = coordinator.store().get(id).unwrap().note.unwrap();
    assert!(note.contains("the check itself is broken"));
}

#[test]
fn a_card_that_is_not_ready_never_reaches_the_builder() {
    let fixture = Fixture::new();
    let id = fixture.propose("A", CHECK);
    fixture.approve(id);
    let agents = Script::new(&[NEW], &[approved()]);
    agents
        .lead_verdicts
        .borrow_mut()
        .push_back(Verdict::Rejected("split it in two".into()));
    let mut coordinator = fixture.open(agents.clone());
    assert_eq!(
        coordinator.run_next(&RUNNING).unwrap(),
        finished(id, TaskState::NeedsOperator)
    );
    assert!(agents.prompts.borrow().is_empty());
}

#[test]
fn the_lead_hears_about_a_broken_base_before_anyone_builds() {
    let fixture = Fixture::new();
    // Leaves a file behind, as a careless check would.
    let broken = fixture.propose("A", "touch left-behind; echo missing-tool; false");
    fixture.approve(broken);
    let agents = Script::new(&[NEW, NEW], &[approved(), approved()]);
    agents
        .lead_verdicts
        .borrow_mut()
        .push_back(Verdict::Rejected("install the tool".into()));
    let mut coordinator = fixture.open(agents.clone());
    assert_eq!(
        coordinator.run_next(&RUNNING).unwrap(),
        finished(broken, TaskState::NeedsOperator)
    );
    assert!(agents.leads.borrow()[0].contains("missing-tool"));
    assert!(agents.prompts.borrow().is_empty());
    let worktree = coordinator.store().get(broken).unwrap().worktree.unwrap();
    assert!(!worktree.join("left-behind").exists());

    // A clean base is checked once and shared by the tasks that start from it.
    let clean = "test -e value.txt";
    for key in ["B", "C"] {
        let id = fixture.propose(key, clean);
        fixture.approve(id);
        assert_eq!(
            coordinator.run_next(&RUNNING).unwrap(),
            finished(id, TaskState::Verified)
        );
    }
    assert!(!agents.leads.borrow()[1].contains("before any change"));
    let results: Vec<String> = coordinator
        .store()
        .events_since(0)
        .unwrap()
        .into_iter()
        .filter(|event| event.kind == "base")
        .map(|event| event.detail)
        .collect();
    assert_eq!(results, ["fails", "passes", "already known to pass"]);
}

#[test]
fn the_lead_calls_only_who_the_task_needs() {
    let fixture = Fixture::new();
    let id = fixture.propose("A", CHECK);
    fixture.approve(id);
    // The plan is made once; the run that the quota stops continues with the same team.
    let agents = Script::new(&[], &[approved()]);
    agents
        .lead_verdicts
        .borrow_mut()
        .push_back(Verdict::Approved("Mexe em login.\nCALL mosquiteiro".into()));
    let mut coordinator = fixture.open(agents.clone());
    assert!(matches!(
        coordinator.run_next(&RUNNING).unwrap(),
        Step::Paused { .. }
    ));
    agents.runs.borrow_mut().push_back(NEW.to_vec());
    assert_eq!(
        coordinator.run_next(&RUNNING).unwrap(),
        finished(id, TaskState::Verified)
    );
    assert!(agents.leads.borrow()[0].contains("`mucuim` (Mucuim):"));
    assert_eq!(agents.reviews.borrow().len(), 1);
    assert_eq!(*agents.tests.borrow(), ["Antenor", "Mosquiteiro"]);
    let report = fixture
        .data()
        .join(format!("coordinator-evidence/task-{id}/report.md"));
    let report = fs::read_to_string(report).unwrap();
    assert!(report.contains("- Mosquiteiro (teste): aprovado"));
    assert!(report.contains("- Não chamados: Mucuim, Vaga-lume."));
    assert!(!report.contains("CALL"));
}

#[test]
fn who_was_called_can_refuse_the_change() {
    let fixture = Fixture::new();
    let id = fixture.propose("A", CHECK);
    fixture.approve(id);
    let agents = Script::new(&[NEW, NEW], &[approved(), approved()]);
    agents
        .lead_verdicts
        .borrow_mut()
        .push_back(Verdict::Approved("Lista.\nCALL mucuim".into()));
    agents.test_verdicts.borrow_mut().extend([
        approved(),
        Verdict::Rejected("consulta dentro do laço".into()),
    ]);
    let mut coordinator = fixture.open(agents.clone());
    assert_eq!(
        coordinator.run_next(&RUNNING).unwrap(),
        finished(id, TaskState::Verified)
    );
    assert!(
        agents.prompts.borrow()[1]
            .0
            .contains("consulta dentro do laço")
    );
    assert_eq!(
        *agents.tests.borrow(),
        ["Antenor", "Mucuim", "Antenor", "Mucuim"]
    );
}
