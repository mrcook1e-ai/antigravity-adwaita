use std::path::PathBuf;

/// Typed inspectable object opened in the right-hand Preview Pane or listed under «Объекты».
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PreviewObjectKind {
    Diff {
        path: String,
        old_text: String,
        new_text: String,
        added: usize,
        removed: usize,
    },
    RawDiff {
        path: PathBuf,
        rel_path: Option<String>,
        diff_text: String,
        allow_hunk_ops: bool,
    },
    Code {
        lang: String,
        code: String,
    },
    CommandOutput {
        command: String,
        output: String,
        failed: bool,
    },
    File {
        path: PathBuf,
    },
    Image {
        path: PathBuf,
    },
    MarkdownText {
        markdown: String,
    },
    WebPreview {
        url: Option<String>,
        html_path: Option<PathBuf>,
    },
    Mermaid {
        source: String,
        file_path: Option<PathBuf>,
    },
    Latex {
        source: String,
    },
}

/// Entry registered in a session's object list and displayed inside `PreviewPane`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewItem {
    pub id: String,
    pub title: String,
    pub subtitle: Option<String>,
    pub icon_name: &'static str,
    pub badge: Option<String>,
    pub kind: PreviewObjectKind,
}
