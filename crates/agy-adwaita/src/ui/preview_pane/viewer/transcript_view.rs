//! Live auto-refreshing read-only Subagent & Swarm Transcript viewer for `Просмотр`.
//! Implemented by the `swarm-transcripts` track.

use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;

use gtk4 as gtk;
use gtk::prelude::*;

use super::super::{PreviewEventHandler, build_empty_placeholder};

#[allow(clippy::too_many_arguments)]
pub(in crate::ui::preview_pane) fn build_subagent_transcript_view(
    container: &gtk::Box,
    _meta_bar: &gtk::Box,
    _conversation_id: Option<&str>,
    _parent_session_id: &str,
    role: &str,
    _roster_name: Option<&str>,
    _type_name: Option<&str>,
    _model: Option<&str>,
    _prompt_preview: Option<&str>,
    _output_preview: Option<&str>,
    _is_swarm: bool,
    _is_active: bool,
    _workspace_cwd: Option<PathBuf>,
    _code_line_numbers: &Rc<Cell<bool>>,
    _event_handler: &PreviewEventHandler,
) {
    container.append(&build_empty_placeholder(
        "agy-subagent-symbolic",
        role,
        "Загрузка транскрипта субагента…",
    ));
}
