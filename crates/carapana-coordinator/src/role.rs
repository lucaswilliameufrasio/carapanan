use crate::CoordinatorError;
use std::{
    fs,
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
    sync::{Mutex, PoisonError},
};

/// One change at a time, so two screens cannot both replace the same document.
static EDITING: Mutex<()> = Mutex::new(());

const DEFAULTS: [(&str, &str); 11] = [
    ("dona-zuzu.md", include_str!("../agents/dona-zuzu.md")),
    ("pernilongo.md", include_str!("../agents/pernilongo.md")),
    ("muricoca.md", include_str!("../agents/muricoca.md")),
    ("mutuca.md", include_str!("../agents/mutuca.md")),
    ("maruim.md", include_str!("../agents/maruim.md")),
    ("antenor.md", include_str!("../agents/antenor.md")),
    ("mosquiteiro.md", include_str!("../agents/mosquiteiro.md")),
    ("vaga-lume.md", include_str!("../agents/vaga-lume.md")),
    ("mucuim.md", include_str!("../agents/mucuim.md")),
    ("pium.md", include_str!("../agents/pium.md")),
    ("zumbido.md", include_str!("../agents/zumbido.md")),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Stage {
    /// Turns a message into proposed tasks, when asked. Runs on Claude Code and can only read.
    Intake,
    /// Says if an idea is worth building, when asked. Runs on Claude Code; what reads the project has no
    /// web, and what searches the web has no project.
    Research,
    /// Plans the task and follows it up. Runs on Claude Code and can only read.
    Lead,
    /// Writes the change. Runs on Claude Code.
    Build,
    /// Judges the diff without tools. Runs on another model family.
    Review,
    /// Uses the program and collects evidence. Runs on Claude Code, in a session of its own.
    Test,
    /// Tells what was delivered, when asked. Runs on Claude Code without any tool.
    Announce,
}

impl Stage {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Intake => "intake",
            Self::Research => "research",
            Self::Lead => "lead",
            Self::Build => "build",
            Self::Review => "review",
            Self::Test => "test",
            Self::Announce => "announce",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        [
            Self::Intake,
            Self::Research,
            Self::Lead,
            Self::Build,
            Self::Review,
            Self::Test,
            Self::Announce,
        ]
        .into_iter()
        .find(|stage| stage.as_str() == name)
    }
}

/// An agent described by a Markdown document the operator can edit, remove or add.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Role {
    /// The file name without `.md`, used to name evidence.
    pub id: String,
    pub name: String,
    pub stage: Stage,
    pub model: Option<String>,
    /// The kind of task that needs this agent, for the lead to decide. None works on every task.
    pub when: Option<String>,
    pub instructions: String,
}

/// Read every agent, in stage order. The defaults are written only when the directory does not
/// exist, so one that was removed stays removed.
pub fn load_roles(directory: &Path) -> Result<Vec<Role>, CoordinatorError> {
    if !directory.exists() {
        // Written aside and renamed, so an interruption never leaves half a team.
        let partial = directory.with_extension("partial");
        match fs::remove_dir_all(&partial) {
            Err(error) if error.kind() != ErrorKind::NotFound => return Err(error.into()),
            _ => {}
        }
        fs::create_dir_all(&partial)?;
        for (name, text) in DEFAULTS {
            fs::write(partial.join(name), text)?;
        }
        fs::rename(&partial, directory)?;
    }
    let mut roles = Vec::new();
    for entry in fs::read_dir(directory)? {
        let path = entry?.path();
        if path.extension().is_none_or(|extension| extension != "md") {
            continue;
        }
        let id = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or_default();
        roles.push(parse(id, &fs::read_to_string(&path)?).map_err(|reason| {
            CoordinatorError::refused(format!("{}: {reason}", path.display()))
        })?);
    }
    // Who works on every task comes before who is only called.
    roles.sort_by(|left, right| {
        let key = |role: &Role| (role.stage, role.when.is_some(), role.id.clone());
        key(left).cmp(&key(right))
    });
    check_team(directory, &roles)?;
    Ok(roles)
}

fn check_team(directory: &Path, roles: &[Role]) -> Result<(), CoordinatorError> {
    let count = |stage| roles.iter().filter(|role| role.stage == stage).count();
    if count(Stage::Build) != 1 {
        return Err(CoordinatorError::refused(format!(
            "{} must have exactly one agent with `stage: build`; found {}",
            directory.display(),
            count(Stage::Build)
        )));
    }
    if count(Stage::Lead) > 1 {
        return Err(CoordinatorError::refused(format!(
            "{} must have at most one agent with `stage: lead`",
            directory.display()
        )));
    }
    Ok(())
}

/// The document as it is on disk. None when there is no such agent.
pub fn role_document(directory: &Path, id: &str) -> Result<Option<String>, CoordinatorError> {
    if !valid_id(id) {
        return Ok(None);
    }
    match fs::read_to_string(document_path(directory, id)) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

/// Write an agent. `seen` is the document the operator was looking at, None for a new agent.
/// False, and nothing written, when it is no longer what is on disk.
pub fn save_role(
    directory: &Path,
    role: &Role,
    seen: Option<&str>,
) -> Result<bool, CoordinatorError> {
    let text = role.document();
    // What is read back must be what was asked: a line break in the name could add another field.
    if parse(&role.id, &text).map_err(CoordinatorError::refused)? != *role {
        return Err(CoordinatorError::refused(
            "the name, the model and when to call must each fit in one line",
        ));
    }
    let _editing = EDITING.lock().unwrap_or_else(PoisonError::into_inner);
    let mut roles = load_roles(directory)?;
    if role_document(directory, &role.id)?.as_deref() != seen {
        return Ok(false);
    }
    roles.retain(|other| other.id != role.id);
    roles.push(role.clone());
    check_team(directory, &roles)?;
    let path = document_path(directory, &role.id);
    // The document may be a link to where the operator keeps it.
    let path = fs::canonicalize(&path).unwrap_or(path);
    let partial = path.with_extension("partial");
    fs::write(&partial, text)?;
    fs::rename(&partial, &path)?;
    Ok(true)
}

/// Take an agent out of the team. Its document stays beside the others, as `ID.removed`.
pub fn remove_role(directory: &Path, id: &str, seen: &str) -> Result<bool, CoordinatorError> {
    let _editing = EDITING.lock().unwrap_or_else(PoisonError::into_inner);
    let mut roles = load_roles(directory)?;
    if role_document(directory, id)?.as_deref() != Some(seen) {
        return Ok(false);
    }
    roles.retain(|role| role.id != id);
    check_team(directory, &roles)?;
    let path = document_path(directory, id);
    let removed = path.with_extension("removed");
    if removed.exists() {
        // An earlier agent with the same name keeps its text too.
        let older = (1..)
            .map(|number| path.with_extension(format!("removed.{number}")))
            .find(|older| !older.exists());
        if let Some(older) = older {
            fs::rename(&removed, older)?;
        }
    }
    fs::rename(&path, removed)?;
    Ok(true)
}

fn document_path(directory: &Path, id: &str) -> PathBuf {
    directory.join(format!("{id}.md"))
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

impl Role {
    fn document(&self) -> String {
        let line = |key: &str, value: &Option<String>| {
            value
                .as_ref()
                .map_or_else(String::new, |value| format!("{key}: {value}\n"))
        };
        format!(
            "---\nname: {}\nstage: {}\n{}{}---\n\n{}\n",
            self.name,
            self.stage.as_str(),
            line("model", &self.model),
            line("when", &self.when),
            self.instructions
        )
    }
}

/// Write the default agents that are missing and leave every existing document as it is.
pub fn restore_default_roles(directory: &Path) -> Result<(), CoordinatorError> {
    fs::create_dir_all(directory)?;
    for (name, text) in DEFAULTS {
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(directory.join(name))
        {
            Ok(mut file) => file.write_all(text.as_bytes())?,
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(())
}

fn parse(id: &str, text: &str) -> Result<Role, String> {
    if !valid_id(id) {
        return Err("use only a-z, 0-9 and - in the file name".into());
    }
    let text = text.replace("\r\n", "\n");
    let (header, instructions) = text
        .strip_prefix("---\n")
        .and_then(|rest| rest.split_once("\n---\n"))
        .ok_or("start with a header between two `---` lines")?;
    let (mut name, mut stage, mut model, mut when) = (None, None, None, None);
    for line in header.lines().filter(|line| !line.trim().is_empty()) {
        let (key, value) = line
            .split_once(':')
            .ok_or_else(|| format!("expected `key: value`, found `{line}`"))?;
        let value = value.trim().to_owned();
        if value.is_empty() {
            return Err(format!("`{key}` is empty"));
        }
        match key.trim() {
            "name" => name = Some(value),
            "model" => model = Some(value),
            "when" => when = Some(value),
            "stage" => {
                stage = Some(Stage::parse(&value).ok_or(
                    "`stage` must be intake, research, lead, build, review, test or announce",
                )?);
            }
            // A typo would otherwise be ignored in silence.
            other => return Err(format!("unknown key `{other}`")),
        }
    }
    let stage = stage.ok_or("`stage` is missing")?;
    if stage == Stage::Review {
        let family = model
            .as_deref()
            .ok_or("a review agent needs `model: PROVIDER/MODEL`")?
            .to_lowercase();
        if family.contains("claude") || family.contains("anthropic") {
            return Err("a review agent must come from another model family than Claude".into());
        }
    }
    if when.is_some() && !matches!(stage, Stage::Review | Stage::Test) {
        return Err("only a review or test agent can have `when`".into());
    }
    let instructions = instructions.trim().to_owned();
    if instructions.is_empty() {
        return Err("describe the agent's role after the header".into());
    }
    Ok(Role {
        id: id.to_owned(),
        name: name.ok_or("`name` is missing")?,
        stage,
        model,
        when,
        instructions,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_defaults_are_valid() {
        for (file, text) in DEFAULTS {
            parse(file.trim_end_matches(".md"), text).unwrap();
        }
    }

    #[test]
    fn a_document_that_could_be_misread_is_refused() {
        for (id, text) in [
            ("a", "no header"),
            ("a", "---\nname: A\n---\nrole"),
            ("a", "---\nstage: test\n---\nrole"),
            ("a", "---\nname: A\nstage: deploy\n---\nrole"),
            ("a", "---\nname: A\nstage: test\nmodle: x\n---\nrole"),
            ("a", "---\nname: A\nstage: test\n---\n\n"),
            ("a", "---\nname: A\nstage: review\n---\nrole"),
            (
                "a",
                "---\nname: A\nstage: review\nmodel: x/claude-y\n---\nrole",
            ),
            ("a", "---\nname: A\nstage: build\nwhen: x\n---\nrole"),
            ("../a", "---\nname: A\nstage: test\n---\nrole"),
        ] {
            assert!(parse(id, text).is_err(), "{text}");
        }
    }

    struct Folder(PathBuf);

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn folder(name: &str) -> Folder {
        let path = std::env::temp_dir().join(format!("carapana-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        load_roles(&path).unwrap();
        Folder(path)
    }

    fn tester(id: &str) -> Role {
        Role {
            id: id.into(),
            name: "Barbeiro".into(),
            stage: Stage::Test,
            model: None,
            when: Some("mexe em login: sempre".into()),
            instructions: "Confira a segurança.\n\n---\n\nFim.".into(),
        }
    }

    #[test]
    fn an_old_screen_cannot_undo_a_newer_document() {
        let folder = folder("roles-stale");
        let directory = &folder.0;
        let mut role = tester("barbeiro");
        assert!(save_role(directory, &role, None).unwrap());
        assert!(load_roles(directory).unwrap().contains(&role));
        // Creating over an existing agent is also refused.
        assert!(!save_role(directory, &role, None).unwrap());
        let seen = role_document(directory, "barbeiro").unwrap().unwrap();
        role.model = Some("sonnet".into());
        assert!(save_role(directory, &role, Some(&seen)).unwrap());
        assert!(!save_role(directory, &tester("barbeiro"), Some(&seen)).unwrap());
        assert!(!remove_role(directory, "barbeiro", &seen).unwrap());
        let now = role_document(directory, "barbeiro").unwrap().unwrap();
        assert!(remove_role(directory, "barbeiro", &now).unwrap());
        let kept = fs::read_to_string(directory.join("barbeiro.removed")).unwrap();
        assert_eq!(kept, now);
        // The same name again does not take the place of the first text.
        assert!(save_role(directory, &tester("barbeiro"), None).unwrap());
        assert!(remove_role(directory, "barbeiro", &seen).unwrap());
        let first = fs::read_to_string(directory.join("barbeiro.removed.1")).unwrap();
        assert_eq!(first, now);
        assert_eq!(load_roles(directory).unwrap().len(), DEFAULTS.len());
    }

    #[test]
    fn a_change_that_breaks_the_team_writes_nothing() {
        let folder = folder("roles-broken");
        let directory = &folder.0;
        let before = load_roles(directory).unwrap();
        for change in [
            Role {
                stage: Stage::Build,
                ..tester("outro")
            },
            Role {
                stage: Stage::Lead,
                ..tester("outro")
            },
            Role {
                stage: Stage::Review,
                ..tester("outro")
            },
            Role {
                name: "A\nstage: build".into(),
                ..tester("outro")
            },
            Role {
                instructions: " ".into(),
                ..tester("outro")
            },
            tester("../fora"),
        ] {
            assert!(save_role(directory, &change, None).is_err(), "{change:?}");
        }
        let builder = role_document(directory, "mutuca").unwrap().unwrap();
        assert!(remove_role(directory, "mutuca", &builder).is_err());
        assert_eq!(load_roles(directory).unwrap(), before);
        assert!(role_document(directory, "../outro").unwrap().is_none());
    }
}
