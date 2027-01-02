use carapana_coordinator::{
    Audience, ClaudeExecutor, Coordinator, ExternalAgents, Home, Limits, NewTask, OpenCodeReviewer,
    Step, Store, Task, TaskState, ask, load_roles, research, restore_default_roles,
    summary_markdown, write_news,
};
use carapana_storage::user_data_directory;
use clap::{Args, Subcommand, ValueEnum};
use std::{
    error::Error,
    fs,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const DAY_MS: i64 = 24 * 60 * 60 * 1000;

#[derive(Subcommand)]
pub(crate) enum WorkCommands {
    /// Propose a task. Nothing runs until you approve it.
    Add(Box<AddTask>),
    /// Give an idea or a report to an intake agent, which proposes tasks. Nothing starts.
    Ask(AskAgent),
    /// Accept a proposed task so an agent may start it.
    Approve { id: i64 },
    /// List tasks and what each one is waiting for.
    List,
    /// Show one task, including where its evidence is.
    Show { id: i64 },
    /// List the agents and the documents that define them. Edit, remove or add documents freely.
    Agents {
        /// Write back the default agents that are missing.
        #[arg(long)]
        restore: bool,
    },
    /// Work on approved tasks, one at a time.
    Run(RunTasks),
    /// Send a task that needed you back to the agent, optionally with guidance.
    Retry {
        id: i64,
        #[arg(long)]
        message: Option<String>,
    },
    /// Record that you merged a verified task.
    Delivered { id: i64 },
    /// Ask an agent if an idea is worth building. It creates no task.
    Research {
        idea: String,
        /// A repository that already has a task.
        #[arg(long, value_name = "PATH")]
        repo: PathBuf,
    },
    /// Record that a delivered task is in production, so the news can tell customers.
    Live {
        id: i64,
        /// It is not in production any more.
        #[arg(long)]
        undo: bool,
    },
    /// Ask an agent to tell what was delivered. Nothing is sent to anyone.
    News {
        /// Who will read it: technical, team or customers.
        #[arg(long, value_enum, default_value = "team")]
        to: Reader,
        #[arg(long, default_value_t = 7, value_parser = clap::value_parser!(u32).range(1..=3660))]
        days: u32,
        /// Only this repository.
        #[arg(long, value_name = "PATH")]
        repo: Option<PathBuf>,
    },
    /// Drop a task. Its worktree and evidence stay on disk.
    Cancel { id: i64 },
    /// Summarize recent work as Markdown.
    Report {
        #[arg(long, default_value_t = 1, value_parser = clap::value_parser!(u32).range(1..=3660))]
        days: u32,
    },
}

#[derive(Clone, Copy, ValueEnum)]
pub(crate) enum Reader {
    Technical,
    Team,
    Customers,
}

#[derive(Args)]
pub(crate) struct AddTask {
    #[arg(long, value_name = "PATH")]
    repo: PathBuf,
    /// Branch, tag or commit to start from.
    #[arg(long, default_value = "main")]
    base: String,
    /// The key in the tracker the task came from.
    #[arg(long)]
    key: String,
    #[arg(long, default_value = "local")]
    source: String,
    #[arg(long)]
    title: String,
    /// File describing what must be delivered.
    #[arg(long, value_name = "PATH")]
    request: PathBuf,
    /// Command that must succeed, isolated and without network. Repeat for each one.
    #[arg(long = "check", required = true, value_name = "COMMAND")]
    checks: Vec<String>,
    /// Command that prepares the worktree, isolated but with network. Repeat for each one.
    #[arg(long, value_name = "COMMAND")]
    setup: Vec<String>,
    /// Extra path those isolated commands may read.
    #[arg(long = "readable", value_name = "PATH")]
    readable: Vec<PathBuf>,
    /// Push the branch and open a pull request after verification.
    #[arg(long)]
    pull_request: bool,
    /// Command that receives a file with the text to publish and must accept it.
    #[arg(
        long = "publish-check",
        value_name = "COMMAND",
        requires = "pull_request"
    )]
    publish_checks: Vec<String>,
}

#[derive(Args)]
pub(crate) struct AskAgent {
    /// The agent's document name without `.md`, such as `dona-zuzu`.
    agent: String,
    /// The idea or report. Use `--file` for a long one.
    #[arg(required_unless_present = "file", conflicts_with = "file")]
    message: Option<String>,
    #[arg(long, value_name = "PATH")]
    file: Option<PathBuf>,
    /// Task whose repository, setup and checks the new ones copy.
    #[arg(long, value_name = "ID")]
    like: i64,
}

#[derive(Args)]
pub(crate) struct RunTasks {
    /// Keep running and wait for new approved tasks.
    #[arg(long)]
    follow: bool,
    /// Domain the executor's shell may reach. Repeat for each one.
    #[arg(long = "allow-domain", value_name = "DOMAIN")]
    allowed_domains: Vec<String>,
    /// Where task worktrees are created.
    #[arg(long, value_name = "PATH")]
    worktrees: PathBuf,
    #[arg(long, default_value_t = 3, value_parser = clap::value_parser!(u32).range(1..=10))]
    attempts: u32,
    /// Stop starting tasks when this many wait for you.
    #[arg(long, default_value_t = 3)]
    max_waiting: usize,
}

pub(crate) fn run(command: WorkCommands) -> Result<(), Box<dyn Error>> {
    let data = user_data_directory()?;
    let open = || Store::open(&data.join("coordinator.sqlite3"));
    match command {
        WorkCommands::Add(add) => {
            let spec = NewTask {
                source: add.source,
                external_key: add.key,
                title: add.title,
                request: fs::read_to_string(&add.request)?,
                repository: add.repo.canonicalize()?,
                base: add.base,
                setup: add.setup,
                checks: add.checks,
                readable: add
                    .readable
                    .iter()
                    .map(|path| path.canonicalize())
                    .collect::<Result<_, _>>()?,
                publish: add.pull_request,
                publish_checks: add.publish_checks,
                issue: None,
            };
            let id = open()?.add(&spec, now_ms()?)?;
            println!("Task {id} proposed. Approve it with `carapanan work approve {id}`.");
        }
        WorkCommands::Ask(options) => {
            let roles = load_roles(&data.join("agents"))?;
            let role = roles
                .iter()
                .find(|role| role.id == options.agent)
                .ok_or("no such agent; see `carapanan work agents`")?;
            let message = match (options.message, options.file) {
                (Some(message), _) => message,
                (None, Some(path)) => fs::read_to_string(path)?,
                (None, None) => return Err("give a message or `--file`".into()),
            };
            let claude = ClaudeExecutor {
                program: "claude".into(),
                timeout: Duration::from_secs(15 * 60),
                allowed_domains: vec![],
            };
            let stop = stop_on_signal()?;
            let mut store = open()?;
            let like = store.get(options.like)?.spec;
            let intake = ask(&claude, &mut store, &data, role, &message, &like, &stop)?;
            println!("{}: {}", role.name, intake.answer);
            if let Some(reply) = intake.reply {
                println!("\nDraft reply, not sent:\n\n{reply}");
            }
            for id in intake.tasks {
                println!();
                print_line(&store.get(id)?);
                println!("Read it with `carapanan work show {id}` before approving.");
            }
            println!("\nEvidence: {}", intake.evidence.display());
        }
        WorkCommands::Approve { id } => {
            open()?.transition(
                id,
                &[TaskState::Proposed],
                TaskState::Ready,
                "approved by the operator",
                now_ms()?,
            )?;
            println!("Task {id} is ready.");
        }
        WorkCommands::List => {
            for task in open()?.list()? {
                print_line(&task);
            }
        }
        WorkCommands::Show { id } => {
            let task = open()?.get(id)?;
            print_line(&task);
            println!("Source: {} {}", task.spec.source, task.spec.external_key);
            println!("\n{}\n", task.spec.request.trim());
            println!("Attempts: {}", task.attempts);
            for (name, value) in [
                ("Branch", task.branch.clone()),
                (
                    "Worktree",
                    task.worktree
                        .as_ref()
                        .map(|path| path.display().to_string()),
                ),
                ("Commit", task.head_commit.clone()),
                ("Pull request", task.pull_request.clone()),
            ] {
                if let Some(value) = value {
                    println!("{name}: {value}");
                }
            }
            println!(
                "Evidence: {}",
                data.join("coordinator-evidence")
                    .join(format!("task-{id}"))
                    .display()
            );
        }
        WorkCommands::Agents { restore } => {
            let directory = data.join("agents");
            if restore {
                restore_default_roles(&directory)?;
            }
            for role in load_roles(&directory)? {
                let model = role
                    .model
                    .map(|model| format!(", {model}"))
                    .unwrap_or_default();
                let when = role
                    .when
                    .map(|when| format!("\n    When needed: {when}"))
                    .unwrap_or_default();
                println!(
                    "{} [{}{model}] {}.md{when}",
                    role.name,
                    role.stage.as_str(),
                    role.id
                );
            }
            println!("Documents: {}", directory.display());
        }
        WorkCommands::Run(options) => run_tasks(options, &data)?,
        WorkCommands::Retry { id, message } => {
            let mut store = open()?;
            if store.get(id)?.pull_request.is_some() {
                return Err("this task already has a pull request; continue the work there".into());
            }
            store.transition(
                id,
                &[TaskState::NeedsOperator, TaskState::Verified],
                TaskState::Proposed,
                "sent back by the operator",
                now_ms()?,
            )?;
            // The guidance is in place before a running coordinator can pick the task up.
            if let Some(message) = message {
                let directory = data.join("coordinator-evidence").join(format!("task-{id}"));
                fs::create_dir_all(&directory)?;
                fs::write(
                    directory.join("feedback.md"),
                    format!("The operator says:\n\n{message}\n"),
                )?;
            }
            store.transition(
                id,
                &[TaskState::Proposed],
                TaskState::Ready,
                "approved by the operator",
                now_ms()?,
            )?;
            println!("Task {id} is ready again.");
        }
        WorkCommands::Delivered { id } => {
            open()?.transition(
                id,
                &[TaskState::Verified],
                TaskState::Delivered,
                "merged by the operator",
                now_ms()?,
            )?;
            println!("Task {id} delivered.");
        }
        WorkCommands::Research { idea, repo } => {
            println!(
                "{}",
                research(&Home::new(data)?, &repo.canonicalize()?, &idea)?
            );
        }
        WorkCommands::Live { id, undo } => {
            if !open()?.set_live(id, !undo, now_ms()?)? {
                return Err(
                    "nothing changed: the task is not delivered, or it was already so".into(),
                );
            }
            println!("Task {id} is {}.", if undo { "not live" } else { "live" });
        }
        WorkCommands::News { to, days, repo } => {
            let audience = match to {
                Reader::Technical => Audience::Technical,
                Reader::Team => Audience::Team,
                Reader::Customers => Audience::Customers,
            };
            let repo = repo.map(|repo| repo.canonicalize()).transpose()?;
            let home = Home::new(data)?;
            let news = write_news(&home, audience, repo.as_deref(), days)?;
            if !news.withheld.is_empty() {
                eprintln!(
                    "Left out, they seem to hold a credential: {:?}",
                    news.withheld
                );
            }
            println!("{}", news.text);
        }
        WorkCommands::Cancel { id } => {
            open()?.transition(
                id,
                &[
                    TaskState::Proposed,
                    TaskState::Ready,
                    TaskState::NeedsOperator,
                    TaskState::Verified,
                ],
                TaskState::Cancelled,
                "cancelled by the operator",
                now_ms()?,
            )?;
            println!("Task {id} cancelled.");
        }
        WorkCommands::Report { days } => {
            let store = open()?;
            let since = now_ms()? - i64::from(days) * DAY_MS;
            print!(
                "{}",
                summary_markdown(&store.list()?, &store.events_since(since)?, days)
            );
        }
    }
    Ok(())
}

fn run_tasks(options: RunTasks, data: &std::path::Path) -> Result<(), Box<dyn Error>> {
    let agents = ExternalAgents {
        claude: ClaudeExecutor {
            program: "claude".into(),
            // A large task plus the checks of a large repository.
            timeout: Duration::from_secs(3 * 60 * 60),
            allowed_domains: options.allowed_domains,
        },
        reviewer: OpenCodeReviewer {
            program: "opencode".into(),
            timeout: Duration::from_secs(15 * 60),
        },
    };
    let limits = Limits {
        attempts: options.attempts,
        waiting: options.max_waiting,
        ..Limits::default()
    };
    let stop = stop_on_signal()?;
    let mut coordinator = Coordinator::open(data, &options.worktrees, agents, limits)?;
    let mut last = None;
    while !stop.load(Ordering::Acquire) {
        let step = coordinator.run_next(&stop)?;
        // While following, an unchanged wait is not news.
        if last.as_ref() != Some(&step) {
            println!("{}", describe(&step));
        }
        let progressed = matches!(step, Step::Finished { .. });
        last = Some(step);
        if progressed {
            continue;
        }
        if !options.follow {
            break;
        }
        // Quota and sign-in problems do not clear in seconds.
        let wait = if matches!(last, Some(Step::Paused { .. })) {
            15 * 60
        } else {
            5
        };
        for _ in 0..wait {
            if stop.load(Ordering::Acquire) {
                break;
            }
            thread::sleep(Duration::from_secs(1));
        }
    }
    Ok(())
}

fn stop_on_signal() -> Result<Arc<AtomicBool>, Box<dyn Error>> {
    let stop = Arc::new(AtomicBool::new(false));
    signal_hook::flag::register(signal_hook::consts::SIGINT, Arc::clone(&stop))?;
    signal_hook::flag::register(signal_hook::consts::SIGTERM, Arc::clone(&stop))?;
    Ok(stop)
}

fn describe(step: &Step) -> String {
    match step {
        Step::Idle => "No approved task is ready.".into(),
        Step::WaitingForOperator(count) => {
            format!("{count} task(s) wait for you; no new task starts until you decide.")
        }
        Step::Paused { id, reason } => format!("Paused before finishing task {id}: {reason}"),
        Step::Interrupted(id) => format!("Task {id} interrupted; it stays ready."),
        Step::Finished { id, state } => format!("Task {id}: {}", state.as_str()),
    }
}

fn print_line(task: &Task) {
    let note = task
        .note
        .as_deref()
        .map(|note| format!(" — {note}"))
        .unwrap_or_default();
    println!(
        "#{} [{}] {}{note}",
        task.id,
        task.state.as_str(),
        task.spec.title
    );
}

pub(crate) fn now_ms() -> Result<i64, Box<dyn Error>> {
    Ok(i64::try_from(
        SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis(),
    )?)
}
