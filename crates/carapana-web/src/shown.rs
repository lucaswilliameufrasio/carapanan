//! What a browser receives. Models and tools wrote most of it.

use carapana_coordinator::{Entry, EntryKind, Permission};
use serde_json::{Value, json};

const HIDDEN: &str = "[conteúdo protegido]";

/// Lines with a known credential are hidden. Characters that reorder or hide text are spelled out,
/// because the operator decides by reading.
pub(crate) fn clean(text: &str) -> String {
    let mut lines = Vec::new();
    for line in text.split('\n') {
        if carapana_storage::release_is_restricted(line.as_bytes()) {
            lines.push(HIDDEN.to_owned());
            continue;
        }
        let mut safe = String::with_capacity(line.len());
        for character in line.chars() {
            let hidden = character.is_control() && character != '\t'
                || matches!(character as u32,
                    0x061c | 0x200b..=0x200f | 0x202a..=0x202e | 0x2060..=0x2069 | 0xfeff);
            if hidden && character != '\u{200d}' {
                safe.extend(character.escape_default());
            } else {
                safe.push(character);
            }
        }
        lines.push(safe);
    }
    lines.join("\n")
}

pub(crate) fn entry(index: usize, entry: &Entry) -> Value {
    let mut value = match &entry.kind {
        EntryKind::User(text) => json!({ "type": "user", "text": clean(text) }),
        EntryKind::Answer { text, open } => {
            json!({ "type": "answer", "text": clean(text), "open": open })
        }
        EntryKind::Tool {
            name,
            detail,
            output,
            state,
            ..
        } => json!({
            "type": "tool",
            "name": clean(name),
            "detail": clean(detail),
            "output": clean(output),
            "state": state,
        }),
        EntryKind::Notice(text) => json!({ "type": "notice", "text": clean(text) }),
    };
    value["index"] = json!(index);
    value
}

pub(crate) fn permission(permission: &Permission) -> Value {
    json!({
        "id": permission.id(),
        "tool": clean(&permission.tool),
        "detail": clean(&permission.detail),
    })
}

#[cfg(test)]
mod tests {
    use super::clean;

    #[test]
    fn hidden_characters_are_spelled_out_and_credentials_are_hidden() {
        assert_eq!(
            clean("rm \u{202e}a\u{1b}[2J\nlinha\tdois"),
            "rm \\u{202e}a\\u{1b}[2J\nlinha\tdois"
        );
        assert_eq!(
            clean("ok\nAuthorization: Bearer abcdefghijklmnop1234567890"),
            "ok\n[conteúdo protegido]"
        );
        assert_eq!(clean("👩‍💻 ação"), "👩‍💻 ação");
    }
}
