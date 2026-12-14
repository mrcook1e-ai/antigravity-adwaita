use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use agy_acp::{
    AccountInfo, ContentBlock, PlanEntry, PlanEntryStatus, QuotaBucket, QuotaGroup, QuotaSnapshot,
    SessionConfigOption, SessionConfigSelectOption, SessionMode, SessionModesState,
    SessionUpdate, StopReason, TokenUsage, ToolCallContent, ToolCallInfo, ToolCallLocation,
    ToolCallStatus, ToolCallUpdateInfo, ToolKind,
};
use gtk4 as gtk;
use gtk::glib;
use gtk::graphene;
use gtk::gsk;
use gtk::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use serde_json::{Map, json};

use crate::icons::BUNDLED_SYMBOLIC_ICONS;
use crate::state::{
    AgyCliSettings, AppSettings, ComposerAttachment, GitCommitEntry, GitFileChange, GitRepoInfo,
    GitWorktreeEntry, InboxEntry, InboxKind, LifetimeStats, PreviewItem, PreviewObjectKind,
    SessionStatus, SessionSummaryItem, SubagentItem, SubagentStatus, TodoItem, TodoStatus,
    WorkspaceEntry,
};
use crate::ui::chat_view::ChatView;
use crate::ui::composer::Composer;
use crate::ui::markdown::MarkdownCallbacks;
use crate::ui::palette::{PaletteAction, PaletteItem, present_command_palette};
use crate::ui::preferences::{
    PreferencesCallbacks, PreferencesPageTarget, present_preferences_dialog,
};
use crate::ui::preview_pane::PreviewPane;
use crate::ui::sidebar::{ConnectionState, Sidebar, SidebarAccountData};
use crate::ui::stats_window::{StatsDashboardData, StatsWindow};
use crate::ui::swarm_style::build_worker_avatar;

fn audit_out_dir() -> PathBuf {
    std::env::var_os("AGY_UX_AUDIT_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("agy-ux-audit"))
}

fn repo_root_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."))
}

fn pump_and_capture<W: IsA<gtk::Widget>>(
    root_window: &impl IsA<gtk::Window>,
    target: &W,
    out_path: &Path,
    wait_ms: u64,
) {
    root_window.present();
    let loop_ = glib::MainLoop::new(None, false);
    let loop_quit = loop_.clone();
    let target_c = target.clone();
    let path_owned = out_path.to_path_buf();
    let attempts = Rc::new(Cell::new(0u32));

    glib::timeout_add_local_once(Duration::from_millis(wait_ms), move || {
        let try_snap = move || -> glib::ControlFlow {
            let n = attempts.get() + 1;
            attempts.set(n);
            let w = target_c.width();
            let h = target_c.height();
            if w > 1 && h > 1 {
                let paintable = gtk::WidgetPaintable::new(Some(&target_c));
                let snapshot = gtk::Snapshot::new();
                paintable.snapshot(&snapshot, w as f64, h as f64);
                if let Some(node) = snapshot.to_node() {
                    let renderer = gsk::CairoRenderer::new();
                    renderer
                        .realize(None::<&gtk::gdk::Surface>)
                        .expect("realize CairoRenderer");
                    let rect = graphene::Rect::new(0.0, 0.0, w as f32, h as f32);
                    let texture = renderer.render_texture(&node, Some(&rect));
                    texture
                        .save_to_png(&path_owned)
                        .expect("save screenshot PNG");
                    renderer.unrealize();
                    println!("Captured {} ({w}x{h}) on try {n}", path_owned.display());
                    loop_quit.quit();
                    return glib::ControlFlow::Break;
                }
            }
            if n >= 60 {
                eprintln!(
                    "WARN: empty render node for {} after {n} tries ({w}x{h})",
                    path_owned.display()
                );
                loop_quit.quit();
                return glib::ControlFlow::Break;
            }
            target_c.queue_draw();
            glib::ControlFlow::Continue
        };

        if try_snap() == glib::ControlFlow::Continue {
            glib::timeout_add_local(Duration::from_millis(80), try_snap);
        }
    });
    loop_.run();
}

fn pump_ms(ms: u64) {
    let loop_ = glib::MainLoop::new(None, false);
    let q = loop_.clone();
    glib::timeout_add_local_once(Duration::from_millis(ms), move || q.quit());
    loop_.run();
}

fn sample_quota() -> QuotaSnapshot {
    QuotaSnapshot {
        groups: vec![
            QuotaGroup {
                name: "Gemini Models".to_string(),
                description: "Gemini 4 Neon & Hydrogen".to_string(),
                buckets: vec![
                    QuotaBucket {
                        id: "gemini-5h".to_string(),
                        name: "Five Hour".to_string(),
                        description: "5h rolling window".to_string(),
                        window: "5h".to_string(),
                        remaining_fraction: 0.78,
                        reset_time: Some("in 2h 14m".to_string()),
                    },
                    QuotaBucket {
                        id: "gemini-weekly".to_string(),
                        name: "Weekly".to_string(),
                        description: "7d quota".to_string(),
                        window: "weekly".to_string(),
                        remaining_fraction: 0.62,
                        reset_time: Some("Sun, 03:00".to_string()),
                    },
                ],
            },
            QuotaGroup {
                name: "Claude & GPT Models".to_string(),
                description: "Partner models".to_string(),
                buckets: vec![
                    QuotaBucket {
                        id: "claude-5h".to_string(),
                        name: "Five Hour".to_string(),
                        description: "5h rolling window".to_string(),
                        window: "5h".to_string(),
                        remaining_fraction: 0.24,
                        reset_time: Some("in 48m".to_string()),
                    },
                ],
            },
        ],
        description: "Antigravity Ultra".to_string(),
        account: sample_account(),
        fetched_at_unix: 1797140000,
    }
}

fn sample_account() -> AccountInfo {
    AccountInfo {
        email: Some("dev@example.com".to_string()),
        display_name: Some("Developer".to_string()),
        tier_name: Some("Google AI Ultra".to_string()),
        tier_id: Some("ultra".to_string()),
        auth_method: Some("google-oauth".to_string()),
        credits_label: Some("12 450 credits".to_string()),
    }
}

fn sample_git_info() -> GitRepoInfo {
    let cwd = repo_root_dir();
    let wt_sibling = cwd
        .parent()
        .map(|p| p.join("agy-adwaita-wt"))
        .unwrap_or_else(|| cwd.join("../agy-adwaita-wt"));
    GitRepoInfo {
        repo_root: cwd.clone(),
        current_branch: "master".to_string(),
        is_unborn: false,
        is_detached: false,
        branches: vec![
            "master".to_string(),
            "feat/phase-3b-composer".to_string(),
            "fix/swarm-ui-polish".to_string(),
        ],
        worktrees: vec![
            GitWorktreeEntry {
                path: cwd.clone(),
                branch: Some("master".to_string()),
                is_current: true,
            },
            GitWorktreeEntry {
                path: wt_sibling,
                branch: Some("feat/phase-3b-composer".to_string()),
                is_current: false,
            },
        ],
        changes: vec![
            GitFileChange {
                path: "crates/agy-adwaita/src/ui/swarm_style.rs".to_string(),
                status: "A".to_string(),
                staged: true,
                untracked: false,
            },
            GitFileChange {
                path: "crates/agy-adwaita/src/style.css".to_string(),
                status: "M".to_string(),
                staged: true,
                untracked: false,
            },
            GitFileChange {
                path: "crates/agy-adwaita/src/ui/chat_view/task_card.rs".to_string(),
                status: "M".to_string(),
                staged: false,
                untracked: false,
            },
            GitFileChange {
                path: "crates/agy-adwaita/src/ui/chat_view/swarm_card.rs".to_string(),
                status: "M".to_string(),
                staged: false,
                untracked: false,
            },
            GitFileChange {
                path: "crates/agy-adwaita/src/ui/preview_pane/agent_panel.rs".to_string(),
                status: "M".to_string(),
                staged: false,
                untracked: false,
            },
            GitFileChange {
                path: "docs/UX_AUDIT.md".to_string(),
                status: "??".to_string(),
                staged: false,
                untracked: true,
            },
        ],
        ignored_paths: Vec::new(),
        ahead: 2,
        behind: 0,
    }
}

fn sample_commits() -> Vec<GitCommitEntry> {
    vec![
        GitCommitEntry {
            hash: "07a6542abcd1234".to_string(),
            short_hash: "07a6542".to_string(),
            subject: "feat(phase3a): finish v0.3.5 workspace & preview upgrades".to_string(),
            author: "mrcook1e".to_string(),
            relative_time: "2ч назад".to_string(),
            refs: "HEAD -> master".to_string(),
        },
        GitCommitEntry {
            hash: "78c868fabcd1234".to_string(),
            short_hash: "78c868f".to_string(),
            subject: "feat(icons): achieve 100% bundled Tabler symbolic icon coverage".to_string(),
            author: "mrcook1e".to_string(),
            relative_time: "3д назад".to_string(),
            refs: String::new(),
        },
        GitCommitEntry {
            hash: "c89db3fabcd1234".to_string(),
            short_hash: "c89db3f".to_string(),
            subject: "fix(icons): convert Tabler SVGs to filled symbolic paths".to_string(),
            author: "mrcook1e".to_string(),
            relative_time: "4д назад".to_string(),
            refs: "tag: v0.3.4".to_string(),
        },
    ]
}

fn sample_modes() -> SessionModesState {
    SessionModesState {
        available_modes: vec![
            SessionMode {
                id: "default".to_string(),
                name: "Default".to_string(),
                description: Some("Ask before edits".to_string()),
            },
            SessionMode {
                id: "auto".to_string(),
                name: "Auto Edit".to_string(),
                description: Some("Auto approve edits".to_string()),
            },
        ],
        current_mode_id: "default".to_string(),
    }
}

fn sample_config_options() -> Vec<SessionConfigOption> {
    vec![
        SessionConfigOption {
            id: "model".to_string(),
            name: "Model".to_string(),
            description: None,
            category: Some("model".to_string()),
            option_type: Some("select".to_string()),
            current_value: Some(json!("gemini-4-neon")),
            options: vec![
                SessionConfigSelectOption {
                    value: json!("gemini-4-neon"),
                    name: "Gemini 4 Neon".to_string(),
                    description: None,
                    extra: Map::new(),
                },
                SessionConfigSelectOption {
                    value: json!("gemini-4-hydrogen"),
                    name: "Gemini 4 Hydrogen".to_string(),
                    description: None,
                    extra: Map::new(),
                },
            ],
            extra: Map::new(),
        },
        SessionConfigOption {
            id: "thought_level".to_string(),
            name: "Thinking".to_string(),
            description: None,
            category: Some("thought_level".to_string()),
            option_type: Some("select".to_string()),
            current_value: Some(json!("high")),
            options: vec![
                SessionConfigSelectOption {
                    value: json!("high"),
                    name: "High".to_string(),
                    description: None,
                    extra: Map::new(),
                },
                SessionConfigSelectOption {
                    value: json!("medium"),
                    name: "Medium".to_string(),
                    description: None,
                    extra: Map::new(),
                },
            ],
            extra: Map::new(),
        },
    ]
}

fn sample_todos() -> Vec<TodoItem> {
    vec![
        TodoItem {
            title: "Implement Debian, Arch, and CI packaging".to_string(),
            status: TodoStatus::Done,
        },
        TodoItem {
            title: "Update docs and CHANGELOG for v0.2.2".to_string(),
            status: TodoStatus::Done,
        },
        TodoItem {
            title: "Verify builds offline and Neon audit".to_string(),
            status: TodoStatus::Done,
        },
        TodoItem {
            title: "Test release CI and publish v0.2.2-experimental".to_string(),
            status: TodoStatus::InProgress,
        },
    ]
}

fn sample_subagents(with_mixed_states: bool) -> Vec<SubagentItem> {
    vec![
        SubagentItem {
            tool_call_id: "sa-policy".to_string(),
            child_session_id: Some("child-policy-001".to_string()),
            parent_session_id: "sess-main".to_string(),
            role: "policy".to_string(),
            roster_name: Some("policy".to_string()),
            type_name: Some("swarm".to_string()),
            model: Some("gemini-4-hydrogen-xhigh".to_string()),
            prompt_preview: Some(
                "Fix release-rpm.yml drop-in check, Arch openssl-3, and sigfm opencv5 patch"
                    .to_string(),
            ),
            output_preview: Some("Done".to_string()),
            is_swarm: true,
            status: SubagentStatus::Completed,
        },
        SubagentItem {
            tool_call_id: "sa-driver".to_string(),
            child_session_id: Some("child-driver-002".to_string()),
            parent_session_id: "sess-main".to_string(),
            role: "driver".to_string(),
            roster_name: Some("driver".to_string()),
            type_name: Some("swarm".to_string()),
            model: Some("gemini-4-hydrogen-xhigh".to_string()),
            prompt_preview: Some(
                "Update Arch PKGBUILD and build-arch.sh for openssl-3 compatibility".to_string(),
            ),
            output_preview: None,
            is_swarm: true,
            status: if with_mixed_states {
                SubagentStatus::Running
            } else {
                SubagentStatus::Completed
            },
        },
        SubagentItem {
            tool_call_id: "sa-docs".to_string(),
            child_session_id: Some("child-docs-003".to_string()),
            parent_session_id: "sess-main".to_string(),
            role: "docs".to_string(),
            roster_name: Some("docs".to_string()),
            type_name: Some("swarm".to_string()),
            model: Some("gemini-4-hydrogen-xhigh".to_string()),
            prompt_preview: Some(
                "Document Arch openssl-3 and opencv5 fallback in INSTALL/CHANGELOG".to_string(),
            ),
            output_preview: Some("Done".to_string()),
            is_swarm: true,
            status: SubagentStatus::Completed,
        },
        SubagentItem {
            tool_call_id: "sa-verifier".to_string(),
            child_session_id: Some("child-verifier-004".to_string()),
            parent_session_id: "sess-main".to_string(),
            role: "verifier".to_string(),
            roster_name: Some("verifier".to_string()),
            type_name: Some("swarm".to_string()),
            model: Some("gemini-4-hydrogen-xhigh".to_string()),
            prompt_preview: Some(
                "Verify regenerated patch, Meson, Valgrind, RPM 0.2.2, and syntax".to_string(),
            ),
            output_preview: None,
            is_swarm: true,
            status: if with_mixed_states {
                SubagentStatus::Waiting
            } else {
                SubagentStatus::Completed
            },
        },
        SubagentItem {
            tool_call_id: "sa-reviewer".to_string(),
            child_session_id: Some("child-reviewer-005".to_string()),
            parent_session_id: "sess-main".to_string(),
            role: "reviewer".to_string(),
            roster_name: Some("reviewer".to_string()),
            type_name: Some("swarm".to_string()),
            model: Some("gemini-4-neon-xhigh".to_string()),
            prompt_preview: Some(
                "Independent Gemini 4 Neon review before CI dry-run retest".to_string(),
            ),
            output_preview: Some("Approved".to_string()),
            is_swarm: true,
            status: SubagentStatus::Completed,
        },
        SubagentItem {
            tool_call_id: "sa-monitor".to_string(),
            child_session_id: Some("child-monitor-006".to_string()),
            parent_session_id: "sess-main".to_string(),
            role: "monitor".to_string(),
            roster_name: Some("monitor".to_string()),
            type_name: Some("swarm".to_string()),
            model: Some("gemini-4-hydrogen-xhigh".to_string()),
            prompt_preview: Some("Monitor swarm board for stalls and report blockers".to_string()),
            output_preview: None,
            is_swarm: true,
            status: if with_mixed_states {
                SubagentStatus::Failed
            } else {
                SubagentStatus::Completed
            },
        },
    ]
}

fn build_populated_sidebar() -> Sidebar {
    let sb = Sidebar::new();
    let proj1 = repo_root_dir();
    let proj2 = proj1
        .parent()
        .map(|p| p.join("goodix-gm168"))
        .unwrap_or_else(|| PathBuf::from("/tmp/goodix-gm168"));
    sb.sync_projects(
        &[
            WorkspaceEntry {
                path: proj1.clone(),
                collapsed: false,
            },
            WorkspaceEntry {
                path: proj2.clone(),
                collapsed: false,
            },
        ],
        &proj1,
    );
    sb.set_project_git_branch(&proj1, Some("master"), 6);
    sb.set_project_git_branch(&proj2, Some("v0.2.2"), 0);

    let mut s1 = SessionSummaryItem::new("sess-1".into(), proj1.clone(), None, Vec::new());
    s1.title = "UX audit & Swarm redesign".into();
    s1.has_custom_title = true;
    s1.pinned = true;
    s1.status = SessionStatus::Streaming;
    s1.updated_at = Some("2026-12-13T08:40:00Z".into());

    let mut s2 = SessionSummaryItem::new("sess-2".into(), proj1.clone(), None, Vec::new());
    s2.title = "Phase 3b composer & rewind".into();
    s2.status = SessionStatus::AwaitingPermission;
    s2.updated_at = Some("2026-12-13T07:15:00Z".into());

    let mut s3 = SessionSummaryItem::new("sess-3".into(), proj1.clone(), None, Vec::new());
    s3.title = "Fix GTK4 symbolic icon pipeline".into();
    s3.unread_done = true;
    s3.updated_at = Some("2026-12-12T22:10:00Z".into());

    let mut s4 = SessionSummaryItem::new("sess-4".into(), proj2.clone(), None, Vec::new());
    s4.title = "Add Ubuntu/Debian (.deb) and Arch packaging".into();
    s4.unread_error = true;
    s4.updated_at = Some("2026-12-12T18:05:00Z".into());

    sb.add_sessions_batch(&[s1, s2, s3, s4]);
    sb.set_inbox(vec![
        InboxEntry {
            session_id: "sess-2".into(),
            title: "Phase 3b composer & rewind".into(),
            project_label: "agy-adwaita".into(),
            kind: InboxKind::AwaitingPermission,
            time_label: Some("12m".into()),
        },
        InboxEntry {
            session_id: "sess-4".into(),
            title: "Add Ubuntu/Debian (.deb) and Arch packaging".into(),
            project_label: "goodix-gm168".into(),
            kind: InboxKind::Error,
            time_label: Some("1h".into()),
        },
        InboxEntry {
            session_id: "sess-3".into(),
            title: "Fix GTK4 symbolic icon pipeline".into(),
            project_label: "agy-adwaita".into(),
            kind: InboxKind::Done,
            time_label: Some("3h".into()),
        },
    ]);
    sb.set_connection_state(ConnectionState::Connected, Some("agy acp connected"));
    sb.set_account_data(SidebarAccountData {
        account: sample_account(),
        auth_required: false,
        auth_methods: Vec::new(),
        connection_summary: "agy acp · Gemini 4 Neon".into(),
        quota: Some(sample_quota()),
    });
    sb
}

fn build_populated_composer(on_start: bool) -> Composer {
    let c = Composer::new();
    c.set_cwd(repo_root_dir());
    c.set_connected(true);
    c.set_on_start_screen(on_start);
    c.set_session_controls(Some(&sample_modes()), &sample_config_options());
    c.set_git_info(Some(&sample_git_info()));
    c.add_attachment(ComposerAttachment::File {
        path: PathBuf::from("crates/agy-adwaita/src/ui/chat_view/swarm_card.rs"),
        display_label: "swarm_card.rs".into(),
    });
    c
}

fn noop_md_callbacks() -> MarkdownCallbacks {
    MarkdownCallbacks {
        on_toast: Rc::new(|_| {}),
        on_open_uri: Rc::new(|_| {}),
        on_preview: Some(Rc::new(|_| {})),
        render_inline_diagram: None,
        session_cwd: Some(repo_root_dir()),
        code_line_numbers: Rc::new(Cell::new(true)),
    }
}

fn make_tool_call(
    id: &str,
    title: &str,
    kind: ToolKind,
    status: ToolCallStatus,
    raw_input: Option<serde_json::Value>,
    content: Vec<ToolCallContent>,
    locations: Vec<ToolCallLocation>,
) -> ToolCallInfo {
    ToolCallInfo {
        tool_call_id: id.into(),
        title: title.into(),
        kind: Some(kind),
        status: Some(status),
        content,
        locations,
        raw_input,
        raw_output: None,
        extra: Map::new(),
    }
}

fn build_populated_chat_view(mixed_swarm: bool) -> ChatView {
    let chat = ChatView::new(
        "sess-main".into(),
        noop_md_callbacks(),
        840,
        false,
        true,
        Rc::new(|| {}),
        Rc::new(|_| {}),
        Rc::new(|_| {}),
        Rc::new(|_, _| {}),
        Rc::new(|_| {}),
    );

    chat.append_user_message_with_attachments(
        "Собери мультидистрибутивный packaging (.deb, Arch PKGBUILD, RPM) и прогони проверку роем.",
        &[ComposerAttachment::File {
            path: PathBuf::from(".github/workflows/release-rpm.yml"),
            display_label: "release-rpm.yml".into(),
        }],
    );

    // Thought
    chat.handle_session_update(SessionUpdate::AgentThoughtChunk {
        content: ContentBlock::text(
            "Сначала проверю текущие workflow-файлы, policy и драйвер, затем разобью задачи по воркерам роя.",
        ),
    });

    // Plan
    chat.handle_session_update(SessionUpdate::Plan {
        entries: vec![
            PlanEntry {
                content: "Implement Debian, Arch, and CI packaging".into(),
                priority: None,
                status: PlanEntryStatus::Completed,
                extra: Map::new(),
            },
            PlanEntry {
                content: "Update docs and CHANGELOG for v0.2.2".into(),
                priority: None,
                status: PlanEntryStatus::Completed,
                extra: Map::new(),
            },
            PlanEntry {
                content: "Verify builds offline and Neon audit".into(),
                priority: None,
                status: PlanEntryStatus::Completed,
                extra: Map::new(),
            },
            PlanEntry {
                content: "Test release CI and publish v0.2.2-experimental".into(),
                priority: None,
                status: PlanEntryStatus::InProgress,
                extra: Map::new(),
            },
        ],
    });

    // Several tools inside TaskActivityCard
    for i in 1..=6 {
        let id = format!("tc-read-{i}");
        chat.handle_session_update(SessionUpdate::ToolCall(make_tool_call(
            &id,
            &format!("Read driver/file_{i}.c"),
            ToolKind::Read,
            ToolCallStatus::Completed,
            None,
            Vec::new(),
            vec![ToolCallLocation {
                path: format!("driver/file_{i}.c"),
                line: Some(1),
            }],
        )));
    }
    chat.handle_session_update(SessionUpdate::ToolCall(make_tool_call(
        "tc-search-1",
        "Search openssl-3 in packaging/",
        ToolKind::Search,
        ToolCallStatus::Completed,
        None,
        Vec::new(),
        Vec::new(),
    )));
    chat.handle_session_update(SessionUpdate::ToolCall(make_tool_call(
        "tc-cmd-1",
        "cargo test --workspace",
        ToolKind::Execute,
        ToolCallStatus::Completed,
        Some(json!({"command": "meson test -C build --print-errorlogs"})),
        vec![ToolCallContent::Content {
            content: ContentBlock::text("Ok: 18/18 tests passed"),
        }],
        Vec::new(),
    )));
    chat.handle_session_update(SessionUpdate::ToolCall(make_tool_call(
        "tc-edit-1",
        "Edit plan.json",
        ToolKind::Edit,
        ToolCallStatus::Completed,
        None,
        vec![ToolCallContent::Diff {
            path: "plan.json".into(),
            old_text: Some("{\n  \"version\": \"0.2.1\"\n}\n".into()),
            new_text: "{\n  \"version\": \"0.2.2\",\n  \"targets\": [\"deb\", \"arch\", \"rpm\"]\n}\n".into(),
        }],
        vec![ToolCallLocation {
            path: "plan.json".into(),
            line: Some(1),
        }],
    )));

    // Swarm title + 6 workers
    chat.handle_session_update(SessionUpdate::ToolCall(make_tool_call(
        "sw-title",
        "swarm",
        ToolKind::Other("swarm".into()),
        ToolCallStatus::Completed,
        Some(json!({
            "action": "title",
            "title": "Add Ubuntu/Debian (.deb) and Arch (PKGBUILD/.pkg.tar.zst) packaging for v0.2.2"
        })),
        Vec::new(),
        Vec::new(),
    )));

    let workers = [
        (
            "policy",
            "gemini-4-hydrogen-xhigh",
            "You own driver/gm168_capture_policy.h, driver/gm168_timeouts.h, and tests/test_policy.c.",
            ToolCallStatus::Completed,
        ),
        (
            "driver",
            "gemini-4-hydrogen-xhigh",
            "You own driver/goodix_gm168.c ONLY. Do NOT edit driver/gm168_capture_policy.h.",
            if mixed_swarm {
                ToolCallStatus::InProgress
            } else {
                ToolCallStatus::Completed
            },
        ),
        (
            "docs",
            "gemini-4-hydrogen-xhigh",
            "You own documentation synchronization ONLY (CHANGELOG.md, README.md, INSTALL.md).",
            ToolCallStatus::Completed,
        ),
        (
            "verifier",
            "gemini-4-hydrogen-xhigh",
            "You are the build & test verifier. Do NOT edit any source, test, or doc files.",
            ToolCallStatus::Completed,
        ),
        (
            "reviewer",
            "gemini-4-neon-xhigh",
            "You are the independent Gemini 4 Neon reviewer (read-only; do NOT edit files).",
            ToolCallStatus::Completed,
        ),
        (
            "monitor",
            "gemini-4-hydrogen-xhigh",
            "You are this swarm's stall monitor. Load the swarm_monitor skill and follow it.",
            if mixed_swarm {
                ToolCallStatus::Failed
            } else {
                ToolCallStatus::Completed
            },
        ),
    ];

    for (idx, (name, model, brief, status)) in workers.iter().enumerate() {
        let id = format!("sw-add-{idx}");
        chat.handle_session_update(SessionUpdate::ToolCall(make_tool_call(
            &id,
            "swarm",
            ToolKind::Other("swarm".into()),
            ToolCallStatus::InProgress,
            Some(json!({
                "action": "add",
                "name": name,
                "model": model,
                "brief": brief
            })),
            Vec::new(),
            Vec::new(),
        )));
        if *status != ToolCallStatus::InProgress {
            chat.handle_session_update(SessionUpdate::ToolCallUpdate(ToolCallUpdateInfo {
                tool_call_id: id,
                title: None,
                kind: None,
                status: Some(status.clone()),
                content: Some(vec![ToolCallContent::Content {
                    content: ContentBlock::text(format!("worker `{name}` finished cleanly")),
                }]),
                locations: None,
                raw_input: None,
                raw_output: Some(json!({ "status": if *status == ToolCallStatus::Failed { "failed" } else { "completed" } })),
                extra: Map::new(),
            }));
        }
    }

    // Assistant markdown response
    chat.handle_session_update(SessionUpdate::AgentMessageChunk {
        content: ContentBlock::text(
            "Multi-distro packaging and release CI (`v0.3.0`: Fedora, Ubuntu 26.04, Debian 13, and Arch Linux) passed all metadata checks and test suites.\n\n### Package Matrix\n\n| Distribution | Format | Status |\n| --- | --- | --- |\n| Fedora 43–45 | `.rpm` | Ready |\n| Ubuntu 26.04 / Debian 13 | `.deb` | Ready |\n| Arch Linux | `.pkg.tar.zst` | Ready |\n\n```bash\ncargo test --workspace --locked\n```\n",
        ),
    });

    chat.finish_turn(
        &StopReason::EndTurn,
        Some(&TokenUsage {
            input_tokens: 42_500,
            output_tokens: 1_840,
            total_tokens: 44_340,
            thought_tokens: 610,
            cached_read_tokens: 38_100,
            cached_write_tokens: 1_200,
            extra: Map::new(),
        }),
    );

    chat
}

fn build_header_chrome(title: &str, with_usage: bool) -> adw::HeaderBar {
    let header = adw::HeaderBar::builder()
        .css_classes(["clean-headerbar"])
        .build();
    let sb_btn = gtk::Button::builder()
        .icon_name("agy-sidebar-left-symbolic")
        .css_classes(["flat"])
        .build();
    header.pack_start(&sb_btn);

    let title_lbl = gtk::Label::builder()
        .label(title)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .css_classes(["heading"])
        .build();
    header.set_title_widget(Some(&title_lbl));

    let pv_btn = gtk::Button::builder()
        .icon_name("agy-sidebar-right-symbolic")
        .css_classes(["flat"])
        .build();
    header.pack_end(&pv_btn);

    if with_usage {
        let pill = gtk::Button::builder()
            .label("505.6k/1.0M")
            .css_classes(["flat", "usage-pill"])
            .build();
        header.pack_end(&pill);
    }
    header
}

fn capture_theme_suite(app: &adw::Application, theme_tag: &str, scheme: adw::ColorScheme) {
    adw::StyleManager::default().set_color_scheme(scheme);
    let out_dir = audit_out_dir();
    std::fs::create_dir_all(&out_dir).expect("create ux_audit out_dir");

    // 1. Start screen + Sidebar + Composer
    {
        let win = adw::Window::builder()
            .application(app)
            .default_width(1360)
            .default_height(840)
            .build();
        let split = adw::OverlaySplitView::builder()
            .min_sidebar_width(240.0)
            .max_sidebar_width(300.0)
            .show_sidebar(true)
            .build();
        let sidebar = build_populated_sidebar();
        split.set_sidebar(Some(sidebar.widget()));

        let content_tv = adw::ToolbarView::new();
        content_tv.add_top_bar(&build_header_chrome("New Chat", false));
        let start_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .vexpand(true)
            .valign(gtk::Align::Center)
            .spacing(14)
            .margin_start(24)
            .margin_end(24)
            .build();

        let proj_inner = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(6)
            .valign(gtk::Align::Center)
            .build();
        let proj_icon = gtk::Image::from_icon_name("agy-folder-symbolic");
        proj_icon.add_css_class("dim-label");
        proj_inner.append(&proj_icon);
        proj_inner.append(&gtk::Label::new(Some("agy-adwaita")));
        let proj_chev = gtk::Image::from_icon_name("agy-chevron-down-symbolic");
        proj_chev.add_css_class("dim-label");
        proj_inner.append(&proj_chev);
        let proj_btn = gtk::Button::builder()
            .child(&proj_inner)
            .halign(gtk::Align::Start)
            .css_classes(["flat", "start-project-btn"])
            .build();
        let proj_clamp = adw::Clamp::builder()
            .maximum_size(800)
            .child(&proj_btn)
            .build();
        start_box.append(&proj_clamp);

        let composer = build_populated_composer(true);
        start_box.append(composer.widget());
        content_tv.set_content(Some(&start_box));
        split.set_content(Some(&content_tv));
        win.set_content(Some(&split));

        pump_and_capture(
            &win,
            &win,
            &out_dir.join(format!("01_start_{theme_tag}.png")),
            180,
        );
        win.close();
    }

    // 2. Main Chat + Swarm + Right PreviewPane (Agent Tab)
    {
        let win = adw::Window::builder()
            .application(app)
            .default_width(1420)
            .default_height(980)
            .build();

        let hbox = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .vexpand(true)
            .hexpand(true)
            .build();
        hbox.set_size_request(1420, 960);

        // Left: chat column
        let chat_tv = adw::ToolbarView::new();
        chat_tv.add_css_class("main-canvas");
        chat_tv.set_hexpand(true);
        chat_tv.add_top_bar(&build_header_chrome("Check Logs After Update", true));
        let chat_col = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .vexpand(true)
            .build();
        let chat = build_populated_chat_view(true);
        let composer = build_populated_composer(false);
        chat_col.append(chat.widget());
        chat_col.append(composer.widget());
        chat_tv.set_content(Some(&chat_col));

        let sep = gtk::Separator::new(gtk::Orientation::Vertical);

        // Right: PreviewPane on Agent tab
        let preview = PreviewPane::new(Rc::new(Cell::new(true)));
        preview.widget().set_width_request(560);
        preview.set_agent_state(
            Some("sess-main"),
            Some("Add Ubuntu/Debian (.deb) and Arch (PKGBUILD/.pkg.tar.zst) packaging for v0.2.2"),
            &sample_todos(),
            &sample_subagents(true),
        );
        preview.show_agent_tab();

        hbox.add_css_class("main-canvas");
        hbox.append(&chat_tv);
        hbox.append(&sep);
        hbox.append(preview.widget());
        win.set_content(Some(&hbox));

        // First capture scrolled near top so TaskActivityCard + full InlineSwarmCard are visible!
        if let Some(scrolled) = chat
            .widget()
            .first_child()
            .and_then(|w| w.downcast::<gtk::ScrolledWindow>().ok())
        {
            scrolled.vadjustment().set_value(0.0);
        }
        pump_and_capture(
            &win,
            &hbox,
            &out_dir.join(format!("02_chat_swarm_top_{theme_tag}.png")),
            300,
        );
        // Also capture scrolled to bottom (Markdown table + code block + RecapCard + Composer)
        if let Some(scrolled) = chat
            .widget()
            .first_child()
            .and_then(|w| w.downcast::<gtk::ScrolledWindow>().ok())
        {
            let vadj = scrolled.vadjustment();
            vadj.set_value(vadj.upper());
        }
        pump_and_capture(
            &win,
            &hbox,
            &out_dir.join(format!("02_chat_swarm_bottom_{theme_tag}.png")),
            200,
        );
        win.close();
    }

    // 3. Chat Cards Gallery (Completed + Live Running TaskCard, Clarification, Local Shell, Error)
    {
        let win = adw::Window::builder()
            .application(app)
            .default_width(920)
            .default_height(1040)
            .build();
        win.add_css_class("main-canvas");
        let chat = ChatView::new(
            "sess-gallery".into(),
            noop_md_callbacks(),
            840,
            false,
            true,
            Rc::new(|| {}),
            Rc::new(|_| {}),
            Rc::new(|_| {}),
            Rc::new(|_, _| {}),
            Rc::new(|_| {}),
        );

        // First: completed TaskActivityCard with plan + file chip
        chat.handle_session_update(SessionUpdate::Plan {
            entries: vec![
                PlanEntry {
                    content: "Audit all 106 symbolic icons in GTK4".into(),
                    priority: None,
                    status: PlanEntryStatus::Completed,
                    extra: Map::new(),
                },
                PlanEntry {
                    content: "Polish TaskActivityCard and Swarm rows".into(),
                    priority: None,
                    status: PlanEntryStatus::Completed,
                    extra: Map::new(),
                },
                PlanEntry {
                    content: "Run cargo test and verify Dark/Light screenshots".into(),
                    priority: None,
                    status: PlanEntryStatus::Completed,
                    extra: Map::new(),
                },
            ],
        });
        chat.handle_session_update(SessionUpdate::ToolCall(make_tool_call(
            "gal-read-1",
            "Read src/style.css",
            ToolKind::Read,
            ToolCallStatus::Completed,
            None,
            Vec::new(),
            Vec::new(),
        )));
        chat.handle_session_update(SessionUpdate::ToolCall(make_tool_call(
            "gal-edit-1",
            "Edit src/ui/swarm_style.rs",
            ToolKind::Edit,
            ToolCallStatus::Completed,
            None,
            vec![ToolCallContent::Diff {
                path: "crates/agy-adwaita/src/ui/swarm_style.rs".into(),
                old_text: Some("let a = 1;\n".into()),
                new_text: "let a = 2;\nlet b = 3;\n".into(),
            }],
            vec![ToolCallLocation {
                path: "crates/agy-adwaita/src/ui/swarm_style.rs".into(),
                line: Some(10),
            }],
        )));

        // Clarification card
        chat.handle_session_update(SessionUpdate::ToolCall(make_tool_call(
            "gal-ask-1",
            "ask_question",
            ToolKind::Other("clarification".into()),
            ToolCallStatus::InProgress,
            Some(json!({
                "questions": [{
                    "question": "Какие иконки использовать для воркеров роя?",
                    "is_multi_select": false,
                    "options": [
                        "(Recommended) Ролевые иконки Tabler + пчёлка для роя",
                        "Единые цветные пчёлки для всех воркеров",
                        "Минимальные цветные точки без иконок"
                    ]
                }]
            })),
            Vec::new(),
            Vec::new(),
        )));

        // Live running TaskActivityCard (active spinner + running step!)
        chat.handle_session_update(SessionUpdate::Plan {
            entries: vec![
                PlanEntry {
                    content: "Fix avatar expand propagation".into(),
                    priority: None,
                    status: PlanEntryStatus::Completed,
                    extra: Map::new(),
                },
                PlanEntry {
                    content: "Running cargo check --workspace".into(),
                    priority: None,
                    status: PlanEntryStatus::InProgress,
                    extra: Map::new(),
                },
            ],
        });
        chat.handle_session_update(SessionUpdate::ToolCall(make_tool_call(
            "gal-live-cmd",
            "cargo check --workspace --all-targets",
            ToolKind::Execute,
            ToolCallStatus::InProgress,
            Some(json!({"command": "cargo check --workspace --all-targets"})),
            Vec::new(),
            Vec::new(),
        )));

        // Local shell output + Error
        chat.append_local_shell_output(
            "git status --short",
            " M crates/agy-adwaita/src/style.css\n M crates/agy-adwaita/src/ui/chat_view/task_card.rs",
            false,
            |_| {},
        );
        chat.append_error("ACP transport disconnected: EOF while reading frame");

        win.set_content(Some(chat.widget()));
        if let Some(scrolled) = chat
            .widget()
            .first_child()
            .and_then(|w| w.downcast::<gtk::ScrolledWindow>().ok())
        {
            scrolled.vadjustment().set_value(0.0);
        }
        pump_and_capture(
            &win,
            &win,
            &out_dir.join(format!("03_cards_gallery_{theme_tag}.png")),
            220,
        );
        win.close();
    }

    // 4. PreviewPane Panels Side-by-Side: Git + Files + Diff Viewer
    {
        let win = adw::Window::builder()
            .application(app)
            .default_width(1460)
            .default_height(860)
            .build();
        let row = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .homogeneous(false)
            .vexpand(true)
            .hexpand(true)
            .build();

        let cwd = repo_root_dir();

        // Panel A: Git
        let pv_git = PreviewPane::new(Rc::new(Cell::new(true)));
        pv_git.set_workspace(&cwd, &[]);
        pv_git.set_git_info(Some(&sample_git_info()));
        pv_git.set_git_log(&sample_commits());
        pv_git.show_git_tab();

        // Panel B: Files
        let pv_files = PreviewPane::new(Rc::new(Cell::new(true)));
        pv_files.set_workspace(&cwd, &[]);
        pv_files.set_git_info(Some(&sample_git_info()));
        pv_files.show_files_tab();

        // Panel C: Viewer (Diff + Objects)
        let pv_view = PreviewPane::new(Rc::new(Cell::new(true)));
        pv_view.set_workspace(&cwd, &[]);
        let sample_item = PreviewItem {
            id: "diff-1".into(),
            title: "swarm_style.rs".into(),
            subtitle: Some("crates/agy-adwaita/src/ui/swarm_style.rs".into()),
            icon_name: "agy-git-diff-symbolic",
            badge: Some("+14 -6".into()),
            kind: PreviewObjectKind::Diff {
                path: "crates/agy-adwaita/src/ui/swarm_style.rs".into(),
                old_text: "pub fn build_worker_avatar(icon_name: &str) -> gtk::Box {\n    let b = gtk::Box::new(gtk::Orientation::Horizontal, 0);\n    b\n}\n".into(),
                new_text: "pub fn build_worker_avatar(icon_name: &str, color: &str, running: bool) -> gtk::Box {\n    let b = gtk::Box::builder()\n        .halign(gtk::Align::Center)\n        .valign(gtk::Align::Center)\n        .css_classes([\"swarm-worker-avatar\", color])\n        .build();\n    b\n}\n".into(),
                added: 7,
                removed: 3,
            },
        };
        pv_view.set_session_items(&[sample_item.clone()]);
        pv_view.show_item(sample_item);

        row.append(pv_git.widget());
        row.append(&gtk::Separator::new(gtk::Orientation::Vertical));
        row.append(pv_files.widget());
        row.append(&gtk::Separator::new(gtk::Orientation::Vertical));
        row.append(pv_view.widget());

        win.set_content(Some(&row));
        pump_and_capture(
            &win,
            &win,
            &out_dir.join(format!("04_preview_panels_{theme_tag}.png")),
            260,
        );
        win.close();
    }

    // 5. StatsWindow
    {
        let stats = StatsWindow::new(app, || {}, || {}, || {});
        let mut s1 = SessionSummaryItem::new(
            "sess-1".into(),
            repo_root_dir(),
            None,
            Vec::new(),
        );
        s1.title = "UX audit & Swarm redesign".into();
        s1.usage.cumulative_input = 185_400;
        s1.usage.cumulative_cached_read = 142_200;
        s1.usage.context_used = 505_600;
        s1.usage.context_size = 1_000_000;

        stats.update(StatsDashboardData {
            account: sample_account(),
            quota: Some(sample_quota()),
            quota_loading: false,
            quota_error: None,
            run_stats: LifetimeStats {
                turns: 14,
                input_tokens: 210_000,
                cached_read_tokens: 162_000,
                cached_write_tokens: 18_400,
                output_tokens: 24_500,
                thought_tokens: 9_800,
                total_tokens: 244_300,
            },
            lifetime_stats: LifetimeStats {
                turns: 318,
                input_tokens: 5_420_000,
                cached_read_tokens: 4_310_000,
                cached_write_tokens: 420_000,
                output_tokens: 612_000,
                thought_tokens: 210_000,
                total_tokens: 6_242_000,
            },
            active_context: Some((505_600, 1_000_000)),
            sessions: vec![s1],
        });
        stats.present();

        // Find the StatsWindow's adw::Window via app.windows()
        if let Some(w) = app.windows().into_iter().last() {
            pump_and_capture(
                &w,
                &w,
                &out_dir.join(format!("05_stats_{theme_tag}.png")),
                200,
            );
            w.set_hide_on_close(false);
            w.close();
        }
    }

    // 6. PreferencesDialog + CommandPalette on an ApplicationWindow
    {
        let host = adw::ApplicationWindow::builder()
            .application(app)
            .default_width(820)
            .default_height(700)
            .build();
        host.set_content(Some(&gtk::Box::new(gtk::Orientation::Vertical, 0)));
        host.present();
        pump_ms(160);

        present_preferences_dialog(
            &host,
            AppSettings::default(),
            AgyCliSettings::default(),
            Some(repo_root_dir()),
            2,
            None,
            "Подключено · agy acp (v0.3.5)",
            PreferencesPageTarget::Agent,
            PreferencesCallbacks {
                on_apply_connection: Box::new(|_, _| {}),
                on_live_settings_changed: Box::new(|_| {}),
                on_restore_hidden_sessions: Box::new(|| 0),
                on_open_file: Box::new(|_| {}),
                on_preview_file: Box::new(|_| {}),
                on_toggle_mcp_cli: Box::new(|_, _| {}),
                on_toggle_plugin_cli: Box::new(|_, _| {}),
                on_customizations_changed: Box::new(|| {}),
                on_check_updates: Box::new(|| {}),
                on_open_update_dialog: Box::new(|| {}),
                on_toast: Box::new(|_| {}),
            },
        );
        pump_ms(320);
        let host_win: &gtk::Window = host.upcast_ref();
        if let Some(dlg) = host.visible_dialog() {
            pump_and_capture(
                &host,
                &dlg,
                &out_dir.join(format!("06_preferences_{theme_tag}.png")),
                200,
            );
            dlg.force_close();
        } else {
            let dlg_win = app
                .windows()
                .into_iter()
                .find(|w| w != host_win)
                .unwrap_or_else(|| host_win.clone());
            pump_and_capture(
                &dlg_win,
                &dlg_win,
                &out_dir.join(format!("06_preferences_{theme_tag}.png")),
                200,
            );
            if &dlg_win != host_win {
                dlg_win.close();
            }
        }
        host.close();
    }

    // 7. CommandPalette
    {
        let host = adw::ApplicationWindow::builder()
            .application(app)
            .default_width(720)
            .default_height(540)
            .build();
        host.set_content(Some(&gtk::Box::new(gtk::Orientation::Vertical, 0)));
        host.present();
        pump_ms(160);

        present_command_palette(
            &host,
            vec![
                PaletteItem {
                    title: "Новый чат".into(),
                    subtitle: "Создать новую сессию в agy-adwaita".into(),
                    icon_name: "agy-message-plus-symbolic",
                    shortcut: Some("Ctrl+N"),
                    action: PaletteAction::NewChat,
                },
                PaletteItem {
                    title: "Открыть панель Git".into(),
                    subtitle: "Изменения, стейджинг, коммиты".into(),
                    icon_name: "agy-git-branch-symbolic",
                    shortcut: Some("Ctrl+Shift+G"),
                    action: PaletteAction::OpenGit,
                },
                PaletteItem {
                    title: "Открыть Swarm / Агент".into(),
                    subtitle: "План шагов и доска мультиагентов".into(),
                    icon_name: "agy-subagent-symbolic",
                    shortcut: None,
                    action: PaletteAction::OpenAgentTab,
                },
                PaletteItem {
                    title: "Лимиты и статистика".into(),
                    subtitle: "Квоты, токены и кэш".into(),
                    icon_name: "agy-gauge-symbolic",
                    shortcut: Some("Ctrl+Shift+U"),
                    action: PaletteAction::OpenStats,
                },
                PaletteItem {
                    title: "Настройки".into(),
                    subtitle: "Агент, MCP, прокси, интерфейс".into(),
                    icon_name: "agy-settings-symbolic",
                    shortcut: Some("Ctrl+,"),
                    action: PaletteAction::OpenPreferences,
                },
                PaletteItem {
                    title: "crates/agy-adwaita/src/ui/swarm_style.rs".into(),
                    subtitle: "Файл проекта".into(),
                    icon_name: "agy-file-code-symbolic",
                    shortcut: None,
                    action: PaletteAction::OpenFile(PathBuf::from(
                        "crates/agy-adwaita/src/ui/swarm_style.rs",
                    )),
                },
            ],
            |_| {},
        );
        pump_ms(320);
        let host_win: &gtk::Window = host.upcast_ref();
        if let Some(dlg) = host.visible_dialog() {
            pump_and_capture(
                &host,
                &dlg,
                &out_dir.join(format!("07_palette_{theme_tag}.png")),
                200,
            );
            dlg.force_close();
        } else {
            let dlg_win = app
                .windows()
                .into_iter()
                .find(|w| w != host_win)
                .unwrap_or_else(|| host_win.clone());
            pump_and_capture(
                &dlg_win,
                &dlg_win,
                &out_dir.join(format!("07_palette_{theme_tag}.png")),
                200,
            );
            if &dlg_win != host_win {
                dlg_win.close();
            }
        }
        host.close();
    }

    // 8. Real GTK4 Icon Audit Grid (ALL 106 bundled icons rendered via real GtkImage + Button + Avatar!)
    {
        let win = adw::Window::builder()
            .application(app)
            .default_width(1460)
            .default_height(1140)
            .build();
        let outer = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(8)
            .margin_top(14)
            .margin_bottom(14)
            .margin_start(14)
            .margin_end(14)
            .build();
        let hdr = gtk::Label::builder()
            .label(format!(
                "Real GTK4 Icon Audit ({theme_tag}) — {} bundled symbolic icons (Avatar 28px · Flat Button · 14px inline)",
                BUNDLED_SYMBOLIC_ICONS.len()
            ))
            .halign(gtk::Align::Start)
            .css_classes(["title-4"])
            .build();
        outer.append(&hdr);

        let flow = gtk::FlowBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .homogeneous(true)
            .max_children_per_line(6)
            .min_children_per_line(6)
            .row_spacing(6)
            .column_spacing(6)
            .build();

        for (i, icon_name) in BUNDLED_SYMBOLIC_ICONS.iter().enumerate() {
            let cell = gtk::Box::builder()
                .orientation(gtk::Orientation::Horizontal)
                .spacing(6)
                .valign(gtk::Align::Center)
                .css_classes(["card"])
                .build();
            cell.set_margin_top(1);
            cell.set_margin_bottom(1);

            let inner = gtk::Box::builder()
                .orientation(gtk::Orientation::Horizontal)
                .spacing(6)
                .margin_top(4)
                .margin_bottom(4)
                .margin_start(6)
                .margin_end(6)
                .valign(gtk::Align::Center)
                .build();

            let color_cls = format!("swarm-color-{}", i % 8);
            let avatar = build_worker_avatar(icon_name, &color_cls, false);
            let btn = gtk::Button::builder()
                .icon_name(*icon_name)
                .css_classes(["flat", "circular"])
                .build();
            let small = gtk::Image::from_icon_name(icon_name);
            small.set_pixel_size(14);
            let short = icon_name
                .trim_start_matches("agy-")
                .trim_end_matches("-symbolic");
            let lbl = gtk::Label::builder()
                .label(short)
                .xalign(0.0)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .css_classes(["caption"])
                .build();

            inner.append(&avatar);
            inner.append(&btn);
            inner.append(&small);
            inner.append(&lbl);
            cell.append(&inner);
            flow.insert(&cell, -1);
        }

        outer.append(&flow);
        win.set_content(Some(&outer));
        pump_and_capture(
            &win,
            &win,
            &out_dir.join(format!("08_icons_gtk_{theme_tag}.png")),
            260,
        );
        win.close();
    }
}

#[test]
#[ignore = "Headless visual UX screenshot audit (run under gtk4-broadwayd)"]
fn capture_all_ux_screenshots() {
    adw::init().expect("adw::init");
    crate::load_css();
    crate::icons::setup_icons();

    let app = adw::Application::builder()
        .application_id("io.github.agy.Desktop.UxAudit")
        .build();
    app.register(None::<&gtk::gio::Cancellable>)
        .expect("register test app");

    capture_theme_suite(&app, "dark", adw::ColorScheme::ForceDark);
    capture_theme_suite(&app, "light", adw::ColorScheme::ForceLight);
}

#[test]
#[ignore = "Headless visual audit of all 5 PreferencesDialog pages (run under gtk4-broadwayd)"]
fn capture_preferences_screenshots() {
    adw::init().expect("adw::init");
    crate::load_css();
    crate::icons::setup_icons();

    let app = adw::Application::builder()
        .application_id("io.github.agy.Desktop.PrefAudit")
        .build();
    app.register(None::<&gtk::gio::Cancellable>)
        .expect("register pref audit app");

    let out_dir = audit_out_dir();
    std::fs::create_dir_all(&out_dir).expect("create out_dir");

    let prefix = std::env::var("AGY_PREF_PREFIX").unwrap_or_else(|_| "pref".to_string());

    for (theme_tag, scheme) in [
        ("dark", adw::ColorScheme::ForceDark),
        ("light", adw::ColorScheme::ForceLight),
    ] {
        adw::StyleManager::default().set_color_scheme(scheme);
        let parent = adw::ApplicationWindow::builder()
            .application(&app)
            .default_width(820)
            .default_height(680)
            .build();
        let pages = crate::ui::preferences::build_pages_for_audit(
            &parent,
            AppSettings::default(),
            AgyCliSettings::default(),
            Some(repo_root_dir()),
            3,
            "Подключено · agy acp (v0.3.5)",
        );

        let stack = adw::ViewStack::new();
        let mut names = Vec::new();
        for p in pages {
            let name = p.name().map(|s| s.to_string()).unwrap_or_default();
            let title = p.title().to_string();
            let icon = p.icon_name().map(|s| s.to_string());
            let sp = stack.add_titled(&p, Some(&name), &title);
            if let Some(ic) = icon {
                sp.set_icon_name(Some(&ic));
            }
            names.push(name);
        }

        let switcher = adw::ViewSwitcher::builder()
            .stack(&stack)
            .policy(adw::ViewSwitcherPolicy::Wide)
            .build();
        let header = adw::HeaderBar::builder().title_widget(&switcher).build();
        let tv = adw::ToolbarView::new();
        tv.add_top_bar(&header);
        tv.set_content(Some(&stack));
        parent.set_content(Some(&tv));

        for (idx, name) in names.iter().enumerate() {
            stack.set_visible_child_name(name);
            let fname = format!("{prefix}_{:02}_{name}_{theme_tag}.png", idx + 1);
            pump_and_capture(&parent, &parent, &out_dir.join(fname), 160);
        }
        parent.close();
    }
}

#[test]
#[ignore = "Generate README showcase screenshots into assets/screenshots (run under gtk4-broadwayd)"]
fn capture_readme_screenshots() {
    adw::init().expect("adw::init");
    crate::load_css();
    crate::icons::setup_icons();

    let app = adw::Application::builder()
        .application_id("io.github.agy.Desktop.ReadmeShots")
        .build();
    app.register(None::<&gtk::gio::Cancellable>)
        .expect("register readme shots app");

    let out_dir = std::env::var_os("AGY_README_SHOTS_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| repo_root_dir().join("assets/screenshots"));
    std::fs::create_dir_all(&out_dir).expect("create screenshots dir");

    // 1 & 2. Full 3-pane Workspace (Dark + Light)
    for (theme_tag, scheme) in [
        ("dark", adw::ColorScheme::ForceDark),
        ("light", adw::ColorScheme::ForceLight),
    ] {
        adw::StyleManager::default().set_color_scheme(scheme);
        let win = adw::Window::builder()
            .application(&app)
            .default_width(1480)
            .default_height(900)
            .build();

        let hbox = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .vexpand(true)
            .hexpand(true)
            .build();
        hbox.set_size_request(1480, 900);

        let sidebar = build_populated_sidebar();
        sidebar.widget().set_width_request(264);

        let chat_tv = adw::ToolbarView::new();
        chat_tv.add_css_class("main-canvas");
        chat_tv.set_hexpand(true);
        chat_tv.add_top_bar(&build_header_chrome("Release Packaging & CI", true));
        let chat_col = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .vexpand(true)
            .build();
        let chat = build_populated_chat_view(true);
        let composer = build_populated_composer(false);
        chat_col.append(chat.widget());
        chat_col.append(composer.widget());
        chat_tv.set_content(Some(&chat_col));

        let preview = PreviewPane::new(Rc::new(Cell::new(true)));
        preview.widget().set_width_request(460);
        preview.set_agent_state(
            Some("sess-main"),
            Some("Multi-distro packaging (RPM / DEB / Arch) & release workflow"),
            &sample_todos(),
            &sample_subagents(true),
        );
        preview.show_agent_tab();

        hbox.append(sidebar.widget());
        hbox.append(&gtk::Separator::new(gtk::Orientation::Vertical));
        hbox.append(&chat_tv);
        hbox.append(&gtk::Separator::new(gtk::Orientation::Vertical));
        hbox.append(preview.widget());

        win.set_content(Some(&hbox));
        pump_and_capture(
            &win,
            &win,
            &out_dir.join(format!("workspace-{theme_tag}.png")),
            320,
        );
        win.close();
    }

    // 3. Right Inspector Panels Trio (Dark): Git + Files + Diff Viewer
    adw::StyleManager::default().set_color_scheme(adw::ColorScheme::ForceDark);
    {
        let win = adw::Window::builder()
            .application(&app)
            .default_width(1440)
            .default_height(740)
            .build();
        let row = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .homogeneous(false)
            .vexpand(true)
            .hexpand(true)
            .build();

        let cwd = repo_root_dir();

        let pv_git = PreviewPane::new(Rc::new(Cell::new(true)));
        pv_git.widget().set_hexpand(true);
        pv_git.widget().set_width_request(440);
        pv_git.set_workspace(&cwd, &[]);
        pv_git.set_git_info(Some(&sample_git_info()));
        pv_git.set_git_log(&sample_commits());
        pv_git.show_git_tab();

        let pv_files = PreviewPane::new(Rc::new(Cell::new(true)));
        pv_files.widget().set_hexpand(true);
        pv_files.widget().set_width_request(440);
        pv_files.set_workspace(&cwd, &[]);
        pv_files.set_git_info(Some(&sample_git_info()));
        pv_files.show_files_tab();

        let pv_view = PreviewPane::new(Rc::new(Cell::new(true)));
        pv_view.widget().set_hexpand(true);
        pv_view.widget().set_width_request(560);
        pv_view.set_workspace(&cwd, &[]);
        let sample_item = PreviewItem {
            id: "diff-1".into(),
            title: "swarm_style.rs".into(),
            subtitle: Some("crates/agy-adwaita/src/ui/swarm_style.rs".into()),
            icon_name: "agy-git-diff-symbolic",
            badge: Some("+7 -3".into()),
            kind: PreviewObjectKind::Diff {
                path: "crates/agy-adwaita/src/ui/swarm_style.rs".into(),
                old_text: "pub fn build_worker_avatar(icon_name: &str) -> gtk::Box {\n    let b = gtk::Box::new(gtk::Orientation::Horizontal, 0);\n    b\n}\n".into(),
                new_text: "pub fn build_worker_avatar(icon_name: &str, color: &str, running: bool) -> gtk::Box {\n    let b = gtk::Box::builder()\n        .halign(gtk::Align::Center)\n        .valign(gtk::Align::Center)\n        .css_classes([\"swarm-worker-avatar\", color])\n        .build();\n    b\n}\n".into(),
                added: 7,
                removed: 3,
            },
        };
        pv_view.set_session_items(&[sample_item.clone()]);
        pv_view.show_item(sample_item);

        row.append(pv_git.widget());
        row.append(&gtk::Separator::new(gtk::Orientation::Vertical));
        row.append(pv_files.widget());
        row.append(&gtk::Separator::new(gtk::Orientation::Vertical));
        row.append(pv_view.widget());

        win.set_content(Some(&row));
        pump_and_capture(&win, &win, &out_dir.join("inspector-dark.png"), 280);
        win.close();
    }

    // 4. Stats & Quotas Window (Dark)
    {
        let stats = StatsWindow::new(&app, || {}, || {}, || {});
        let mut s1 = SessionSummaryItem::new(
            "sess-1".into(),
            repo_root_dir(),
            None,
            Vec::new(),
        );
        s1.title = "Release Packaging & CI".into();
        s1.usage.cumulative_input = 185_400;
        s1.usage.cumulative_cached_read = 142_200;
        s1.usage.context_used = 505_600;
        s1.usage.context_size = 1_000_000;

        stats.update(StatsDashboardData {
            account: sample_account(),
            quota: Some(sample_quota()),
            quota_loading: false,
            quota_error: None,
            run_stats: LifetimeStats {
                turns: 14,
                input_tokens: 210_000,
                cached_read_tokens: 162_000,
                cached_write_tokens: 18_400,
                output_tokens: 24_500,
                thought_tokens: 9_800,
                total_tokens: 244_300,
            },
            lifetime_stats: LifetimeStats {
                turns: 318,
                input_tokens: 5_420_000,
                cached_read_tokens: 4_310_000,
                cached_write_tokens: 420_000,
                output_tokens: 612_000,
                thought_tokens: 210_000,
                total_tokens: 6_242_000,
            },
            active_context: Some((505_600, 1_000_000)),
            sessions: vec![s1],
        });
        stats.present();

        if let Some(w) = app.windows().into_iter().last() {
            pump_and_capture(&w, &w, &out_dir.join("stats-dark.png"), 220);
            w.set_hide_on_close(false);
            w.close();
        }
    }

    // 5. Preferences (Interface page, Dark)
    {
        let parent = adw::ApplicationWindow::builder()
            .application(&app)
            .default_width(820)
            .default_height(660)
            .build();
        let pages = crate::ui::preferences::build_pages_for_audit(
            &parent,
            AppSettings::default(),
            AgyCliSettings::default(),
            Some(repo_root_dir()),
            3,
            "Connected · agy acp (v1.5.26)",
        );
        let stack = adw::ViewStack::new();
        for p in pages {
            let name = p.name().map(|s| s.to_string()).unwrap_or_default();
            let title = p.title().to_string();
            let icon = p.icon_name().map(|s| s.to_string());
            let sp = stack.add_titled(&p, Some(&name), &title);
            if let Some(ic) = icon {
                sp.set_icon_name(Some(&ic));
            }
        }
        let switcher = adw::ViewSwitcher::builder()
            .stack(&stack)
            .policy(adw::ViewSwitcherPolicy::Wide)
            .build();
        let header = adw::HeaderBar::builder().title_widget(&switcher).build();
        let tv = adw::ToolbarView::new();
        tv.add_top_bar(&header);
        tv.set_content(Some(&stack));
        parent.set_content(Some(&tv));
        pump_and_capture(&parent, &parent, &out_dir.join("preferences-dark.png"), 220);

        // 6. Preferences (Interface page, Dark — Theme, i18n EN/RU/ZH-CN, Colloid App Icon switcher)
        stack.set_visible_child_name("interface");
        pump_ms(140);
        pump_and_capture(
            &parent,
            &parent,
            &out_dir.join("preferences-interface-dark.png"),
            220,
        );
        parent.close();
    }

    // 7. Start Screen / New Chat (Dark)
    {
        let win = adw::Window::builder()
            .application(&app)
            .default_width(1280)
            .default_height(800)
            .build();
        let split = adw::OverlaySplitView::builder()
            .min_sidebar_width(250.0)
            .max_sidebar_width(290.0)
            .show_sidebar(true)
            .build();
        let sidebar = build_populated_sidebar();
        split.set_sidebar(Some(sidebar.widget()));

        let content_tv = adw::ToolbarView::new();
        content_tv.add_css_class("main-canvas");
        content_tv.add_top_bar(&build_header_chrome("New Chat", false));
        let start_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .vexpand(true)
            .valign(gtk::Align::Center)
            .spacing(14)
            .margin_start(24)
            .margin_end(24)
            .build();

        let proj_inner = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(6)
            .valign(gtk::Align::Center)
            .build();
        let proj_icon = gtk::Image::from_icon_name("agy-folder-symbolic");
        proj_icon.add_css_class("dim-label");
        proj_inner.append(&proj_icon);
        proj_inner.append(&gtk::Label::new(Some("antigravity-adwaita")));
        let proj_chev = gtk::Image::from_icon_name("agy-chevron-down-symbolic");
        proj_chev.add_css_class("dim-label");
        proj_inner.append(&proj_chev);
        let proj_btn = gtk::Button::builder()
            .child(&proj_inner)
            .halign(gtk::Align::Start)
            .css_classes(["flat", "start-project-btn"])
            .build();
        let proj_clamp = adw::Clamp::builder()
            .maximum_size(800)
            .child(&proj_btn)
            .build();
        start_box.append(&proj_clamp);

        let composer = build_populated_composer(true);
        start_box.append(composer.widget());
        content_tv.set_content(Some(&start_box));
        split.set_content(Some(&content_tv));
        win.set_content(Some(&split));

        pump_and_capture(&win, &win, &out_dir.join("start-dark.png"), 220);
        win.close();
    }

    // 8. Rich Native Chat Cards Gallery (Dark — Plan, Clarification, Shell Output, Status)
    {
        let win = adw::Window::builder()
            .application(&app)
            .default_width(880)
            .default_height(820)
            .build();
        win.add_css_class("main-canvas");
        let chat = ChatView::new(
            "sess-cards-readme".into(),
            noop_md_callbacks(),
            800,
            false,
            true,
            Rc::new(|| {}),
            Rc::new(|_| {}),
            Rc::new(|_| {}),
            Rc::new(|_, _| {}),
            Rc::new(|_| {}),
        );

        chat.handle_session_update(SessionUpdate::ToolCall(make_tool_call(
            "rm-ask-1",
            "ask_question",
            ToolKind::Other("clarification".into()),
            ToolCallStatus::InProgress,
            Some(json!({
                "questions": [{
                    "question": "Which package targets should the release workflow build?",
                    "is_multi_select": false,
                    "options": [
                        "(Recommended) Fedora RPM, Ubuntu/Debian DEB, and Arch PKGBUILD",
                        "Fedora RPM and Arch Linux only",
                        "Source tarball and cargo check only"
                    ]
                }]
            })),
            Vec::new(),
            Vec::new(),
        )));

        chat.handle_session_update(SessionUpdate::Plan {
            entries: vec![
                PlanEntry {
                    content: "Lower libadwaita feature gate to v1_6 for Debian 13 compatibility".into(),
                    priority: None,
                    status: PlanEntryStatus::Completed,
                    extra: Map::new(),
                },
                PlanEntry {
                    content: "Run cargo test --workspace --locked & metadata checks".into(),
                    priority: None,
                    status: PlanEntryStatus::InProgress,
                    extra: Map::new(),
                },
            ],
        });
        chat.handle_session_update(SessionUpdate::ToolCall(make_tool_call(
            "rm-cmd-1",
            "cargo test --workspace --locked",
            ToolKind::Execute,
            ToolCallStatus::InProgress,
            Some(json!({"command": "cargo test --workspace --locked"})),
            Vec::new(),
            Vec::new(),
        )));

        chat.append_local_shell_output(
            "git status --short",
            " M Cargo.toml\n M crates/agy-adwaita/src/style.css\n A packaging/debian/build-deb.sh\n A packaging/arch/PKGBUILD",
            false,
            |_| {},
        );
        chat.append_error("ACP transport disconnected: EOF while reading frame");

        win.set_content(Some(chat.widget()));
        if let Some(scrolled) = chat
            .widget()
            .first_child()
            .and_then(|w| w.downcast::<gtk::ScrolledWindow>().ok())
        {
            scrolled.vadjustment().set_value(0.0);
        }
        pump_and_capture(&win, &win, &out_dir.join("cards-dark.png"), 220);
        win.close();
    }

    // 9. Command Palette (Ctrl+K)
    {
        let win = adw::Window::builder()
            .application(&app)
            .default_width(580)
            .default_height(460)
            .build();
        let header = adw::HeaderBar::builder()
            .title_widget(&adw::WindowTitle::new("Command Palette", "Ctrl+K"))
            .build();
        let content = crate::ui::palette::build_palette_widget_for_audit(vec![
            PaletteItem {
                title: "New Chat".into(),
                subtitle: "Start a new session in antigravity-adwaita".into(),
                icon_name: "agy-message-plus-symbolic",
                shortcut: Some("Ctrl+N"),
                action: PaletteAction::NewChat,
            },
            PaletteItem {
                title: "Open Git Review".into(),
                subtitle: "Staged changes, diff hunks, and commit composer".into(),
                icon_name: "agy-git-branch-symbolic",
                shortcut: Some("Ctrl+Shift+G"),
                action: PaletteAction::OpenGit,
            },
            PaletteItem {
                title: "Open Agent & Swarm Board".into(),
                subtitle: "Execution plan and active multi-agent workers".into(),
                icon_name: "agy-subagent-symbolic",
                shortcut: None,
                action: PaletteAction::OpenAgentTab,
            },
            PaletteItem {
                title: "Quotas & Token Analytics".into(),
                subtitle: "Rolling 5h/weekly quotas and cache hit rate".into(),
                icon_name: "agy-gauge-symbolic",
                shortcut: Some("Ctrl+Shift+U"),
                action: PaletteAction::OpenStats,
            },
            PaletteItem {
                title: "Preferences".into(),
                subtitle: "Agent profiles, MCP servers, proxy, theme, and language".into(),
                icon_name: "agy-settings-symbolic",
                shortcut: Some("Ctrl+,"),
                action: PaletteAction::OpenPreferences,
            },
            PaletteItem {
                title: "crates/agy-adwaita/src/ui/swarm_style.rs".into(),
                subtitle: "Workspace file".into(),
                icon_name: "agy-file-code-symbolic",
                shortcut: None,
                action: PaletteAction::OpenFile(PathBuf::from(
                    "crates/agy-adwaita/src/ui/swarm_style.rs",
                )),
            },
        ]);
        let tv = adw::ToolbarView::new();
        tv.add_top_bar(&header);
        tv.set_content(Some(&content));
        win.set_content(Some(&tv));
        pump_and_capture(&win, &win, &out_dir.join("palette-dark.png"), 220);
        win.close();
    }
}
