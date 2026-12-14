mod composer;
mod git;
mod inbox;
mod preview;
mod session;
mod settings;
mod util;
mod workspace;

// Re-export the full `state` API surface from focused submodules even for helpers
// currently only referenced via tests or sibling state submodules.
#[allow(unused_imports)]
pub use composer::{
    ComposerAttachment, ComposerDraft, ComposerSubmission, MentionCandidate, MentionKind,
    SlashCommandItem, composer_draft_key,
};
#[allow(unused_imports)]
pub use git::{
    DiffCommentSide, GitCommitEntry, GitFileChange, GitHunkAction, GitPanelScope, GitRepoInfo,
    GitReviewComment, GitStashAction, GitStashEntry, GitSyncAction, GitWorktreeEntry,
};
#[allow(unused_imports)]
pub use inbox::{InboxEntry, InboxKind, build_inbox_entries, inbox_kind_for};
#[allow(unused_imports)]
pub use preview::{PreviewItem, PreviewObjectKind};
#[allow(unused_imports)]
pub use session::{
    LifetimeStats, SessionStatus, SessionSummaryItem, SessionUsageStats, SubagentItem,
    SubagentStatus, TodoItem, TodoStatus,
};
#[allow(unused_imports)]
pub use settings::{
    AcpProfileKind, AgentModePolicy, AgyCliSettings, AppIconPref, AppSettings, ChatWidthPref,
    ColorSchemePref, EffortPolicy, LanguagePref, LaunchConfig, ModelProviderPolicy, QuotaPollPref,
    RightModuleId, RightPaneLayout, RightPaneMode, SandboxMode, SendKeyPref, ToolPermissionPolicy,
    default_wire_log_path, detect_default_proxy_config, format_comma_list, parse_cli_path_arg,
    parse_comma_list,
};
#[allow(unused_imports)]
pub use util::{
    compact_path, decode_acp_cwd, folder_display_name, format_number_spaced,
    format_relative_delta, format_relative_iso, format_tokens, normalize_dir_path,
    parse_iso_to_unix, truncate_chars, write_bytes_atomic,
};
#[allow(unused_imports)]
pub use workspace::{WorkspaceEntry, WorkspaceStore, match_workspace_for_cwd};
