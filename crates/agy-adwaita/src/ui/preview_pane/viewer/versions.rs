use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gtk4 as gtk;
use gtk::gio;
use gtk::prelude::*;

use crate::i18n;
use crate::state::{PreviewItem, PreviewObjectKind, folder_display_name};

use super::super::{PreviewEvent, PreviewEventHandler, emit_preview_event};

const MAX_VERSIONS_PER_ARTIFACT: usize = 20;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::ui::preview_pane) struct ArtifactVersion {
    pub version: usize,
    pub label: String,
    pub item: PreviewItem,
}

#[derive(Debug, Clone, Default)]
pub(in crate::ui::preview_pane) struct ArtifactVersionHistory {
    entries: HashMap<String, Vec<ArtifactVersion>>,
}

impl ArtifactVersionHistory {
    pub fn new() -> Self {
        Self::default()
    }

    /// Records `item` for its `id`, deduplicating consecutive identical items and capping at 20 versions.
    pub fn record(&mut self, item: &PreviewItem) -> usize {
        let list = self.entries.entry(item.id.clone()).or_default();
        if list.last().is_some_and(|last| last.item == *item) {
            return list.len();
        }
        let next_ver = list.last().map_or(1, |last| last.version + 1);
        if list.len() >= MAX_VERSIONS_PER_ARTIFACT {
            list.remove(0);
        }
        list.push(ArtifactVersion {
            version: next_ver,
            label: format!("v{next_ver}"),
            item: item.clone(),
        });
        list.len()
    }

    pub fn versions(&self, id: &str) -> &[ArtifactVersion] {
        self.entries.get(id).map(Vec::as_slice).unwrap_or(&[])
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }
}

pub(in crate::ui::preview_pane) fn append_version_selector(
    meta_bar: &gtk::Box,
    history: &Rc<RefCell<ArtifactVersionHistory>>,
    item_id: &str,
    active_version: Option<usize>,
    on_select: Rc<dyn Fn(PreviewItem, usize)>,
) {
    let versions = history.borrow().versions(item_id).to_vec();
    if versions.len() <= 1 {
        return;
    }

    let current_ver = active_version.unwrap_or_else(|| {
        versions
            .last()
            .map(|v| v.version)
            .unwrap_or(1)
    });

    let btn_label = versions
        .iter()
        .find(|v| v.version == current_ver)
        .map(|v| v.label.clone())
        .unwrap_or_else(|| format!("v{current_ver}"));

    let popover_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(2)
        .margin_top(4)
        .margin_bottom(4)
        .margin_start(4)
        .margin_end(4)
        .build();

    let hdr = gtk::Label::builder()
        .label(i18n::t("preview.versions.heading"))
        .halign(gtk::Align::Start)
        .margin_start(6)
        .margin_top(2)
        .margin_bottom(2)
        .css_classes(["dim-label", "caption", "heading"])
        .build();
    popover_box.append(&hdr);

    let popover = gtk::Popover::builder()
        .child(&popover_box)
        .build();

    for ver in versions.iter().rev() {
        let row = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .valign(gtk::Align::Center)
            .build();
        let ver_lbl = gtk::Label::builder()
            .label(&ver.label)
            .halign(gtk::Align::Start)
            .css_classes(["caption", "monospace", "heading"])
            .build();
        let title_lbl = gtk::Label::builder()
            .label(&ver.item.title)
            .halign(gtk::Align::Start)
            .hexpand(true)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["caption", "dim-label"])
            .build();
        row.append(&ver_lbl);
        row.append(&title_lbl);

        if ver.version == current_ver {
            let check = gtk::Image::from_icon_name("agy-check-symbolic");
            check.add_css_class("accent");
            row.append(&check);
        }

        let item_btn = gtk::Button::builder()
            .child(&row)
            .focus_on_click(false)
            .css_classes(["flat", "preview-tab-action-row"])
            .build();

        let pop = popover.clone();
        let cb = Rc::clone(&on_select);
        let item_clone = ver.item.clone();
        let ver_num = ver.version;
        item_btn.connect_clicked(move |_| {
            pop.popdown();
            cb(item_clone.clone(), ver_num);
        });
        popover_box.append(&item_btn);
    }

    let btn_inner = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(3)
        .valign(gtk::Align::Center)
        .build();
    btn_inner.append(
        &gtk::Label::builder()
            .label(&btn_label)
            .css_classes(["caption", "monospace"])
            .build(),
    );
    btn_inner.append(&gtk::Image::from_icon_name("agy-chevron-down-symbolic"));

    let menu_btn = gtk::MenuButton::builder()
        .child(&btn_inner)
        .popover(&popover)
        .tooltip_text(i18n::t("preview.versions.history_tip"))
        .focus_on_click(false)
        .css_classes(["flat", "version-selector-btn"])
        .build();

    meta_bar.append(&menu_btn);
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::ui::preview_pane) enum SaveAsPayload {
    Text(String),
    Bytes(Vec<u8>),
    CopyFile(PathBuf),
}

pub(in crate::ui::preview_pane) fn suggest_save_filename(item: &PreviewItem) -> String {
    match &item.kind {
        PreviewObjectKind::File { path } | PreviewObjectKind::Image { path } => {
            folder_display_name(path)
        }
        PreviewObjectKind::InlineImage { name, .. } => {
            if name.trim().is_empty() {
                "image.png".to_string()
            } else {
                name.clone()
            }
        }
        PreviewObjectKind::SubagentTranscript { role, .. } => {
            let slug: String = role
                .chars()
                .map(|c| if c.is_alphanumeric() { c } else { '-' })
                .collect();
            let clean = slug.trim_matches('-');
            if clean.is_empty() {
                "subagent-transcript.md".to_string()
            } else {
                format!("{clean}.md")
            }
        }
        PreviewObjectKind::RawDiff { path, .. } => {
            format!("{}.diff", folder_display_name(path))
        }
        PreviewObjectKind::Diff { path, .. } => {
            let name = Path::new(path)
                .file_name()
                .and_then(|n| n.to_str())
                .filter(|s| !s.is_empty())
                .unwrap_or("changes");
            name.to_string()
        }
        PreviewObjectKind::Code { lang, .. } => {
            let ext = lang
                .split(|c: char| c.is_whitespace() || c == ',')
                .next()
                .unwrap_or("txt")
                .trim();
            let ext = if ext.is_empty() { "txt" } else { ext };
            format!("snippet.{ext}")
        }
        PreviewObjectKind::MarkdownText { .. } => "document.md".to_string(),
        PreviewObjectKind::CommandOutput { .. } => "command-output.log".to_string(),
        PreviewObjectKind::Mermaid {
            file_path: Some(path),
            ..
        } => folder_display_name(path),
        PreviewObjectKind::Mermaid {
            file_path: None, ..
        } => "diagram.mmd".to_string(),
        PreviewObjectKind::Latex { .. } => "formula.tex".to_string(),
        PreviewObjectKind::WebPreview {
            html_path: Some(path),
            ..
        } => folder_display_name(path),
        PreviewObjectKind::WebPreview {
            html_path: None, ..
        } => "preview-url.txt".to_string(),
    }
}

pub(in crate::ui::preview_pane) fn build_save_payload(
    item: &PreviewItem,
    live_text: Option<String>,
) -> Option<SaveAsPayload> {
    if let Some(txt) = live_text {
        return Some(SaveAsPayload::Text(txt));
    }
    match &item.kind {
        PreviewObjectKind::Code { code, .. } => Some(SaveAsPayload::Text(code.clone())),
        PreviewObjectKind::Diff { new_text, .. } => Some(SaveAsPayload::Text(new_text.clone())),
        PreviewObjectKind::RawDiff { diff_text, .. } => {
            Some(SaveAsPayload::Text(diff_text.clone()))
        }
        PreviewObjectKind::MarkdownText { markdown } => {
            Some(SaveAsPayload::Text(markdown.clone()))
        }
        PreviewObjectKind::CommandOutput { output, .. } => {
            Some(SaveAsPayload::Text(output.clone()))
        }
        PreviewObjectKind::Mermaid { source, .. } | PreviewObjectKind::Latex { source } => {
            Some(SaveAsPayload::Text(source.clone()))
        }
        PreviewObjectKind::File { path } | PreviewObjectKind::Image { path } => {
            Some(SaveAsPayload::CopyFile(path.clone()))
        }
        PreviewObjectKind::InlineImage { bytes, .. } => Some(SaveAsPayload::Bytes(bytes.clone())),
        PreviewObjectKind::SubagentTranscript {
            conversation_id,
            role,
            prompt_preview,
            output_preview,
            ..
        } => {
            if let Some(cid) = conversation_id.as_deref()
                && let Some(parsed) = crate::transcript::read_transcript(cid)
            {
                return Some(SaveAsPayload::Text(
                    crate::transcript::format_transcript_as_markdown(&parsed, role),
                ));
            }
            let mut md = format!("# {role}\n\n");
            if let Some(p) = prompt_preview {
                let h = i18n::t("preview.versions.md_prompt_heading");
                md.push_str(&format!("## {h}\n\n{p}\n\n"));
            }
            if let Some(o) = output_preview {
                let h = i18n::t("preview.versions.md_output_heading");
                md.push_str(&format!("## {h}\n\n{o}\n"));
            }
            Some(SaveAsPayload::Text(md))
        }
        PreviewObjectKind::WebPreview {
            html_path: Some(path),
            ..
        } => Some(SaveAsPayload::CopyFile(path.clone())),
        PreviewObjectKind::WebPreview {
            url: Some(url),
            html_path: None,
        } => Some(SaveAsPayload::Text(url.clone())),
        PreviewObjectKind::WebPreview {
            url: None,
            html_path: None,
        } => None,
    }
}

pub(in crate::ui::preview_pane) fn write_save_as_payload(
    payload: &SaveAsPayload,
    dest: &Path,
) -> std::io::Result<()> {
    if let Some(parent) = dest.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    match payload {
        SaveAsPayload::Text(text) => std::fs::write(dest, text.as_bytes()),
        SaveAsPayload::Bytes(bytes) => std::fs::write(dest, bytes),
        SaveAsPayload::CopyFile(src) => {
            std::fs::copy(src, dest)?;
            Ok(())
        }
    }
}

pub(in crate::ui::preview_pane) fn append_save_as_button(
    meta_bar: &gtk::Box,
    item: &PreviewItem,
    get_live_text: Option<Rc<dyn Fn() -> String>>,
    event_handler: &PreviewEventHandler,
) {
    let save_as_btn = gtk::Button::builder()
        .icon_name("agy-download-symbolic")
        .tooltip_text(i18n::t("preview.versions.save_as"))
        .focus_on_click(false)
        .css_classes(["flat", "circular", "capsule-mini-btn"])
        .build();

    let item_clone = item.clone();
    let eh = Rc::clone(event_handler);
    let anchor = meta_bar.downgrade();
    save_as_btn.connect_clicked(move |_| {
        let live_text = get_live_text.as_ref().map(|f| f());
        let Some(payload) = build_save_payload(&item_clone, live_text) else {
            emit_preview_event(
                &eh,
                PreviewEvent::Toast(i18n::t("preview.versions.no_content_toast").to_string()),
            );
            return;
        };

        let dialog = gtk::FileDialog::builder()
            .title(i18n::t("preview.versions.save_as"))
            .modal(true)
            .initial_name(suggest_save_filename(&item_clone))
            .build();

        if let SaveAsPayload::CopyFile(src) = &payload
            && let Some(parent_dir) = src.parent()
            && parent_dir.is_dir()
        {
            dialog.set_initial_folder(Some(&gio::File::for_path(parent_dir)));
        }

        let parent_win = anchor
            .upgrade()
            .and_then(|b| b.root())
            .and_then(|r| r.downcast::<gtk::Window>().ok());
        let eh_cb = Rc::clone(&eh);
        dialog.save(parent_win.as_ref(), gio::Cancellable::NONE, move |res| {
            match res {
                Ok(dest_file) => {
                    let Some(dest_path) = dest_file.path() else {
                        emit_preview_event(
                            &eh_cb,
                            PreviewEvent::Toast(
                                i18n::t("preview.versions.no_dest_toast").to_string(),
                            ),
                        );
                        return;
                    };
                    match write_save_as_payload(&payload, &dest_path) {
                        Ok(()) => {
                            let name = folder_display_name(&dest_path);
                            emit_preview_event(
                                &eh_cb,
                                PreviewEvent::Toast(i18n::tf(
                                    "preview.versions.saved_as_toast",
                                    &[("name", &name)],
                                )),
                            );
                        }
                        Err(err) => {
                            emit_preview_event(
                                &eh_cb,
                                PreviewEvent::Toast(i18n::tf(
                                    "preview.editor.save_error_toast",
                                    &[("err", &err.to_string())],
                                )),
                            );
                        }
                    }
                }
                Err(err) => {
                    if !err.matches(gtk::DialogError::Dismissed) {
                        emit_preview_event(
                            &eh_cb,
                            PreviewEvent::Toast(i18n::tf(
                                "preview.versions.dialog_error_toast",
                                &[("err", &err.to_string())],
                            )),
                        );
                    }
                }
            }
        });
    });

    meta_bar.append(&save_as_btn);
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use crate::state::{PreviewItem, PreviewObjectKind};

    use super::{
        ArtifactVersionHistory, SaveAsPayload, build_save_payload, suggest_save_filename,
        write_save_as_payload,
    };

    fn make_code_item(id: &str, code: &str) -> PreviewItem {
        PreviewItem {
            id: id.to_string(),
            title: "main.rs".to_string(),
            subtitle: None,
            icon_name: "agy-file-text-symbolic",
            badge: Some("rs".to_string()),
            kind: PreviewObjectKind::Code {
                lang: "rs".to_string(),
                code: code.to_string(),
            },
        }
    }

    #[test]
    fn records_deduplicates_and_caps_artifact_versions() {
        let mut hist = ArtifactVersionHistory::new();
        assert!(hist.versions("obj:1").is_empty());

        let v1 = make_code_item("obj:1", "fn a() {}");
        assert_eq!(hist.record(&v1), 1);
        // Duplicate latest item does not create a second entry
        assert_eq!(hist.record(&v1), 1);
        assert_eq!(hist.versions("obj:1").len(), 1);
        assert_eq!(hist.versions("obj:1")[0].label, "v1");

        // Record 24 more distinct versions -> capped at 20 (v6..=v25)
        for i in 2..=25 {
            let item = make_code_item("obj:1", &format!("fn a_{i}() {{}}"));
            let count = hist.record(&item);
            assert_eq!(count, i.min(20));
        }

        let list = hist.versions("obj:1");
        assert_eq!(list.len(), 20);
        assert_eq!(list[0].version, 6);
        assert_eq!(list[0].label, "v6");
        assert_eq!(list[19].version, 25);
        assert_eq!(list[19].label, "v25");

        hist.clear();
        assert!(hist.versions("obj:1").is_empty());
    }

    #[test]
    fn builds_and_writes_save_as_payloads() {
        let code_item = make_code_item("c1", "println!(\"hi\");");
        assert_eq!(suggest_save_filename(&code_item), "snippet.rs");
        assert_eq!(
            build_save_payload(&code_item, Some("live".into())),
            Some(SaveAsPayload::Text("live".into()))
        );

        let dir = std::env::temp_dir().join(format!("agy_versions_test_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("source.txt");
        let dst_copy = dir.join("nested").join("copied.txt");
        let dst_text = dir.join("saved.rs");
        std::fs::write(&src, "from file").unwrap();

        let file_item = PreviewItem {
            id: "f1".into(),
            title: "source.txt".into(),
            subtitle: None,
            icon_name: "agy-file-text-symbolic",
            badge: None,
            kind: PreviewObjectKind::File {
                path: PathBuf::from(&src),
            },
        };
        assert_eq!(suggest_save_filename(&file_item), "source.txt");
        let copy_payload = build_save_payload(&file_item, None).unwrap();
        write_save_as_payload(&copy_payload, &dst_copy).unwrap();
        assert_eq!(std::fs::read_to_string(&dst_copy).unwrap(), "from file");

        let text_payload = build_save_payload(&code_item, None).unwrap();
        write_save_as_payload(&text_payload, &dst_text).unwrap();
        assert_eq!(std::fs::read_to_string(&dst_text).unwrap(), "println!(\"hi\");");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
