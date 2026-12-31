use crate::CoordinatorError;
use std::{
    fs,
    io::{ErrorKind, Write},
    path::Path,
};

const DEFAULTS: [(&str, &str); 6] = [
    ("dona-zuzu.md", include_str!("../agents/dona-zuzu.md")),
    ("pernilongo.md", include_str!("../agents/pernilongo.md")),
    ("muricoca.md", include_str!("../agents/muricoca.md")),
    ("mutuca.md", include_str!("../agents/mutuca.md")),
    ("maruim.md", include_str!("../agents/maruim.md")),
    ("antenor.md", include_str!("../agents/antenor.md")),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Stage {
    /// Turns a message into proposed tasks, when asked. Runs on Claude Code and can only read.
    Intake,
    /// Plans the task and follows it up. Runs on Claude Code and can only read.
    Lead,
    /// Writes the change. Runs on Claude Code.
    Build,
    /// Judges the diff without tools. Runs on another model family.
    Review,
    /// Uses the program and collects evidence. Runs on Claude Code, in a session of its own.
    Test,
}

impl Stage {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Intake => "intake",
            Self::Lead => "lead",
            Self::Build => "build",
            Self::Review => "review",
            Self::Test => "test",
        }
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
    roles.sort_by(|left, right| (left.stage, &left.id).cmp(&(right.stage, &right.id)));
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
    Ok(roles)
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
    if id.is_empty()
        || !id
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
    {
        return Err("use only a-z, 0-9 and - in the file name".into());
    }
    let text = text.replace("\r\n", "\n");
    let (header, instructions) = text
        .strip_prefix("---\n")
        .and_then(|rest| rest.split_once("\n---\n"))
        .ok_or("start with a header between two `---` lines")?;
    let (mut name, mut stage, mut model) = (None, None, None);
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
            "stage" => {
                stage = Some(match value.as_str() {
                    "intake" => Stage::Intake,
                    "lead" => Stage::Lead,
                    "build" => Stage::Build,
                    "review" => Stage::Review,
                    "test" => Stage::Test,
                    _ => return Err("`stage` must be intake, lead, build, review or test".into()),
                });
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
    let instructions = instructions.trim().to_owned();
    if instructions.is_empty() {
        return Err("describe the agent's role after the header".into());
    }
    Ok(Role {
        id: id.to_owned(),
        name: name.ok_or("`name` is missing")?,
        stage,
        model,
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
            ("../a", "---\nname: A\nstage: test\n---\nrole"),
        ] {
            assert!(parse(id, text).is_err(), "{text}");
        }
    }
}
