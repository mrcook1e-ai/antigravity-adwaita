use std::path::{Path, PathBuf};

use super::util::truncate_chars;

/// Attachment added to the composer via `@` mention, `+` menu, `Ctrl+V`, Drag-and-Drop, or `!` output.
#[derive(Debug, Clone)]
pub enum ComposerAttachment {
    File {
        path: PathBuf,
        display_label: String,
    },
    Skill {
        name: String,
        path: PathBuf,
    },
    GitDiff {
        cwd: PathBuf,
        label: String,
    },
    ShellOutput {
        command: String,
        output: String,
    },
    Image {
        name: String,
        mime_type: String,
        bytes: Vec<u8>,
        source_path: Option<PathBuf>,
    },
}

impl ComposerAttachment {
    pub fn chip_label(&self) -> String {
        match self {
            Self::File { display_label, .. } => display_label.clone(),
            Self::Skill { name, .. } => format!("skill:{name}"),
            Self::GitDiff { label, .. } => label.clone(),
            Self::ShellOutput { command, .. } => format!("$ {}", truncate_chars(command, 28)),
            Self::Image { name, .. } => name.clone(),
        }
    }

    pub fn icon_name(&self) -> &'static str {
        match self {
            Self::File { .. } => "agy-file-text-symbolic",
            Self::Skill { .. } => "agy-mcp-symbolic",
            Self::GitDiff { .. } => "agy-git-diff-symbolic",
            Self::ShellOutput { .. } => "agy-terminal-symbolic",
            Self::Image { .. } => "agy-photo-plus-symbolic",
        }
    }
}

/// Complete user submission emitted by [`crate::ui::composer::Composer`].
#[derive(Debug, Clone)]
pub struct ComposerSubmission {
    pub text: String,
    pub attachments: Vec<ComposerAttachment>,
    pub is_shell_command: bool,
}

/// Unsent composer state preserved independently per chat session or project start screen.
#[derive(Debug, Clone, Default)]
pub struct ComposerDraft {
    pub text: String,
    pub attachments: Vec<ComposerAttachment>,
    pub shell_mode: bool,
}

impl ComposerDraft {
    pub fn is_empty(&self) -> bool {
        self.text.is_empty() && self.attachments.is_empty() && !self.shell_mode
    }
}

/// Builds a stable draft isolation key for either an active session or a project's start screen.
pub fn composer_draft_key(active_session_id: Option<&str>, cwd: &Path) -> String {
    match active_session_id {
        Some(sid) => format!("session:{sid}"),
        None => format!("start:{}", cwd.display()),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MentionKind {
    File,
    Rule,
    Skill,
    GitDiff,
}

/// Single candidate item shown inside the `@` fuzzy mention popover.
#[derive(Debug, Clone)]
pub struct MentionCandidate {
    pub kind: MentionKind,
    pub label: String,
    pub subtitle: String,
    pub icon_name: &'static str,
    pub path: Option<PathBuf>,
}

/// Single command entry shown inside the `/` slash-command popover.
#[derive(Debug, Clone)]
pub struct SlashCommandItem {
    pub name: String,
    pub description: String,
    pub is_local: bool,
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::{ComposerAttachment, ComposerDraft, composer_draft_key};

    #[test]
    fn composer_draft_isolation_keys_and_emptiness() {
        let mut draft = ComposerDraft::default();
        assert!(draft.is_empty());
        draft.shell_mode = true;
        assert!(!draft.is_empty());
        draft.shell_mode = false;
        draft.attachments.push(ComposerAttachment::ShellOutput {
            command: "ls".into(),
            output: "Cargo.toml".into(),
        });
        assert!(!draft.is_empty());

        let k_start_a = composer_draft_key(None, PathBuf::from("/proj/a").as_path());
        let k_start_b = composer_draft_key(None, PathBuf::from("/proj/b").as_path());
        let k_sess = composer_draft_key(Some("s1"), PathBuf::from("/proj/a").as_path());
        assert_ne!(k_start_a, k_start_b);
        assert_ne!(k_start_a, k_sess);
    }
}
