use crate::{
    CoordinatorError,
    chat::session_file,
    process::{self, Ending},
    role::Role,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::AtomicBool,
    time::Duration,
};

/// Credentials that would silently replace the operator's plan with metered billing.
const BILLED_CREDENTIALS: [&str; 7] = [
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_AUTH_TOKEN",
    "ANTHROPIC_BASE_URL",
    "CLAUDE_CODE_USE_BEDROCK",
    "CLAUDE_CODE_USE_VERTEX",
    "CLAUDE_CODE_USE_FOUNDRY",
    "CLAUDE_CODE_OAUTH_TOKEN",
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExecutorOutcome {
    Finished {
        session: String,
        summary: String,
    },
    /// The agent could not work: sign-in, quota, timeout. Retrying now would not help.
    Unavailable {
        reason: String,
        /// What it had already done continues from here, if it started at all.
        session: Option<String>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    Approved(String),
    Rejected(String),
    /// No valid verdict. This never counts as approval.
    Missing(String),
    /// The agent could not work: sign-in, quota, timeout. Retrying now would not help.
    Unavailable(String),
}

/// The external agents a task needs. Tests replace them.
pub trait Agents {
    fn ready(&self) -> Result<(), CoordinatorError>;

    /// Decide whether work should go on. Can read the worktree and nothing else.
    fn lead(
        &self,
        role: &Role,
        prompt: &str,
        worktree: &Path,
        evidence: &Path,
        stop: &AtomicBool,
    ) -> Result<Verdict, CoordinatorError>;

    /// Change the worktree.
    fn build(
        &self,
        role: &Role,
        prompt: &str,
        session: Option<&str>,
        worktree: &Path,
        evidence: &Path,
        stop: &AtomicBool,
    ) -> Result<ExecutorOutcome, CoordinatorError>;

    /// Judge a prompt, with no access to files or commands.
    fn review(
        &self,
        role: &Role,
        prompt: &str,
        evidence: &Path,
        stop: &AtomicBool,
    ) -> Result<Verdict, CoordinatorError>;

    /// Use the program in the worktree and leave evidence in `artifacts`.
    fn test(
        &self,
        role: &Role,
        prompt: &str,
        worktree: &Path,
        artifacts: &Path,
        evidence: &Path,
        stop: &AtomicBool,
    ) -> Result<Verdict, CoordinatorError>;
}

/// What one Claude Code run may do besides reading the worktree.
#[derive(Clone, Copy)]
enum Access<'a> {
    /// Only think and answer.
    Nothing,
    /// Search the web and nothing else. It cannot open an address, so no page can receive what the
    /// agent knows: Claude Code tells it the operator's email.
    Search,
    Read,
    /// Read, and answer with a `Proposal`.
    Propose,
    Edit,
    /// Edit, and also leave files in this directory.
    Collect(&'a Path),
}

/// The unmodified Claude Code binary, signed in by the operator with `claude auth login`.
/// Its credential is never read, stored or forwarded here.
#[derive(Clone, Debug)]
pub struct ClaudeExecutor {
    pub program: String,
    pub timeout: Duration,
    /// Domains the agent's shell may reach, such as package registries.
    pub allowed_domains: Vec<String>,
}

impl ClaudeExecutor {
    pub(crate) fn command(&self) -> Command {
        let mut command = Command::new(&self.program);
        for name in BILLED_CREDENTIALS {
            command.env_remove(name);
        }
        command
    }

    /// Refuse to start without a plan sign-in.
    pub fn ready(&self) -> Result<(), CoordinatorError> {
        let output = self
            .command()
            .args(["auth", "status", "--json"])
            .output()
            .map_err(|error| {
                CoordinatorError::refused(format!("could not start {}: {error}", self.program))
            })?;
        let status: Value = serde_json::from_slice(&output.stdout).unwrap_or(Value::Null);
        if status["loggedIn"] != true || status["authMethod"] != "claude.ai" {
            return Err(CoordinatorError::refused(
                "Claude Code is not signed in with a Claude plan; run `claude auth login`",
            ));
        }
        Ok(())
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "each value names one input of the run"
    )]
    fn execute(
        &self,
        role: &Role,
        prompt: &str,
        session: Option<&str>,
        worktree: &Path,
        access: Access<'_>,
        evidence: &Path,
        stop: &AtomicBool,
    ) -> Result<ExecutorOutcome, CoordinatorError> {
        let input = evidence.join(format!("{}-prompt.md", role.id));
        std::fs::write(&input, prompt)?;
        let settings = json!({
            "sandbox": {
                "enabled": true,
                "failIfUnavailable": true,
                "allowUnsandboxedCommands": false,
                "autoAllowBashIfSandboxed": true,
                "network": { "allowedDomains": self.allowed_domains },
            }
        });
        let mut command = self.command();
        command
            .current_dir(worktree)
            .args(["--print", "--output-format", "json"])
            .args(["--permission-mode", "acceptEdits"])
            // Hooks, settings and MCP servers in the repository are not loaded.
            .args([
                "--setting-sources",
                "",
                "--strict-mcp-config",
                "--no-chrome",
            ])
            .arg("--settings")
            .arg(settings.to_string())
            // A background command that ends after the answer makes the agent speak again, and that
            // last message would replace the full report.
            .env("CLAUDE_CODE_DISABLE_BACKGROUND_TASKS", "1");
        if let Some(model) = &role.model {
            command.args(["--model", model]);
        }
        // Named before it starts, because a run that is cut short answers nothing. A run that never
        // started left no file, and resuming it would fail forever.
        let resumed = session.filter(|session| {
            claude_home().is_some_and(|home| session_file(&home, session).is_some())
        });
        let session = match resumed {
            Some(session) => {
                command.args(["--resume", session]);
                session.to_owned()
            }
            None => {
                let session = random_session()?;
                command.args(["--session-id", &session]);
                session
            }
        };
        match access {
            Access::Nothing => {
                command.args(["--tools", ""]);
            }
            Access::Search => {
                command.args(["--tools", "WebSearch", "--allowedTools", "WebSearch"]);
            }
            Access::Read => {
                command.args(["--tools", "Read,Grep,Glob"]);
            }
            Access::Propose => {
                command
                    .args(["--tools", "Read,Grep,Glob", "--json-schema"])
                    .arg(proposal_schema().to_string());
            }
            Access::Edit => {}
            Access::Collect(artifacts) => {
                command
                    .arg("--add-dir")
                    .arg(artifacts)
                    .env("CARAPANA_EVIDENCE", artifacts);
            }
        }
        let stdout = evidence.join(format!("{}.json", role.id));
        let stderr = evidence.join(format!("{}.stderr.log", role.id));
        let ending = process::run(
            &mut command,
            Some(&input),
            &stdout,
            &stderr,
            self.timeout,
            stop,
        )?;
        Ok(read_claude_result(
            ending,
            &std::fs::read(&stdout)?,
            session,
        ))
    }

    pub(crate) fn propose(
        &self,
        role: &Role,
        prompt: &str,
        source: &Path,
        evidence: &Path,
        stop: &AtomicBool,
    ) -> Result<Proposal, CoordinatorError> {
        if let ExecutorOutcome::Unavailable { reason, .. } =
            self.execute(role, prompt, None, source, Access::Propose, evidence, stop)?
        {
            return Err(CoordinatorError::refused(reason));
        }
        let output = std::fs::read(evidence.join(format!("{}.json", role.id)))?;
        read_proposal(&output)
    }

    /// A run without tools that answers with a text.
    pub(crate) fn write(
        &self,
        role: &Role,
        prompt: &str,
        evidence: &Path,
        stop: &AtomicBool,
    ) -> Result<String, CoordinatorError> {
        let empty = evidence.join("empty");
        std::fs::create_dir_all(&empty)?;
        self.answer(role, prompt, &empty, Access::Nothing, evidence, stop)
    }

    /// A run that searches the web, sees no file and answers with a text.
    pub(crate) fn search(
        &self,
        role: &Role,
        prompt: &str,
        evidence: &Path,
        stop: &AtomicBool,
    ) -> Result<String, CoordinatorError> {
        let empty = evidence.join("empty");
        std::fs::create_dir_all(&empty)?;
        self.answer(role, prompt, &empty, Access::Search, evidence, stop)
    }

    /// A run that reads a directory and answers with a text.
    pub(crate) fn read(
        &self,
        role: &Role,
        prompt: &str,
        source: &Path,
        evidence: &Path,
        stop: &AtomicBool,
    ) -> Result<String, CoordinatorError> {
        self.answer(role, prompt, source, Access::Read, evidence, stop)
    }

    fn answer(
        &self,
        role: &Role,
        prompt: &str,
        directory: &Path,
        access: Access<'_>,
        evidence: &Path,
        stop: &AtomicBool,
    ) -> Result<String, CoordinatorError> {
        match self.execute(role, prompt, None, directory, access, evidence, stop)? {
            ExecutorOutcome::Finished { summary, .. } if !summary.trim().is_empty() => Ok(summary),
            ExecutorOutcome::Finished { .. } => {
                Err(CoordinatorError::refused("o agente não escreveu nada"))
            }
            ExecutorOutcome::Unavailable { reason, .. } => Err(CoordinatorError::refused(reason)),
        }
    }

    /// A run that ends in a verdict. Always a new session: it must not inherit the builder's
    /// reasoning.
    fn judge(
        &self,
        role: &Role,
        prompt: &str,
        worktree: &Path,
        access: Access<'_>,
        evidence: &Path,
        stop: &AtomicBool,
    ) -> Result<Verdict, CoordinatorError> {
        let (prompt, marker) = with_verdict(prompt)?;
        let outcome = self.execute(role, &prompt, None, worktree, access, evidence, stop)?;
        Ok(match outcome {
            ExecutorOutcome::Finished { summary, .. } => read_verdict(&summary, &marker),
            ExecutorOutcome::Unavailable { reason, .. } => Verdict::Unavailable(reason),
        })
    }
}

/// What an intake agent answers. Its text is untrusted until the operator reads it.
#[derive(Debug, Deserialize)]
pub(crate) struct Proposal {
    pub(crate) answer: String,
    pub(crate) reply: Option<String>,
    pub(crate) cards: Vec<Card>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct Card {
    pub(crate) title: String,
    pub(crate) request: String,
}

fn proposal_schema() -> Value {
    let text = json!({ "type": "string" });
    json!({
        "type": "object",
        "properties": {
            "answer": text,
            "reply": text,
            "cards": {
                "type": "array",
                "maxItems": 5,
                "items": {
                    "type": "object",
                    "properties": { "title": text, "request": text },
                    "required": ["title", "request"],
                    "additionalProperties": false,
                },
            },
        },
        "required": ["answer", "reply", "cards"],
        "additionalProperties": false,
    })
}

fn read_proposal(output: &[u8]) -> Result<Proposal, CoordinatorError> {
    let mut result: Value = serde_json::from_slice(output)?;
    let mut proposal: Proposal = serde_json::from_value(result["structured_output"].take())?;
    proposal.reply = proposal.reply.filter(|reply| !reply.trim().is_empty());
    Ok(proposal)
}

fn read_claude_result(ending: Ending, output: &[u8], session: String) -> ExecutorOutcome {
    let result: Value = serde_json::from_slice(output).unwrap_or(Value::Null);
    let text = result["result"].as_str().unwrap_or_default().to_owned();
    match result["session_id"].as_str() {
        // `subtype` stays "success" on an API error, so `is_error` decides.
        Some(session)
            if ending.succeeded()
                && result["is_error"] == false
                && result["subtype"] == "success" =>
        {
            ExecutorOutcome::Finished {
                session: session.to_owned(),
                summary: text,
            }
        }
        _ => ExecutorOutcome::Unavailable {
            reason: format!("{}: {}", ending.describe(), first_line(&text)),
            session: Some(session),
        },
    }
}

/// A reviewer from another model family, with every OpenCode tool denied. The diff it reads is
/// untrusted, and `opencode run` would otherwise execute commands without asking.
#[derive(Clone, Debug)]
pub struct OpenCodeReviewer {
    pub program: String,
    pub timeout: Duration,
}

impl OpenCodeReviewer {
    fn review(
        &self,
        role: &Role,
        prompt: &str,
        evidence: &Path,
        stop: &AtomicBool,
    ) -> Result<Verdict, CoordinatorError> {
        let model = role
            .model
            .as_deref()
            .ok_or_else(|| CoordinatorError::refused("the review agent has no model"))?;
        let (prompt, marker) = with_verdict(prompt)?;
        let input = evidence.join(format!("{}-prompt.md", role.id));
        std::fs::write(&input, prompt)?;
        let empty = evidence.join("empty");
        std::fs::create_dir_all(&empty)?;
        let deny = json!({
            "permissions": [{ "action": "*", "resource": "*", "effect": "deny" }]
        });
        let mut command = Command::new(&self.program);
        command
            .current_dir(&empty)
            .env("OPENCODE_CONFIG_CONTENT", deny.to_string())
            .env("NO_COLOR", "1")
            .args(["run", "--standalone", "--archived", "--model", model]);
        let stdout = evidence.join(format!("{}.md", role.id));
        let ending = process::run(
            &mut command,
            Some(&input),
            &stdout,
            &evidence.join(format!("{}.stderr.log", role.id)),
            self.timeout,
            stop,
        )?;
        let text = process::tail(&stdout, 64 * 1024)?;
        if !ending.succeeded() {
            return Ok(Verdict::Missing(ending.describe()));
        }
        Ok(read_verdict(&text, &marker))
    }
}

#[derive(Clone, Debug)]
pub struct ExternalAgents {
    pub claude: ClaudeExecutor,
    pub reviewer: OpenCodeReviewer,
}

impl Agents for ExternalAgents {
    fn ready(&self) -> Result<(), CoordinatorError> {
        self.claude.ready()
    }

    fn lead(
        &self,
        role: &Role,
        prompt: &str,
        worktree: &Path,
        evidence: &Path,
        stop: &AtomicBool,
    ) -> Result<Verdict, CoordinatorError> {
        self.claude
            .judge(role, prompt, worktree, Access::Read, evidence, stop)
    }

    fn build(
        &self,
        role: &Role,
        prompt: &str,
        session: Option<&str>,
        worktree: &Path,
        evidence: &Path,
        stop: &AtomicBool,
    ) -> Result<ExecutorOutcome, CoordinatorError> {
        self.claude.execute(
            role,
            prompt,
            session,
            worktree,
            Access::Edit,
            evidence,
            stop,
        )
    }

    fn review(
        &self,
        role: &Role,
        prompt: &str,
        evidence: &Path,
        stop: &AtomicBool,
    ) -> Result<Verdict, CoordinatorError> {
        self.reviewer.review(role, prompt, evidence, stop)
    }

    fn test(
        &self,
        role: &Role,
        prompt: &str,
        worktree: &Path,
        artifacts: &Path,
        evidence: &Path,
        stop: &AtomicBool,
    ) -> Result<Verdict, CoordinatorError> {
        self.claude.judge(
            role,
            prompt,
            worktree,
            Access::Collect(artifacts),
            evidence,
            stop,
        )
    }
}

/// Ask for a verdict line with a value that the code under review cannot contain, so it cannot
/// forge one.
fn with_verdict(prompt: &str) -> Result<(String, String), CoordinatorError> {
    let marker = random_marker()?;
    let prompt = format!(
        "{prompt}\n\nFinish with exactly one line, using this marker:\n\
         VERDICT {marker} APPROVE\nor\nVERDICT {marker} REJECT\n"
    );
    Ok((prompt, marker))
}

fn random_marker() -> Result<String, CoordinatorError> {
    Ok(hex(&random_bytes::<12>()?))
}

/// A random UUID, the only form Claude Code accepts.
pub(crate) fn random_session() -> Result<String, CoordinatorError> {
    let mut bytes = random_bytes::<16>()?;
    bytes[6] = bytes[6] & 0x0f | 0x40;
    bytes[8] = bytes[8] & 0x3f | 0x80;
    Ok([0..4, 4..6, 6..8, 8..10, 10..16]
        .map(|part| hex(&bytes[part]))
        .join("-"))
}

fn random_bytes<const SIZE: usize>() -> Result<[u8; SIZE], CoordinatorError> {
    use std::io::Read;
    let mut bytes = [0_u8; SIZE];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(bytes)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Where Claude Code keeps its settings and sessions.
pub(crate) fn claude_home() -> Option<PathBuf> {
    std::env::var_os("CLAUDE_CONFIG_DIR")
        .map(PathBuf::from)
        .or_else(|| std::env::home_dir().map(|home| home.join(".claude")))
}

fn read_verdict(text: &str, marker: &str) -> Verdict {
    let approve = format!("VERDICT {marker} APPROVE");
    let reject = format!("VERDICT {marker} REJECT");
    let verdicts: Vec<&str> = text
        .lines()
        .map(|line| line.trim().trim_matches(['*', '`']))
        .filter(|line| *line == approve || *line == reject)
        .collect();
    let findings = text
        .lines()
        .filter(|line| !line.contains(marker))
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_owned();
    // A bare verdict says nothing about what was looked at, so it is not evidence.
    if findings.is_empty() {
        return Verdict::Missing("the reviewer explained nothing".into());
    }
    match verdicts.as_slice() {
        [line] if *line == approve => Verdict::Approved(findings),
        [_] => Verdict::Rejected(findings),
        _ => Verdict::Missing("the reviewer gave no single verdict".into()),
    }
}

fn first_line(text: &str) -> String {
    let line = text.lines().next().unwrap_or_default();
    if line.is_empty() {
        return "no result".into();
    }
    line.chars().take(300).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_api_error_reported_as_success_is_not_a_finished_run() {
        let limit = br#"{"subtype":"success","is_error":true,"session_id":"s","result":"limit"}"#;
        assert!(matches!(
            read_claude_result(Ending::Exited(0), limit, "s".into()),
            ExecutorOutcome::Unavailable { reason, .. } if reason.contains("limit")
        ));
        let good = br#"{"subtype":"success","is_error":false,"session_id":"s","result":"ok"}"#;
        assert!(matches!(
            read_claude_result(Ending::Exited(0), good, "s".into()),
            ExecutorOutcome::Finished { .. }
        ));
        assert!(matches!(
            read_claude_result(Ending::TimedOut, b"", "s".into()),
            ExecutorOutcome::Unavailable { session: Some(session), .. } if session == "s"
        ));
        assert!(matches!(
            read_claude_result(Ending::Exited(0), b"not json", "s".into()),
            ExecutorOutcome::Unavailable { .. }
        ));
    }

    #[test]
    fn only_one_verdict_with_the_marker_counts() {
        assert!(matches!(
            read_verdict("fine\nVERDICT abc APPROVE\n", "abc"),
            Verdict::Approved(_)
        ));
        assert!(matches!(
            read_verdict("bug\n**VERDICT abc REJECT**", "abc"),
            Verdict::Rejected(_)
        ));
        for text in [
            "VERDICT guess APPROVE",
            "I would say VERDICT abc APPROVE",
            "VERDICT abc APPROVE\nVERDICT abc REJECT",
            "VERDICT abc APPROVE",
            "",
        ] {
            assert!(matches!(read_verdict(text, "abc"), Verdict::Missing(_)));
        }
    }
}
