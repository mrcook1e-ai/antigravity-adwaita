#![cfg_attr(not(feature = "preview-webkit"), allow(dead_code))]

#[cfg(feature = "preview-webkit")]
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gtk4 as gtk;
use gtk::prelude::*;
#[cfg(feature = "preview-webkit")]
use gtk::gio;
use libadwaita as adw;
#[cfg(feature = "preview-webkit")]
use webkit6::prelude::*;

use crate::i18n::{self, Lang};
use crate::state::PreviewItem;
use crate::ui::code_block::build_source_view;

#[cfg(not(feature = "preview-webkit"))]
use super::super::build_empty_placeholder;
use super::super::{PreviewEvent, PreviewEventHandler, PreviewPane, emit_preview_event};
use super::editor::EditableTabHandle;
use super::search::SearchBarHandle;

const MERMAID_CDN_URL: &str = "https://cdn.jsdelivr.net/npm/mermaid@11/dist/mermaid.min.js";
const KATEX_CDN_CSS_URL: &str = "https://cdn.jsdelivr.net/npm/katex@0.16.11/dist/katex.min.css";
const KATEX_CDN_JS_URL: &str = "https://cdn.jsdelivr.net/npm/katex@0.16.11/dist/katex.min.js";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DiagramKind {
    Mermaid,
    Latex,
}

fn html_lang_attr() -> &'static str {
    match i18n::current_lang() {
        Lang::En => "en",
        Lang::Ru => "ru",
        Lang::ZhCn => "zh-CN",
    }
}

fn escape_html_text(raw: &str) -> String {
    raw.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

#[cfg(feature = "preview-webkit")]
impl DiagramKind {
    fn screenshot_name(self) -> &'static str {
        match self {
            Self::Mermaid => "diagram-mermaid.png",
            Self::Latex => "formula-latex.png",
        }
    }

    fn export_svg_name(self) -> &'static str {
        match self {
            Self::Mermaid => "diagram.svg",
            Self::Latex => "formula.svg",
        }
    }

    fn export_png_name(self) -> &'static str {
        match self {
            Self::Mermaid => "diagram.png",
            Self::Latex => "formula.png",
        }
    }

    fn build_html(self, source: &str, is_dark: bool) -> String {
        match self {
            Self::Mermaid => build_mermaid_html(source, is_dark),
            Self::Latex => build_latex_html(source, is_dark),
        }
    }
}

/// Returns `true` if `path` has a `.mmd` or `.mermaid` extension (case-insensitive).
pub(in crate::ui::preview_pane) fn is_mermaid_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("mmd") || ext.eq_ignore_ascii_case("mermaid"))
}

/// Safely serializes `text` into a JavaScript string literal immune to `</script>` breakout.
fn safe_js_json_string(text: &str) -> String {
    let json = serde_json::to_string(text).unwrap_or_else(|_| "\"\"".to_string());
    json.replace('<', "\\u003c")
        .replace('>', "\\u003e")
        .replace('&', "\\u0026")
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029")
}

fn vendor_asset_path(filename: &str) -> Option<PathBuf> {
    let data_home = std::env::var("XDG_DATA_HOME")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var("HOME")
                .ok()
                .map(|h| PathBuf::from(h).join(".local/share"))
        })?;
    let candidate = data_home.join("agy-adwaita").join("vendor").join(filename);
    candidate.is_file().then_some(candidate)
}

fn read_vendor_asset(filename: &str) -> Option<String> {
    let path = vendor_asset_path(filename)?;
    std::fs::read_to_string(path).ok()
}

fn sanitize_inline_script(js: &str) -> String {
    js.replace("</script", "<\\/script")
        .replace("</SCRIPT", "<\\/SCRIPT")
}

fn sanitize_inline_style(css: &str) -> String {
    css.replace("</style", "<\\/style")
        .replace("</STYLE", "<\\/STYLE")
}

#[derive(Clone, Copy)]
struct ThemePalette {
    bg: &'static str,
    fg: &'static str,
    card: &'static str,
    border: &'static str,
    node_bg: &'static str,
    node_border: &'static str,
    edge: &'static str,
    muted: &'static str,
    accent: &'static str,
    pill_bg: &'static str,
}

impl ThemePalette {
    fn for_dark(is_dark: bool) -> Self {
        if is_dark {
            Self {
                bg: "#1e1e1e",
                fg: "#deddda",
                card: "#2a2a2e",
                border: "#45454a",
                node_bg: "#283344",
                node_border: "#62a0ea",
                edge: "#9a9996",
                muted: "#9a9996",
                accent: "#62a0ea",
                pill_bg: "#242428",
            }
        } else {
            Self {
                bg: "#fafafa",
                fg: "#2e3436",
                card: "#ffffff",
                border: "#d0d0d4",
                node_bg: "#eef4fc",
                node_border: "#3584e4",
                edge: "#5e5c64",
                muted: "#5e5c64",
                accent: "#1c71d8",
                pill_bg: "#f2f2f5",
            }
        }
    }
}

/// Builds a standalone HTML document that renders Mermaid diagrams using Mermaid v11 (local
/// vendor script if present, otherwise jsDelivr CDN with a 3s timeout) and includes a pure-JS
/// offline SVG renderer fallback so flowcharts and sequence diagrams always render cleanly.
pub(in crate::ui::preview_pane) fn build_mermaid_html(source: &str, is_dark: bool) -> String {
    let pal = ThemePalette::for_dark(is_dark);
    let source_js = safe_js_json_string(source);
    let theme_mode = if is_dark { "dark" } else { "light" };
    let html_lang = html_lang_attr();
    let rendering_html = escape_html_text(i18n::t("preview.diagram.rendering"));
    let offline_badge_js = safe_js_json_string(i18n::t("preview.diagram.mermaid_offline_badge"));
    let offline_view_js = safe_js_json_string(i18n::t("preview.diagram.mermaid_offline_label"));

    let vendor_tag = match read_vendor_asset("mermaid.min.js") {
        Some(local_js) => format!(
            "<script>{}</script>",
            sanitize_inline_script(&local_js)
        ),
        None => format!(
            "<script async src=\"{MERMAID_CDN_URL}\" onload=\"window.__agyMermaidLoaded && window.__agyMermaidLoaded()\" onerror=\"window.__agyMermaidFailed && window.__agyMermaidFailed()\"></script>"
        ),
    };

    format!(
        r#"<!DOCTYPE html>
<html lang="{html_lang}" data-theme="{theme_mode}">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1.0">
<style>
:root {{
    color-scheme: {theme_mode};
    --bg: {bg};
    --fg: {fg};
    --card: {card};
    --border: {border};
    --node-bg: {node_bg};
    --node-border: {node_border};
    --edge: {edge};
    --muted: {muted};
    --accent: {accent};
    --pill-bg: {pill_bg};
}}
* {{ box-sizing: border-box; }}
html, body {{
    margin: 0;
    padding: 0;
    width: 100%;
    min-height: 100%;
    background: var(--bg);
    color: var(--fg);
    font-family: "Cantarell", "Inter", "Adwaita Sans", system-ui, -apple-system, sans-serif;
}}
body {{
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    padding: 18px;
}}
#diagram-root {{
    width: 100%;
    display: flex;
    justify-content: center;
    align-items: center;
    overflow: auto;
}}
#diagram-root svg {{
    max-width: 100%;
    height: auto;
    display: block;
}}
#engine-badge {{
    position: fixed;
    right: 10px;
    bottom: 8px;
    font-size: 11px;
    padding: 2px 8px;
    border-radius: 999px;
    background: var(--pill-bg);
    color: var(--muted);
    border: 1px solid var(--border);
    opacity: 0.78;
    pointer-events: none;
}}
</style>
</head>
<body>
<div id="diagram-root"></div>
<div id="engine-badge">{rendering_html}</div>
<script>
(() => {{
    const SOURCE = {source_js};
    const IS_DARK = {is_dark};
    const OFFLINE_BADGE = {offline_badge_js};
    const OFFLINE_VIEW = {offline_view_js};
    const PAL = {{
        bg: "{bg}",
        fg: "{fg}",
        card: "{card}",
        border: "{border}",
        nodeBg: "{node_bg}",
        nodeBorder: "{node_border}",
        edge: "{edge}",
        muted: "{muted}",
        accent: "{accent}",
        pillBg: "{pill_bg}"
    }};

    const root = document.getElementById("diagram-root");
    const badge = document.getElementById("engine-badge");
    let settled = false;

    const postSvg = (svgText) => {{
        if (!svgText) return;
        try {{
            const h = window.webkit && window.webkit.messageHandlers && window.webkit.messageHandlers.agyDiagramSvg;
            if (h) h.postMessage(svgText);
        }} catch (_e) {{}}
    }};

    const postSize = () => {{
        try {{
            const h = window.webkit && window.webkit.messageHandlers && window.webkit.messageHandlers.agyDiagramSize;
            if (!h) return;
            const svg = root.querySelector("svg");
            const rect = (svg || root).getBoundingClientRect();
            const px = Math.ceil((rect && rect.height ? rect.height : root.scrollHeight || 160) + 42);
            h.postMessage(String(px));
        }} catch (_e) {{}}
    }};

    if (typeof ResizeObserver !== "undefined") {{
        new ResizeObserver(() => postSize()).observe(root);
    }}

    const serializeFirstSvg = () => {{
        const svg = root.querySelector("svg");
        if (!svg) return "";
        if (!svg.getAttribute("xmlns")) {{
            svg.setAttribute("xmlns", "http://www.w3.org/2000/svg");
        }}
        return new XMLSerializer().serializeToString(svg);
    }};

    const escXml = (s) => String(s)
        .replace(/&/g, "&amp;")
        .replace(/</g, "&lt;")
        .replace(/>/g, "&gt;")
        .replace(/"/g, "&quot;")
        .replace(/'/g, "&#39;");

    const renderOfflineFallback = (reasonLabel) => {{
        if (settled) return;
        settled = true;
        const svgHtml = buildOfflineMermaidSvg(SOURCE);
        root.innerHTML = svgHtml;
        badge.textContent = reasonLabel || OFFLINE_BADGE;
        postSvg(serializeFirstSvg());
        requestAnimationFrame(() => postSize());
    }};

    function stripQuotes(s) {{
        const t = s.trim();
        if ((t.startsWith('"') && t.endsWith('"')) || (t.startsWith("'") && t.endsWith("'"))) {{
            return t.slice(1, -1);
        }}
        return t;
    }}

    function parseNodeToken(raw) {{
        const s = raw.trim();
        const patterns = [
            [/^([A-Za-z0-9_.-]+)\(\(\((.+?)\)\)\)$/, "circle"],
            [/^([A-Za-z0-9_.-]+)\(\((.+?)\)\)$/, "circle"],
            [/^([A-Za-z0-9_.-]+)\(\[(.+?)\]\)$/, "stadium"],
            [/^([A-Za-z0-9_.-]+)\[\[(.+?)\]\]$/, "rect"],
            [/^([A-Za-z0-9_.-]+)\[\((.+?)\)\]$/, "rect"],
            [/^([A-Za-z0-9_.-]+)\{{\{{(.+?)\}}\}}$/, "diamond"],
            [/^([A-Za-z0-9_.-]+)\{{(.+?)\}}$/, "diamond"],
            [/^([A-Za-z0-9_.-]+)\((.+?)\)$/, "round"],
            [/^([A-Za-z0-9_.-]+)\[(.+?)\]$/, "rect"],
            [/^([A-Za-z0-9_.-]+)>(.+?)\]$/, "rect"],
        ];
        for (const [re, shape] of patterns) {{
            const m = s.match(re);
            if (m) {{
                return {{ id: m[1], label: stripQuotes(m[2]), shape }};
            }}
        }}
        const bare = s.match(/^([A-Za-z0-9_.-]+)$/);
        if (bare) {{
            return {{ id: bare[1], label: bare[1], shape: "round" }};
        }}
        return null;
    }}

    function parseEdgeSegment(line) {{
        const edgePatterns = [
            {{ re: /^(.+?)\s*(-->|==>|-.-?>|---)\s*\|([^|]+)\|\s*(.+)$/, mode: "pipe" }},
            {{ re: /^(.+?)\s*--\s+([^->]+?)\s+-->\s*(.+)$/, mode: "inline" }},
            {{ re: /^(.+?)\s*-\.\s+([^->]+?)\s+\.->\s*(.+)$/, mode: "dashedInline" }},
            {{ re: /^(.+?)\s*==\s+([^=>]+?)\s+==>\s*(.+)$/, mode: "thickInline" }},
            {{ re: /^(.+?)\s*(<-->|-->|==>|-.->|---|-.-|--o|--x)\s*(.+)$/, mode: "plain" }},
        ];
        for (const p of edgePatterns) {{
            const m = line.match(p.re);
            if (m) {{
                if (p.mode === "pipe") {{
                    return {{ left: m[1], op: m[2], label: stripQuotes(m[3]), right: m[4] }};
                }}
                if (p.mode === "inline" || p.mode === "dashedInline" || p.mode === "thickInline") {{
                    return {{
                        left: m[1],
                        op: p.mode === "dashedInline" ? "-.->" : (p.mode === "thickInline" ? "==>" : "-->"),
                        label: stripQuotes(m[2]),
                        right: m[3],
                    }};
                }}
                return {{ left: m[1], op: m[2], label: "", right: m[3] }};
            }}
        }}
        return null;
    }}

    function renderFlowchartSvg(lines) {{
        let dir = "TD";
        const first = (lines[0] || "").trim();
        const dirMatch = first.match(/^(?:flowchart|graph)\s+(TD|TB|LR|RL|BT)\b/i);
        if (dirMatch) dir = dirMatch[1].toUpperCase();
        if (dir === "TB") dir = "TD";

        const nodes = new Map();
        const edges = [];

        const upsertNode = (tok) => {{
            if (!tok) return null;
            const prev = nodes.get(tok.id);
            if (!prev) {{
                nodes.set(tok.id, tok);
            }} else if (tok.label !== tok.id && prev.label === prev.id) {{
                prev.label = tok.label;
                prev.shape = tok.shape;
            }}
            return tok.id;
        }};

        for (let i = 1; i < lines.length; i++) {{
            const raw = lines[i].trim();
            if (!raw || raw.startsWith("%%")) continue;
            if (/^(?:subgraph|end|classDef|class|style|linkStyle|click|direction)\b/i.test(raw)) continue;

            // Split arbitrarily long chained edges: e.g. `P0 --> P1 --> P2 --> P3 --> P4 --> P5`
            let remaining = raw.replace(/;$/, "");
            let parsedAny = false;
            let chainGuard = 0;
            let prevParts = null;
            while (chainGuard++ < 32) {{
                const seg = parseEdgeSegment(remaining);
                if (!seg) {{
                    if (prevParts) {{
                        const tailParts = remaining.split("&").map(s => parseNodeToken(s)).filter(Boolean);
                        for (const pp of prevParts) {{
                            const pid = upsertNode(pp.node);
                            for (const tp of tailParts) {{
                                const tid = upsertNode(tp);
                                edges.push({{ from: pid, to: tid, label: pp.label, op: pp.op }});
                            }}
                        }}
                    }}
                    break;
                }}
                parsedAny = true;
                const leftParts = seg.left.split("&").map(s => parseNodeToken(s)).filter(Boolean);
                if (prevParts) {{
                    for (const pp of prevParts) {{
                        const pid = upsertNode(pp.node);
                        for (const lp of leftParts) {{
                            const lid = upsertNode(lp);
                            edges.push({{ from: pid, to: lid, label: pp.label, op: pp.op }});
                        }}
                    }}
                }}
                prevParts = leftParts.map(node => ({{ node, label: seg.label, op: seg.op }}));
                remaining = seg.right.trim();
            }}
            if (!parsedAny) {{
                const single = parseNodeToken(raw.replace(/;$/, ""));
                if (single) upsertNode(single);
            }}
        }}

        if (nodes.size === 0) return renderGenericOfflineCard(lines.join("\n"), "flowchart");

        const ids = Array.from(nodes.keys());
        const indeg = new Map(ids.map(id => [id, 0]));
        const adj = new Map(ids.map(id => [id, []]));
        for (const e of edges) {{
            if (adj.has(e.from) && indeg.has(e.to)) {{
                adj.get(e.from).push(e.to);
                indeg.set(e.to, indeg.get(e.to) + 1);
            }}
        }}

        const rank = new Map(ids.map(id => [id, 0]));
        const queue = ids.filter(id => indeg.get(id) === 0);
        const visited = new Set();
        let qi = 0;
        while (qi < queue.length) {{
            const u = queue[qi++];
            visited.add(u);
            for (const v of adj.get(u)) {{
                if (!visited.has(v)) {{
                    rank.set(v, Math.max(rank.get(v), rank.get(u) + 1));
                }}
                indeg.set(v, indeg.get(v) - 1);
                if (indeg.get(v) <= 0 && !visited.has(v)) queue.push(v);
            }}
        }}
        // Handle cycles
        for (const id of ids) {{
            if (!visited.has(id)) {{
                for (const v of adj.get(id)) {{
                    if (v !== id) rank.set(v, Math.max(rank.get(v), rank.get(id) + 1));
                }}
            }}
        }}

        const layers = new Map();
        for (const id of ids) {{
            const r = rank.get(id) || 0;
            if (!layers.has(r)) layers.set(r, []);
            layers.get(r).push(id);
        }}

        const sortedRanks = Array.from(layers.keys()).sort((a, b) => a - b);
        if (dir === "BT" || dir === "RL") sortedRanks.reverse();
        const horiz = dir === "LR" || dir === "RL";

        const nodeDim = new Map();
        for (const id of ids) {{
            const n = nodes.get(id);
            const linesTxt = n.label.split(/<br\s*\/?>|\n/i);
            const maxChars = Math.max(...linesTxt.map(t => t.length), 4);
            const w = Math.max(88, Math.min(240, maxChars * 8.4 + 28));
            const h = Math.max(40, linesTxt.length * 18 + 20 + (n.shape === "diamond" ? 14 : 0));
            nodeDim.set(id, {{ w, h, linesTxt }});
        }}

        const gapMain = 64;
        const gapCross = 28;
        const pad = 28;
        const pos = new Map();

        let cursorMain = pad;
        let maxCrossSpan = 0;
        const layerMetas = [];

        for (const r of sortedRanks) {{
            const group = layers.get(r);
            let totalCross = 0;
            let maxMain = 0;
            for (const id of group) {{
                const d = nodeDim.get(id);
                totalCross += horiz ? d.h : d.w;
                maxMain = Math.max(maxMain, horiz ? d.w : d.h);
            }}
            totalCross += Math.max(0, group.length - 1) * gapCross;
            maxCrossSpan = Math.max(maxCrossSpan, totalCross);
            layerMetas.push({{ r, group, totalCross, maxMain, cursorMain }});
            cursorMain += maxMain + gapMain;
        }}

        const totalWidth = horiz ? cursorMain - gapMain + pad : Math.max(320, maxCrossSpan + pad * 2);
        const totalHeight = horiz ? Math.max(200, maxCrossSpan + pad * 2) : cursorMain - gapMain + pad;

        for (const lm of layerMetas) {{
            let cursorCross = ((horiz ? totalHeight : totalWidth) - lm.totalCross) / 2;
            for (const id of lm.group) {{
                const d = nodeDim.get(id);
                if (horiz) {{
                    const x = lm.cursorMain + (lm.maxMain - d.w) / 2;
                    const y = cursorCross;
                    pos.set(id, {{ x, y, cx: x + d.w / 2, cy: y + d.h / 2, w: d.w, h: d.h }});
                    cursorCross += d.h + gapCross;
                }} else {{
                    const x = cursorCross;
                    const y = lm.cursorMain + (lm.maxMain - d.h) / 2;
                    pos.set(id, {{ x, y, cx: x + d.w / 2, cy: y + d.h / 2, w: d.w, h: d.h }});
                    cursorCross += d.w + gapCross;
                }}
            }}
        }}

        const parts = [];
        parts.push(`<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 ${{Math.ceil(totalWidth)}} ${{Math.ceil(totalHeight)}}" width="${{Math.ceil(totalWidth)}}" height="${{Math.ceil(totalHeight)}}">`);
        parts.push(`<defs><marker id="agy-arrow" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="7" markerHeight="7" orient="auto-start-reverse"><path d="M 0 1 L 10 5 L 0 9 z" fill="${{PAL.edge}}"/></marker></defs>`);
        parts.push(`<rect x="0" y="0" width="100%" height="100%" rx="10" fill="${{PAL.bg}}"/>`);

        // Edges
        for (const e of edges) {{
            const a = pos.get(e.from);
            const b = pos.get(e.to);
            if (!a || !b) continue;
            let x1, y1, x2, y2, dPath;
            if (e.from === e.to) {{
                x1 = a.x + a.w;
                y1 = a.cy - 6;
                x2 = a.x + a.w;
                y2 = a.cy + 6;
                dPath = `M ${{x1}} ${{y1}} C ${{x1 + 36}} ${{y1 - 24}}, ${{x2 + 36}} ${{y2 + 24}}, ${{x2}} ${{y2}}`;
            }} else if (horiz) {{
                const forward = b.cx >= a.cx;
                x1 = forward ? a.x + a.w : a.x;
                y1 = a.cy;
                x2 = forward ? b.x : b.x + b.w;
                y2 = b.cy;
                const mx = (x1 + x2) / 2;
                dPath = `M ${{x1}} ${{y1}} C ${{mx}} ${{y1}}, ${{mx}} ${{y2}}, ${{x2}} ${{y2}}`;
            }} else {{
                const forward = b.cy >= a.cy;
                x1 = a.cx;
                y1 = forward ? a.y + a.h : a.y;
                x2 = b.cx;
                y2 = forward ? b.y : b.y + b.h;
                const my = (y1 + y2) / 2;
                dPath = `M ${{x1}} ${{y1}} C ${{x1}} ${{my}}, ${{x2}} ${{my}}, ${{x2}} ${{y2}}`;
            }}
            const dashed = e.op.includes(".") ? ` stroke-dasharray="5,4"` : "";
            const sw = e.op.includes("=") ? "2.8" : "1.6";
            const marker = (e.op === "---" || e.op === "-.-") ? "" : ` marker-end="url(#agy-arrow)"`;
            parts.push(`<path d="${{dPath}}" fill="none" stroke="${{PAL.edge}}" stroke-width="${{sw}}"${{dashed}}${{marker}}/>`);
            if (e.label) {{
                const lx = (x1 + x2) / 2;
                const ly = (y1 + y2) / 2;
                const lw = Math.max(24, e.label.length * 7.2 + 14);
                parts.push(`<rect x="${{lx - lw / 2}}" y="${{ly - 10}}" width="${{lw}}" height="20" rx="6" fill="${{PAL.card}}" stroke="${{PAL.border}}" stroke-width="1"/>`);
                parts.push(`<text x="${{lx}}" y="${{ly + 4}}" text-anchor="middle" font-size="11.5" fill="${{PAL.fg}}">${{escXml(e.label)}}</text>`);
            }}
        }}

        // Nodes
        for (const id of ids) {{
            const n = nodes.get(id);
            const p = pos.get(id);
            const d = nodeDim.get(id);
            if (n.shape === "diamond") {{
                const pts = `${{p.cx}},${{p.y}} ${{p.x + p.w}},${{p.cy}} ${{p.cx}},${{p.y + p.h}} ${{p.x}},${{p.cy}}`;
                parts.push(`<polygon points="${{pts}}" fill="${{PAL.nodeBg}}" stroke="${{PAL.nodeBorder}}" stroke-width="1.6"/>`);
            }} else if (n.shape === "circle") {{
                const r = Math.max(p.w, p.h) / 2;
                parts.push(`<ellipse cx="${{p.cx}}" cy="${{p.cy}}" rx="${{p.w / 2}}" ry="${{p.h / 2}}" fill="${{PAL.nodeBg}}" stroke="${{PAL.nodeBorder}}" stroke-width="1.6"/>`);
            }} else {{
                const rx = n.shape === "stadium" ? p.h / 2 : (n.shape === "round" ? 10 : 4);
                parts.push(`<rect x="${{p.x}}" y="${{p.y}}" width="${{p.w}}" height="${{p.h}}" rx="${{rx}}" fill="${{PAL.nodeBg}}" stroke="${{PAL.nodeBorder}}" stroke-width="1.6"/>`);
            }}
            const startY = p.cy - ((d.linesTxt.length - 1) * 16) / 2 + 4.5;
            d.linesTxt.forEach((lineTxt, idx) => {{
                parts.push(`<text x="${{p.cx}}" y="${{startY + idx * 16}}" text-anchor="middle" font-size="13" font-weight="500" fill="${{PAL.fg}}">${{escXml(lineTxt)}}</text>`);
            }});
        }}
        parts.push(`</svg>`);
        return parts.join("");
    }}

    function renderSequenceSvg(lines) {{
        const actors = [];
        const actorMap = new Map();
        const msgs = [];
        const ensureActor = (id, alias) => {{
            if (!actorMap.has(id)) {{
                actorMap.set(id, {{ id, label: alias || id, idx: actors.length }});
                actors.push(actorMap.get(id));
            }} else if (alias) {{
                actorMap.get(id).label = alias;
            }}
        }};
        for (let i = 1; i < lines.length; i++) {{
            const raw = lines[i].trim();
            if (!raw || raw.startsWith("%%")) continue;
            const pm = raw.match(/^(?:participant|actor)\s+([A-Za-z0-9_.-]+)(?:\s+as\s+(.+))?$/i);
            if (pm) {{
                ensureActor(pm[1], pm[2] ? pm[2].trim() : pm[1]);
                continue;
            }}
            const mm = raw.match(/^([A-Za-z0-9_.-]+)\s*(-->>|->>|-->|->)\s*([A-Za-z0-9_.-]+)\s*:\s*(.*)$/);
            if (mm) {{
                ensureActor(mm[1], null);
                ensureActor(mm[3], null);
                msgs.push({{ from: mm[1], op: mm[2], to: mm[3], text: mm[4].trim() }});
            }}
        }}
        if (actors.length === 0) return renderGenericOfflineCard(lines.join("\n"), "sequenceDiagram");

        const colW = 155;
        const pad = 28;
        const boxW = 116;
        const boxH = 34;
        const rowH = 44;
        const w = Math.max(320, actors.length * colW + pad * 2);
        const h = pad * 2 + boxH * 2 + Math.max(1, msgs.length) * rowH + 24;

        const parts = [];
        parts.push(`<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 ${{w}} ${{h}}" width="${{w}}" height="${{h}}">`);
        parts.push(`<defs><marker id="seq-arrow" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="7" markerHeight="7" orient="auto-start-reverse"><path d="M 0 1 L 10 5 L 0 9 z" fill="${{PAL.edge}}"/></marker></defs>`);
        parts.push(`<rect x="0" y="0" width="100%" height="100%" rx="10" fill="${{PAL.bg}}"/>`);

        const cxOf = (id) => pad + actorMap.get(id).idx * colW + colW / 2;
        const topY = pad;
        const botY = h - pad - boxH;

        for (const a of actors) {{
            const cx = cxOf(a.id);
            parts.push(`<line x1="${{cx}}" y1="${{topY + boxH}}" x2="${{cx}}" y2="${{botY}}" stroke="${{PAL.border}}" stroke-dasharray="4,4" stroke-width="1.3"/>`);
            parts.push(`<rect x="${{cx - boxW / 2}}" y="${{topY}}" width="${{boxW}}" height="${{boxH}}" rx="7" fill="${{PAL.nodeBg}}" stroke="${{PAL.nodeBorder}}" stroke-width="1.5"/>`);
            parts.push(`<text x="${{cx}}" y="${{topY + 21}}" text-anchor="middle" font-size="12.5" font-weight="600" fill="${{PAL.fg}}">${{escXml(a.label)}}</text>`);
            parts.push(`<rect x="${{cx - boxW / 2}}" y="${{botY}}" width="${{boxW}}" height="${{boxH}}" rx="7" fill="${{PAL.nodeBg}}" stroke="${{PAL.nodeBorder}}" stroke-width="1.5"/>`);
            parts.push(`<text x="${{cx}}" y="${{botY + 21}}" text-anchor="middle" font-size="12.5" font-weight="600" fill="${{PAL.fg}}">${{escXml(a.label)}}</text>`);
        }}

        msgs.forEach((m, idx) => {{
            const x1 = cxOf(m.from);
            const x2 = cxOf(m.to);
            const y = topY + boxH + 34 + idx * rowH;
            const dashed = m.op.startsWith("--") ? ` stroke-dasharray="5,4"` : "";
            if (x1 === x2) {{
                parts.push(`<path d="M ${{x1}} ${{y - 8}} C ${{x1 + 42}} ${{y - 8}}, ${{x1 + 42}} ${{y + 12}}, ${{x1}} ${{y + 12}}" fill="none" stroke="${{PAL.edge}}" stroke-width="1.6"${{dashed}} marker-end="url(#seq-arrow)"/>`);
                parts.push(`<text x="${{x1 + 10}}" y="${{y - 14}}" font-size="11.5" fill="${{PAL.fg}}">${{escXml(m.text)}}</text>`);
            }} else {{
                parts.push(`<line x1="${{x1}}" y1="${{y}}" x2="${{x2}}" y2="${{y}}" stroke="${{PAL.edge}}" stroke-width="1.6"${{dashed}} marker-end="url(#seq-arrow)"/>`);
                parts.push(`<text x="${{(x1 + x2) / 2}}" y="${{y - 7}}" text-anchor="middle" font-size="11.5" fill="${{PAL.fg}}">${{escXml(m.text)}}</text>`);
            }}
        }});
        parts.push(`</svg>`);
        return parts.join("");
    }}

    function renderGenericOfflineCard(src, kindLabel) {{
        const lines = src.replace(/\r\n/g, "\n").split("\n").slice(0, 32);
        const maxLen = Math.max(...lines.map(l => l.length), 28);
        const w = Math.max(340, Math.min(760, maxLen * 8 + 48));
        const h = Math.max(120, lines.length * 19 + 64);
        const parts = [];
        parts.push(`<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 ${{w}} ${{h}}" width="${{w}}" height="${{h}}">`);
        parts.push(`<rect x="1" y="1" width="${{w - 2}}" height="${{h - 2}}" rx="10" fill="${{PAL.card}}" stroke="${{PAL.border}}" stroke-width="1.2"/>`);
        parts.push(`<text x="16" y="26" font-size="12" font-weight="600" fill="${{PAL.accent}}">Mermaid (${{escXml(kindLabel)}}) · ${{escXml(OFFLINE_VIEW)}}</text>`);
        parts.push(`<line x1="16" y1="36" x2="${{w - 16}}" y2="36" stroke="${{PAL.border}}" stroke-width="1"/>`);
        lines.forEach((line, i) => {{
            parts.push(`<text x="16" y="${{58 + i * 19}}" font-family="monospace" font-size="12.5" fill="${{PAL.fg}}">${{escXml(line)}}</text>`);
        }});
        parts.push(`</svg>`);
        return parts.join("");
    }}

    function buildOfflineMermaidSvg(src) {{
        const lines = src.replace(/\r\n/g, "\n").split("\n");
        const firstNonEmpty = (lines.find(l => l.trim() && !l.trim().startsWith("%%")) || "").trim();
        if (/^(?:flowchart|graph)\b/i.test(firstNonEmpty)) {{
            return renderFlowchartSvg(lines);
        }}
        if (/^sequenceDiagram\b/i.test(firstNonEmpty)) {{
            return renderSequenceSvg(lines);
        }}
        const kind = firstNonEmpty.split(/\s+/)[0] || "diagram";
        return renderGenericOfflineCard(src, kind);
    }}

    const runMermaid = async () => {{
        if (settled || !window.mermaid) return;
        try {{
            window.mermaid.initialize({{
                startOnLoad: false,
                theme: IS_DARK ? "dark" : "default",
                securityLevel: "strict",
                fontFamily: "Cantarell, Inter, Adwaita Sans, system-ui, sans-serif"
            }});
            const res = await window.mermaid.render("agy-mermaid-svg", SOURCE);
            if (settled) return;
            settled = true;
            root.innerHTML = res.svg;
            badge.textContent = "Mermaid v11";
            postSvg(serializeFirstSvg());
            requestAnimationFrame(() => postSize());
        }} catch (_err) {{
            renderOfflineFallback(OFFLINE_BADGE);
        }}
    }};

    window.__agyMermaidLoaded = () => runMermaid();
    window.__agyMermaidFailed = () => renderOfflineFallback(OFFLINE_BADGE);

    if (window.mermaid) {{
        runMermaid();
    }} else {{
        setTimeout(() => {{
            if (!settled) {{
                if (window.mermaid) runMermaid();
                else renderOfflineFallback(OFFLINE_BADGE);
            }}
        }}, 3000);
    }}
}})();
</script>
{vendor_tag}
</body>
</html>"#,
        html_lang = html_lang,
        rendering_html = rendering_html,
        offline_badge_js = offline_badge_js,
        offline_view_js = offline_view_js,
        theme_mode = theme_mode,
        bg = pal.bg,
        fg = pal.fg,
        card = pal.card,
        border = pal.border,
        node_bg = pal.node_bg,
        node_border = pal.node_border,
        edge = pal.edge,
        muted = pal.muted,
        accent = pal.accent,
        pill_bg = pal.pill_bg,
        source_js = source_js,
        is_dark = is_dark,
        vendor_tag = vendor_tag,
    )
}

/// Builds a standalone HTML document that renders LaTeX math via KaTeX 0.16 (local vendor files
/// if present, otherwise jsDelivr CDN with a 3s timeout) and includes a pure-JS offline LaTeX
/// renderer fallback (`\frac`, `\sqrt`, `^{sup}`, `_{sub}`, Greek letters, operators, matrices)
/// plus SVG `<foreignObject>` export via `agyDiagramSvg`.
pub(in crate::ui::preview_pane) fn build_latex_html(source: &str, is_dark: bool) -> String {
    let pal = ThemePalette::for_dark(is_dark);
    let source_js = safe_js_json_string(source);
    let theme_mode = if is_dark { "dark" } else { "light" };
    let html_lang = html_lang_attr();
    let rendering_html = escape_html_text(i18n::t("preview.diagram.rendering"));
    let offline_badge_js = safe_js_json_string(i18n::t("preview.diagram.latex_offline_badge"));

    let vendor_tags = match (
        read_vendor_asset("katex.min.css"),
        read_vendor_asset("katex.min.js"),
    ) {
        (Some(css), Some(js)) => format!(
            "<style>{}</style>\n<script>{}</script>",
            sanitize_inline_style(&css),
            sanitize_inline_script(&js)
        ),
        _ => format!(
            "<link rel=\"stylesheet\" href=\"{KATEX_CDN_CSS_URL}\">\n<script async src=\"{KATEX_CDN_JS_URL}\" onload=\"window.__agyKatexLoaded && window.__agyKatexLoaded()\" onerror=\"window.__agyKatexFailed && window.__agyKatexFailed()\"></script>"
        ),
    };

    format!(
        r#"<!DOCTYPE html>
<html lang="{html_lang}" data-theme="{theme_mode}">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1.0">
<style id="agy-math-base-css">
:root {{
    color-scheme: {theme_mode};
    --bg: {bg};
    --fg: {fg};
    --card: {card};
    --border: {border};
    --muted: {muted};
    --accent: {accent};
    --pill-bg: {pill_bg};
}}
* {{ box-sizing: border-box; }}
html, body {{
    margin: 0;
    padding: 0;
    width: 100%;
    min-height: 100%;
    background: var(--bg);
    color: var(--fg);
    font-family: "Cantarell", "Inter", "Adwaita Sans", system-ui, -apple-system, sans-serif;
}}
body {{
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    padding: 24px 18px;
}}
#formula-card {{
    max-width: 100%;
    padding: 20px 26px;
    border-radius: 12px;
    background: var(--card);
    border: 1px solid var(--border);
    overflow-x: auto;
    display: inline-flex;
    align-items: center;
    justify-content: center;
}}
#formula-root {{
    color: var(--fg);
    font-size: 1.35em;
    line-height: 1.5;
}}
.agy-math {{
    font-family: "STIX Two Math", "Latin Modern Math", "Noto Serif", "Times New Roman", Georgia, serif;
    display: inline-flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 0.14em;
    line-height: 1.4;
}}
.agy-math-frac {{
    display: inline-flex;
    flex-direction: column;
    align-items: center;
    vertical-align: middle;
    margin: 0 0.18em;
    font-size: 0.88em;
}}
.agy-math-frac-num {{
    padding: 0 0.25em 0.1em 0.25em;
    border-bottom: 1.4px solid currentColor;
    text-align: center;
}}
.agy-math-frac-den {{
    padding: 0.1em 0.25em 0 0.25em;
    text-align: center;
}}
.agy-math-sqrt {{
    display: inline-flex;
    align-items: stretch;
    vertical-align: middle;
    margin: 0 0.1em;
}}
.agy-math-sqrt-rad {{
    font-size: 1.18em;
    line-height: 1;
    padding-right: 1px;
    display: inline-flex;
    align-items: center;
}}
.agy-math-sqrt-body {{
    border-top: 1.4px solid currentColor;
    padding: 0.08em 0.22em 0 0.18em;
    display: inline-flex;
    align-items: center;
}}
.agy-math-sup, .agy-math-sub {{
    font-size: 0.72em;
    line-height: 1;
}}
.agy-math-sup {{ vertical-align: super; }}
.agy-math-sub {{ vertical-align: sub; }}
.agy-math-scripts {{
    display: inline-flex;
    flex-direction: column;
    justify-content: space-between;
    font-size: 0.7em;
    line-height: 1.05;
    margin-left: 0.08em;
    vertical-align: middle;
}}
.agy-math-bigop {{
    display: inline-flex;
    flex-direction: column;
    align-items: center;
    vertical-align: middle;
    margin: 0 0.18em;
}}
.agy-math-bigop-sym {{
    font-size: 1.45em;
    line-height: 1.05;
}}
.agy-math-bigop-lim {{
    font-size: 0.68em;
    line-height: 1.1;
}}
.agy-math-accent {{
    display: inline-flex;
    flex-direction: column;
    align-items: center;
    line-height: 1;
}}
.agy-math-accent-mark {{
    font-size: 0.78em;
    line-height: 0.65;
}}
.agy-math-overline {{
    border-top: 1.3px solid currentColor;
    padding-top: 0.06em;
}}
.agy-math-matrix-wrap {{
    display: inline-flex;
    align-items: stretch;
    vertical-align: middle;
    margin: 0 0.15em;
}}
.agy-math-delim {{
    font-size: 1.6em;
    font-weight: 300;
    display: inline-flex;
    align-items: center;
    padding: 0 0.08em;
}}
.agy-math-grid {{
    display: inline-grid;
    gap: 0.22em 0.65em;
    align-items: center;
    justify-items: center;
}}
.agy-math-text {{
    font-family: "Cantarell", "Inter", system-ui, sans-serif;
    font-size: 0.9em;
}}
.agy-math-bold {{ font-weight: 700; }}
.agy-math-op {{ margin: 0 0.16em; }}
.agy-math-row {{ display: inline-flex; align-items: center; gap: 0.1em; }}
.agy-math-lines {{
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 0.35em;
}}
#engine-badge {{
    position: fixed;
    right: 10px;
    bottom: 8px;
    font-size: 11px;
    padding: 2px 8px;
    border-radius: 999px;
    background: var(--pill-bg);
    color: var(--muted);
    border: 1px solid var(--border);
    opacity: 0.78;
    pointer-events: none;
}}
</style>
{vendor_tags}
</head>
<body>
<div id="formula-card"><div id="formula-root"></div></div>
<div id="engine-badge">{rendering_html}</div>
<script>
(() => {{
    const RAW_SOURCE = {source_js};
    const OFFLINE_BADGE = {offline_badge_js};
    const root = document.getElementById("formula-root");
    const card = document.getElementById("formula-card");
    const badge = document.getElementById("engine-badge");
    let settled = false;

    const stripDelimiters = (src) => {{
        let t = String(src || "").trim();
        if (t.startsWith("$$") && t.endsWith("$$") && t.length >= 4) return t.slice(2, -2).trim();
        if (t.startsWith("\\[") && t.endsWith("\\]") && t.length >= 4) return t.slice(2, -2).trim();
        if (t.startsWith("\\(") && t.endsWith("\\)") && t.length >= 4) return t.slice(2, -2).trim();
        if (t.startsWith("$") && t.endsWith("$") && t.length >= 2) return t.slice(1, -1).trim();
        return t;
    }};

    const SOURCE = stripDelimiters(RAW_SOURCE);

    const emitSvgWrapper = () => {{
        requestAnimationFrame(() => {{
            try {{
                const rect = card.getBoundingClientRect();
                const w = Math.max(120, Math.ceil(rect.width + 16));
                const h = Math.max(60, Math.ceil(rect.height + 16));
                const baseCss = document.getElementById("agy-math-base-css")?.textContent || "";
                const svg =
                    `<svg xmlns="http://www.w3.org/2000/svg" width="${{w}}" height="${{h}}" viewBox="0 0 ${{w}} ${{h}}">` +
                    `<rect x="0" y="0" width="${{w}}" height="${{h}}" rx="10" fill="{bg}"/>` +
                    `<foreignObject x="8" y="8" width="${{w - 16}}" height="${{h - 16}}">` +
                    `<div xmlns="http://www.w3.org/1999/xhtml" style="color:{fg};background:{card};padding:16px 20px;border-radius:10px;border:1px solid {border};display:inline-flex;align-items:center;justify-content:center;font-size:18px;">` +
                    `<style>${{baseCss}}</style>` +
                    root.innerHTML +
                    `</div></foreignObject></svg>`;
                const hnd = window.webkit && window.webkit.messageHandlers && window.webkit.messageHandlers.agyDiagramSvg;
                if (hnd) hnd.postMessage(svg);
            }} catch (_e) {{}}
        }});
    }};

    const SYMBOLS = {{
        alpha: "α", beta: "β", gamma: "γ", delta: "δ", epsilon: "ϵ", varepsilon: "ε",
        zeta: "ζ", eta: "η", theta: "θ", vartheta: "ϑ", iota: "ι", kappa: "κ",
        lambda: "λ", mu: "μ", nu: "ν", xi: "ξ", pi: "π", varpi: "ϖ",
        rho: "ρ", varrho: "ϱ", sigma: "σ", varsigma: "ς", tau: "τ", upsilon: "υ",
        phi: "φ", varphi: "ϕ", chi: "χ", psi: "ψ", omega: "ω",
        Gamma: "Γ", Delta: "Δ", Theta: "Θ", Lambda: "Λ", Xi: "Ξ", Pi: "Π",
        Sigma: "Σ", Upsilon: "Υ", Phi: "Φ", Psi: "Ψ", Omega: "Ω",
        infty: "∞", le: "≤", leq: "≤", ge: "≥", geq: "≥", neq: "≠", ne: "≠",
        approx: "≈", equiv: "≡", cong: "≅", sim: "∼", simeq: "≃", propto: "∝",
        pm: "±", mp: "∓", times: "×", cdot: "·", div: "÷", ast: "∗", star: "⋆",
        circ: "∘", bullet: "•", oplus: "⊕", otimes: "⊗",
        to: "→", rightarrow: "→", leftarrow: "←", leftrightarrow: "↔",
        Rightarrow: "⇒", Leftarrow: "⇐", Leftrightarrow: "⇔", mapsto: "↦",
        implies: "⟹", iff: "⟺",
        partial: "∂", nabla: "∇", forall: "∀", exists: "∃", nexists: "∄",
        in: "∈", notin: "∉", ni: "∋", subset: "⊂", subseteq: "⊆",
        supset: "⊃", supseteq: "⊇", cup: "∪", cap: "∩", setminus: "∖",
        emptyset: "∅", varnothing: "∅", land: "∧", lor: "∨", lnot: "¬", neg: "¬",
        therefore: "∴", because: "∵", angle: "∠", perp: "⊥", parallel: "∥",
        triangle: "△", degree: "°", ldots: "…", cdots: "⋯", vdots: "⋮", ddots: "⋱",
        ell: "ℓ", hbar: "ℏ", Re: "ℜ", Im: "ℑ", aleph: "ℵ",
        quad: " ", qquad: "  "
    }};

    const BIG_OPS = {{
        sum: "∑", prod: "∏", coprod: "∐", int: "∫", iint: "∬", iiint: "∭",
        oint: "∮", bigcup: "⋃", bigcap: "⋂", bigoplus: "⊕", bigotimes: "⊗"
    }};

    const BLACKBOARD = {{
        R: "ℝ", N: "ℕ", Z: "ℤ", Q: "ℚ", C: "ℂ", E: "𝔼", P: "ℙ", H: "ℍ", F: "𝔽"
    }};

    const FUNCS = new Set([
        "sin", "cos", "tan", "sec", "csc", "cot", "arcsin", "arccos", "arctan",
        "sinh", "cosh", "tanh", "log", "ln", "exp", "lim", "sup", "inf",
        "max", "min", "arg", "det", "dim", "ker", "gcd", "deg", "Pr"
    ]);

    const escHtml = (s) => String(s)
        .replace(/&/g, "&amp;")
        .replace(/</g, "&lt;")
        .replace(/>/g, "&gt;");

    function parseLatexToHtml(src) {{
        let pos = 0;
        const len = src.length;
        const skipWs = () => {{ while (pos < len && /[ \t\r\n]/.test(src[pos])) pos++; }};

        function readGroupOrAtom() {{
            skipWs();
            if (pos >= len) return "";
            if (src[pos] === "{{") {{
                pos++;
                const inner = parseSeq("}}");
                if (pos < len && src[pos] === "}}") pos++;
                return inner;
            }}
            if (src[pos] === "\\") return parseCommand();
            return escHtml(src[pos++]);
        }}

        function readRawGroup() {{
            skipWs();
            if (pos >= len) return "";
            if (src[pos] === "{{") {{
                pos++;
                let depth = 1;
                const start = pos;
                while (pos < len && depth > 0) {{
                    if (src[pos] === "{{") depth++;
                    else if (src[pos] === "}}") depth--;
                    if (depth > 0) pos++;
                }}
                const out = src.slice(start, pos);
                if (pos < len && src[pos] === "}}") pos++;
                return out;
            }}
            return src[pos++];
        }}

        function readOptionalBracket() {{
            skipWs();
            if (pos < len && src[pos] === "[") {{
                pos++;
                const start = pos;
                let depth = 1;
                while (pos < len && depth > 0) {{
                    if (src[pos] === "[") depth++;
                    else if (src[pos] === "]") depth--;
                    if (depth > 0) pos++;
                }}
                const out = src.slice(start, pos);
                if (pos < len && src[pos] === "]") pos++;
                return out;
            }}
            return null;
        }}

        function parseCommand() {{
            pos++; // skip '\'
            if (pos >= len) return "";
            const ch = src[pos];
            if (!/[A-Za-z]/.test(ch)) {{
                pos++;
                if (ch === "\\") return "<br>";
                if (ch === "," || ch === ":") return "&thinsp;";
                if (ch === ";") return "&ensp;";
                if (ch === "!") return "";
                if (ch === " ") return "&nbsp;";
                return escHtml(ch);
            }}
            const start = pos;
            while (pos < len && /[A-Za-z]/.test(src[pos])) pos++;
            const cmd = src.slice(start, pos);

            if (cmd === "frac" || cmd === "dfrac" || cmd === "tfrac") {{
                const num = readGroupOrAtom();
                const den = readGroupOrAtom();
                return `<span class="agy-math-frac"><span class="agy-math-frac-num">${{num}}</span><span class="agy-math-frac-den">${{den}}</span></span>`;
            }}
            if (cmd === "binom") {{
                const top = readGroupOrAtom();
                const bot = readGroupOrAtom();
                return `<span class="agy-math-matrix-wrap"><span class="agy-math-delim">(</span><span class="agy-math-frac"><span style="padding:0 0.2em">${{top}}</span><span style="padding:0 0.2em">${{bot}}</span></span><span class="agy-math-delim">)</span></span>`;
            }}
            if (cmd === "sqrt") {{
                const idx = readOptionalBracket();
                const body = readGroupOrAtom();
                const idxHtml = idx !== null ? `<sup class="agy-math-sup">${{parseLatexToHtml(idx)}}</sup>` : "";
                return `${{idxHtml}}<span class="agy-math-sqrt"><span class="agy-math-sqrt-rad">√</span><span class="agy-math-sqrt-body">${{body}}</span></span>`;
            }}
            if (cmd === "text" || cmd === "mathrm" || cmd === "operatorname") {{
                return `<span class="agy-math-text">${{escHtml(readRawGroup())}}</span>`;
            }}
            if (cmd === "mathbf" || cmd === "textbf" || cmd === "boldsymbol") {{
                return `<span class="agy-math-bold">${{readGroupOrAtom()}}</span>`;
            }}
            if (cmd === "mathit") {{
                return `<span style="font-style:italic">${{readGroupOrAtom()}}</span>`;
            }}
            if (cmd === "mathbb") {{
                const raw = readRawGroup();
                return Array.from(raw).map(c => BLACKBOARD[c] || escHtml(c)).join("");
            }}
            if (cmd === "mathcal") {{
                return `<span style="font-style:italic">${{escHtml(readRawGroup())}}</span>`;
            }}
            if (cmd === "overline") {{
                return `<span class="agy-math-overline">${{readGroupOrAtom()}}</span>`;
            }}
            if (cmd === "hat" || cmd === "bar" || cmd === "vec" || cmd === "tilde" || cmd === "dot") {{
                const mark = cmd === "hat" ? "^" : (cmd === "bar" ? "¯" : (cmd === "vec" ? "→" : (cmd === "tilde" ? "˜" : "˙")));
                return `<span class="agy-math-accent"><span class="agy-math-accent-mark">${{mark}}</span><span>${{readGroupOrAtom()}}</span></span>`;
            }}
            if (cmd === "overset") {{
                const over = readGroupOrAtom();
                const base = readGroupOrAtom();
                return `<span class="agy-math-bigop"><span class="agy-math-bigop-lim">${{over}}</span><span>${{base}}</span></span>`;
            }}
            if (cmd === "underset") {{
                const under = readGroupOrAtom();
                const base = readGroupOrAtom();
                return `<span class="agy-math-bigop"><span>${{base}}</span><span class="agy-math-bigop-lim">${{under}}</span></span>`;
            }}
            if (cmd === "left" || cmd === "right") {{
                skipWs();
                if (pos < len) {{
                    const d = src[pos] === "\\" ? parseCommand() : src[pos++];
                    if (d === ".") return "";
                    return escHtml(d);
                }}
                return "";
            }}
            if (cmd === "begin") {{
                const env = readRawGroup().trim();
                const endMarker = `\\end{{${{env}}}}`;
                const endIdx = src.indexOf(endMarker, pos);
                const inner = endIdx >= 0 ? src.slice(pos, endIdx) : src.slice(pos);
                pos = endIdx >= 0 ? endIdx + endMarker.length : len;
                const rows = inner.split(/\\\\/).map(r => r.split("&").map(c => parseLatexToHtml(c.trim())));
                const cols = Math.max(...rows.map(r => r.length), 1);
                const cells = rows.flatMap(r => r.map(c => `<span>${{c}}</span>`)).join("");
                const grid = `<span class="agy-math-grid" style="grid-template-columns:repeat(${{cols}}, auto)">${{cells}}</span>`;
                if (env === "pmatrix") return `<span class="agy-math-matrix-wrap"><span class="agy-math-delim">(</span>${{grid}}<span class="agy-math-delim">)</span></span>`;
                if (env === "bmatrix") return `<span class="agy-math-matrix-wrap"><span class="agy-math-delim">[</span>${{grid}}<span class="agy-math-delim">]</span></span>`;
                if (env === "vmatrix") return `<span class="agy-math-matrix-wrap"><span class="agy-math-delim">|</span>${{grid}}<span class="agy-math-delim">|</span></span>`;
                if (env === "cases") return `<span class="agy-math-matrix-wrap"><span class="agy-math-delim">{{</span>${{grid}}</span>`;
                return grid;
            }}
            if (BIG_OPS[cmd]) {{
                let sub = "";
                let sup = "";
                for (let k = 0; k < 2; k++) {{
                    skipWs();
                    if (pos < len && src[pos] === "_") {{ pos++; sub = readGroupOrAtom(); }}
                    else if (pos < len && src[pos] === "^") {{ pos++; sup = readGroupOrAtom(); }}
                }}
                if (sub || sup) {{
                    return `<span class="agy-math-bigop"><span class="agy-math-bigop-lim">${{sup}}</span><span class="agy-math-bigop-sym">${{BIG_OPS[cmd]}}</span><span class="agy-math-bigop-lim">${{sub}}</span></span>`;
                }}
                return `<span class="agy-math-bigop-sym">${{BIG_OPS[cmd]}}</span>`;
            }}
            if (FUNCS.has(cmd)) {{
                return `<span class="agy-math-text">${{escHtml(cmd)}}</span>`;
            }}
            if (SYMBOLS[cmd]) {{
                return `<span class="agy-math-op">${{SYMBOLS[cmd]}}</span>`;
            }}
            return `<span class="agy-math-text">${{escHtml(cmd)}}</span>`;
        }}

        function parseSeq(stopChar) {{
            const out = [];
            while (pos < len) {{
                skipWs();
                if (pos >= len) break;
                if (stopChar && src[pos] === stopChar) break;

                let atom = "";
                if (src[pos] === "{{") {{
                    pos++;
                    atom = `<span class="agy-math-row">${{parseSeq("}}")}}</span>`;
                    if (pos < len && src[pos] === "}}") pos++;
                }} else if (src[pos] === "\\") {{
                    atom = parseCommand();
                }} else {{
                    const c = src[pos++];
                    if (c === "^" || c === "_") {{
                        const script = readGroupOrAtom();
                        out.push(c === "^" ? `<sup class="agy-math-sup">${{script}}</sup>` : `<sub class="agy-math-sub">${{script}}</sub>`);
                        continue;
                    }}
                    atom = (c === "-") ? "−" : escHtml(c);
                }}

                let sup = null;
                let sub = null;
                for (let k = 0; k < 2; k++) {{
                    skipWs();
                    if (pos < len && src[pos] === "^" && sup === null) {{
                        pos++;
                        sup = readGroupOrAtom();
                    }} else if (pos < len && src[pos] === "_" && sub === null) {{
                        pos++;
                        sub = readGroupOrAtom();
                    }}
                }}
                if (sup !== null && sub !== null) {{
                    out.push(`<span>${{atom}}</span><span class="agy-math-scripts"><span>${{sup}}</span><span>${{sub}}</span></span>`);
                }} else if (sup !== null) {{
                    out.push(`<span>${{atom}}</span><sup class="agy-math-sup">${{sup}}</sup>`);
                }} else if (sub !== null) {{
                    out.push(`<span>${{atom}}</span><sub class="agy-math-sub">${{sub}}</sub>`);
                }} else {{
                    out.push(atom);
                }}
            }}
            return out.join("");
        }}

        return parseSeq(null);
    }}

    const postLatexSize = () => {{
        try {{
            const h = window.webkit && window.webkit.messageHandlers && window.webkit.messageHandlers.agyDiagramSize;
            if (!h) return;
            const rect = root.getBoundingClientRect();
            const px = Math.ceil((rect && rect.height ? rect.height : root.scrollHeight || 110) + 42);
            h.postMessage(String(px));
        }} catch (_e) {{}}
    }};

    const renderOffline = (label) => {{
        if (settled) return;
        settled = true;
        const lines = SOURCE.split(/\\\\(?=\s|$|\n)/).map(s => s.trim()).filter(Boolean);
        if (lines.length > 1 && !SOURCE.includes("\\begin{{")) {{
            root.innerHTML = `<div class="agy-math-lines">${{lines.map(l => `<div class="agy-math">${{parseLatexToHtml(l)}}</div>`).join("")}}</div>`;
        }} else {{
            root.innerHTML = `<div class="agy-math">${{parseLatexToHtml(SOURCE)}}</div>`;
        }}
        badge.textContent = label || OFFLINE_BADGE;
        emitSvgWrapper();
        requestAnimationFrame(() => postLatexSize());
    }};

    const runKatex = () => {{
        if (settled || !window.katex) return;
        try {{
            window.katex.render(SOURCE, root, {{
                displayMode: true,
                throwOnError: false,
                strict: false
            }});
            settled = true;
            badge.textContent = "KaTeX 0.16";
            emitSvgWrapper();
            requestAnimationFrame(() => postLatexSize());
        }} catch (_err) {{
            renderOffline(OFFLINE_BADGE);
        }}
    }};

    window.__agyKatexLoaded = () => runKatex();
    window.__agyKatexFailed = () => renderOffline(OFFLINE_BADGE);

    if (window.katex) {{
        runKatex();
    }} else {{
        setTimeout(() => {{
            if (!settled) {{
                if (window.katex) runKatex();
                else renderOffline(OFFLINE_BADGE);
            }}
        }}, 3000);
    }}
}})();
</script>
</body>
</html>"#,
        html_lang = html_lang,
        rendering_html = rendering_html,
        offline_badge_js = offline_badge_js,
        theme_mode = theme_mode,
        bg = pal.bg,
        fg = pal.fg,
        card = pal.card,
        border = pal.border,
        muted = pal.muted,
        accent = pal.accent,
        pill_bg = pal.pill_bg,
        vendor_tags = vendor_tags,
        source_js = source_js,
    )
}

/// Builds an inline visual Mermaid / LaTeX card for rendered Markdown files inside the
/// right-hand `Просмотр` pane (never used in the chat feed). Automatically sizes itself to the
/// rendered diagram height and provides a **Диаграмма ↔ Код** toggle plus **«Во вкладке»**.
pub(in crate::ui::preview_pane) fn build_inline_diagram_card(
    kind_str: &str,
    source: &str,
    event_handler: &PreviewEventHandler,
) -> Option<gtk::Widget> {
    #[cfg(feature = "preview-webkit")]
    {
        let kind = if kind_str.eq_ignore_ascii_case("mermaid") {
            DiagramKind::Mermaid
        } else {
            DiagramKind::Latex
        };

        let trimmed = source.trim().to_string();
        if trimmed.is_empty() {
            return None;
        }

        let card = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(0)
            .hexpand(true)
            .overflow(gtk::Overflow::Hidden)
            .css_classes(["code-block-card", "md-diagram-card"])
            .build();

        let header = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(6)
            .valign(gtk::Align::Center)
            .css_classes(["code-block-header", "md-diagram-header"])
            .build();

        let badge_lbl = gtk::Label::builder()
            .label(match kind {
                DiagramKind::Mermaid => i18n::t("preview.diagram.inline_mermaid_badge"),
                DiagramKind::Latex => i18n::t("preview.diagram.inline_latex_badge"),
            })
            .halign(gtk::Align::Start)
            .hexpand(true)
            .css_classes(["caption", "monospace", "dim-label"])
            .build();
        header.append(&badge_lbl);

        // Segmented toggle: Diagram / Formula <-> Code
        let mode_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(0)
            .valign(gtk::Align::Center)
            .css_classes(["linked", "preview-mode-switch"])
            .build();
        let render_toggle = gtk::ToggleButton::builder()
            .label(match kind {
                DiagramKind::Mermaid => i18n::t("preview.diagram.tab_diagram"),
                DiagramKind::Latex => i18n::t("preview.diagram.tab_formula"),
            })
            .active(true)
            .focus_on_click(false)
            .css_classes(["caption", "preview-mode-btn"])
            .build();
        let code_toggle = gtk::ToggleButton::builder()
            .label(i18n::t("preview.common.code"))
            .group(&render_toggle)
            .focus_on_click(false)
            .css_classes(["caption", "preview-mode-btn"])
            .build();
        mode_box.append(&render_toggle);
        mode_box.append(&code_toggle);
        header.append(&mode_box);

        // Open in dedicated tab (for Export SVG/PNG & Screenshot to chat)
        let open_tab_btn = gtk::Button::builder()
            .icon_name("agy-eye-symbolic")
            .tooltip_text(i18n::t("preview.diagram.open_tab_tip"))
            .focus_on_click(false)
            .css_classes(["flat", "code-copy-btn"])
            .build();
        {
            let eh = Rc::clone(event_handler);
            let src = trimmed.clone();
            open_tab_btn.connect_clicked(move |_| {
                let line_cnt = src.lines().count().max(1);
                let item = match kind {
                    DiagramKind::Mermaid => PreviewItem {
                        id: format!("mermaid:{}:{}", src.len(), line_cnt),
                        title: i18n::t("preview.diagram.mermaid_title").to_string(),
                        subtitle: Some(i18n::tn("preview.diagram.lines", line_cnt)),
                        icon_name: "agy-eye-symbolic",
                        badge: Some("mermaid".to_string()),
                        kind: crate::state::PreviewObjectKind::Mermaid {
                            source: src.clone(),
                            file_path: None,
                        },
                    },
                    DiagramKind::Latex => PreviewItem {
                        id: format!("latex:{}:{}", src.len(), line_cnt),
                        title: i18n::t("preview.diagram.latex_title").to_string(),
                        subtitle: Some(i18n::tn("preview.diagram.lines", line_cnt)),
                        icon_name: "agy-math-symbolic",
                        badge: Some("LaTeX".to_string()),
                        kind: crate::state::PreviewObjectKind::Latex {
                            source: src.clone(),
                        },
                    },
                };
                emit_preview_event(&eh, PreviewEvent::OpenPreviewItem(item));
            });
        }
        header.append(&open_tab_btn);

        let copy_btn = gtk::Button::builder()
            .icon_name("agy-copy-symbolic")
            .tooltip_text(i18n::t("preview.diagram.copy_source_tip"))
            .focus_on_click(false)
            .css_classes(["flat", "code-copy-btn"])
            .build();
        {
            let eh = Rc::clone(event_handler);
            let src = trimmed.clone();
            copy_btn.connect_clicked(move |_| {
                if let Some(display) = gtk::gdk::Display::default() {
                    display.clipboard().set_text(&src);
                }
                emit_preview_event(
                    &eh,
                    PreviewEvent::Toast(i18n::t("preview.diagram.copied_source_toast").to_string()),
                );
            });
        }
        header.append(&copy_btn);
        card.append(&header);

        // Isolated ephemeral WebKit6 view with auto-height sizing
        let session = webkit6::NetworkSession::new_ephemeral();
        let ucm = webkit6::UserContentManager::new();
        ucm.register_script_message_handler("agyDiagramSize", None);

        let settings = webkit6::Settings::new();
        settings.set_allow_universal_access_from_file_urls(false);
        settings.set_allow_file_access_from_file_urls(false);
        settings.set_enable_javascript(true);

        let initial_h = match kind {
            DiagramKind::Mermaid => 240,
            DiagramKind::Latex => 110,
        };
        let web_view = webkit6::WebView::builder()
            .network_session(&session)
            .user_content_manager(&ucm)
            .settings(&settings)
            .hexpand(true)
            .vexpand(false)
            .height_request(initial_h)
            .build();

        {
            let wv_weak = web_view.downgrade();
            ucm.connect_script_message_received(Some("agyDiagramSize"), move |_, val| {
                let raw = val.to_str();
                if let Ok(parsed) = raw.trim().parse::<i32>()
                    && let Some(wv) = wv_weak.upgrade()
                {
                    let clamped = parsed.clamp(96, 680);
                    if (wv.height_request() - clamped).abs() > 4 {
                        wv.set_height_request(clamped);
                    }
                }
            });
        }

        // Sandbox navigation inside inline diagram cards
        {
            let eh = Rc::clone(event_handler);
            web_view.connect_decide_policy(move |_wv, decision, dtype| {
                if !matches!(
                    dtype,
                    webkit6::PolicyDecisionType::NavigationAction
                        | webkit6::PolicyDecisionType::NewWindowAction
                ) {
                    return false;
                }
                let Some(nav) = decision.downcast_ref::<webkit6::NavigationPolicyDecision>() else {
                    return false;
                };
                let Some(action) = nav.navigation_action() else {
                    return false;
                };
                let Some(uri_gs) = action.request().and_then(|r| r.uri()) else {
                    return false;
                };
                let lower = uri_gs.as_str().trim().to_ascii_lowercase();
                if lower == "about:blank"
                    || lower == "about:srcdoc"
                    || lower.starts_with("data:")
                    || lower.starts_with("blob:")
                {
                    decision.use_();
                    return true;
                }
                decision.ignore();
                if lower.starts_with("http://") || lower.starts_with("https://") {
                    emit_preview_event(&eh, PreviewEvent::OpenUri(uri_gs.to_string()));
                }
                true
            });
        }

        let load_for_theme = {
            let wv = web_view.clone();
            let src = trimmed.clone();
            Rc::new(move |is_dark: bool| {
                let html = match kind {
                    DiagramKind::Mermaid => build_mermaid_html(&src, is_dark),
                    DiagramKind::Latex => build_latex_html(&src, is_dark),
                };
                wv.load_html(&html, None);
            })
        };
        load_for_theme(adw::StyleManager::default().is_dark());

        // Keep inline diagram theme synced with Adwaita Light/Dark for the widget's lifetime
        {
            let style_mgr = adw::StyleManager::default();
            let load_cb = Rc::clone(&load_for_theme);
            let handler_id = style_mgr.connect_dark_notify(move |mgr| {
                load_cb(mgr.is_dark());
            });
            let slot = Rc::new(RefCell::new(Some(handler_id)));
            web_view.connect_destroy(move |wv| {
                if let Some(id) = slot.borrow_mut().take() {
                    adw::StyleManager::default().disconnect(id);
                }
                wv.stop_loading();
                wv.terminate_web_process();
            });
        }

        // Source view for Код mode
        let lang_hint = match kind {
            DiagramKind::Mermaid => "mermaid",
            DiagramKind::Latex => "latex",
        };
        let (sv_view, _) = build_source_view(lang_hint, &trimmed, true);
        let code_scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Automatic)
            .vscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_width(false)
            .propagate_natural_height(true)
            .max_content_height(320)
            .child(&sv_view)
            .build();

        let stack = gtk::Stack::builder()
            .transition_type(gtk::StackTransitionType::Crossfade)
            .transition_duration(100)
            .vhomogeneous(false)
            .hexpand(true)
            .build();
        stack.add_named(&web_view, Some("render"));
        stack.add_named(&code_scroll, Some("code"));
        stack.set_visible_child_name("render");

        {
            let st = stack.clone();
            code_toggle.connect_toggled(move |btn| {
                st.set_visible_child_name(if btn.is_active() { "code" } else { "render" });
            });
        }

        card.append(&stack);
        Some(card.upcast())
    }

    #[cfg(not(feature = "preview-webkit"))]
    {
        let _ = (kind_str, source, event_handler);
        None
    }
}

/// Builds a **Диаграмма ↔ Код** preview for read-only Mermaid diagrams (`PreviewObjectKind::Mermaid`).
pub(in crate::ui::preview_pane) fn build_mermaid_preview(
    container: &gtk::Box,
    meta_bar: &gtk::Box,
    source: &str,
    event_handler: &PreviewEventHandler,
) -> Option<SearchBarHandle> {
    let (_, search) = build_diagram_shell(
        DiagramKind::Mermaid,
        i18n::t("preview.diagram.tab_diagram"),
        i18n::t("preview.common.code"),
        i18n::t("preview.diagram.mermaid_render_tip"),
        i18n::t("preview.diagram.mermaid_source_tip"),
        container,
        meta_bar,
        event_handler,
        None,
        source,
    );
    search
}

/// Builds a live-editable Mermaid/Code preview for `.mmd` / `.mermaid` workspace files.
pub(in crate::ui::preview_pane) fn build_mermaid_file_preview(
    pane: &PreviewPane,
    container: &gtk::Box,
    meta_bar: &gtk::Box,
    page: &adw::TabPage,
    item: &PreviewItem,
    path: &Path,
    content: &str,
) -> (Option<EditableTabHandle>, Option<SearchBarHandle>) {
    build_diagram_shell(
        DiagramKind::Mermaid,
        i18n::t("preview.diagram.tab_diagram"),
        i18n::t("preview.common.code"),
        i18n::t("preview.diagram.mermaid_render_tip"),
        i18n::t("preview.diagram.mermaid_edit_tip"),
        container,
        meta_bar,
        &pane.event_handler,
        Some((pane, page, item, path)),
        content,
    )
}

/// Builds a Formula/LaTeX preview for LaTeX math expressions (`PreviewObjectKind::Latex`).
pub(in crate::ui::preview_pane) fn build_latex_preview(
    container: &gtk::Box,
    meta_bar: &gtk::Box,
    source: &str,
    event_handler: &PreviewEventHandler,
) -> Option<SearchBarHandle> {
    let (_, search) = build_diagram_shell(
        DiagramKind::Latex,
        i18n::t("preview.diagram.tab_formula"),
        "LaTeX",
        i18n::t("preview.diagram.latex_render_tip"),
        i18n::t("preview.diagram.latex_source_tip"),
        container,
        meta_bar,
        event_handler,
        None,
        source,
    );
    search
}

#[allow(clippy::too_many_arguments)]
fn build_diagram_shell(
    kind: DiagramKind,
    view_label: &str,
    code_label: &str,
    view_tooltip: &str,
    code_tooltip: &str,
    container: &gtk::Box,
    meta_bar: &gtk::Box,
    event_handler: &PreviewEventHandler,
    editable_ctx: Option<(&PreviewPane, &adw::TabPage, &PreviewItem, &Path)>,
    source: &str,
) -> (Option<EditableTabHandle>, Option<SearchBarHandle>) {
    let mode_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(0)
        .valign(gtk::Align::Center)
        .css_classes(["linked", "preview-mode-switch"])
        .build();
    let view_toggle = gtk::ToggleButton::builder()
        .label(view_label)
        .active(true)
        .focus_on_click(false)
        .tooltip_text(view_tooltip)
        .css_classes(["caption", "preview-mode-btn"])
        .build();
    let code_toggle = gtk::ToggleButton::builder()
        .label(code_label)
        .focus_on_click(false)
        .tooltip_text(code_tooltip)
        .css_classes(["caption", "preview-mode-btn"])
        .build();
    code_toggle.set_group(Some(&view_toggle));
    mode_box.append(&view_toggle);
    mode_box.append(&code_toggle);
    meta_bar.append(&mode_box);

    let code_actions_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(4)
        .valign(gtk::Align::Center)
        .visible(false)
        .build();
    meta_bar.append(&code_actions_box);

    let code_host = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(0)
        .vexpand(true)
        .hexpand(true)
        .build();

    let (editor_handle, search_handle) = if let Some((pane, page, item, path)) = editable_ctx {
        let built = super::editor::build_editable_file_view(
            pane,
            &code_host,
            &code_actions_box,
            page,
            item,
            path,
            source,
        );
        (Some(built.editor), built.search)
    } else {
        let lang_hint = match kind {
            DiagramKind::Mermaid => "mermaid",
            DiagramKind::Latex => "latex",
        };
        let (sv_view, sv_buf) = build_source_view(lang_hint, source, true);
        let search = SearchBarHandle::new(sv_view.clone(), sv_buf);
        let search_btn = gtk::Button::builder()
            .icon_name("agy-search-symbolic")
            .tooltip_text(i18n::t("preview.common.search_ctrl_f_tip"))
            .focus_on_click(false)
            .css_classes(["flat", "circular", "capsule-mini-btn"])
            .build();
        let sr = search.clone();
        search_btn.connect_clicked(move |_| sr.reveal_and_focus());
        code_actions_box.append(&search_btn);

        code_host.append(&search.revealer);
        let scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Automatic)
            .vscrollbar_policy(gtk::PolicyType::Automatic)
            .vexpand(true)
            .hexpand(true)
            .child(&sv_view)
            .build();
        code_host.append(&scroller);
        (None, search)
    };

    let rendered_host = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(0)
        .vexpand(true)
        .hexpand(true)
        .build();

    let stack = gtk::Stack::builder()
        .transition_type(gtk::StackTransitionType::Crossfade)
        .transition_duration(120)
        .vexpand(true)
        .hexpand(true)
        .build();
    stack.add_named(&rendered_host, Some("rendered"));
    stack.add_named(&code_host, Some("code"));
    stack.set_visible_child_name("rendered");
    container.append(&stack);

    let live_source_fn: Rc<dyn Fn() -> String> = match &editor_handle {
        Some(ed) => {
            let ed_c = ed.clone();
            Rc::new(move || ed_c.current_text())
        }
        None => {
            let owned = source.to_string();
            Rc::new(move || owned.clone())
        }
    };

    #[cfg(feature = "preview-webkit")]
    let rerender_cb: Option<Rc<dyn Fn()>> = Some(build_webkit_diagram_view(
        kind,
        &rendered_host,
        live_source_fn,
        event_handler,
    ));

    #[cfg(not(feature = "preview-webkit"))]
    let rerender_cb: Option<Rc<dyn Fn()>> = {
        let _ = live_source_fn;
        build_fallback_diagram_view(
            kind,
            &rendered_host,
            &code_toggle,
            editable_ctx.map(|(_, _, _, p)| p),
            event_handler,
        );
        None
    };

    // Automatically switch to Code view if Ctrl+F reveals the search bar.
    {
        let ct = code_toggle.clone();
        search_handle
            .revealer
            .connect_reveal_child_notify(move |rev| {
                if rev.reveals_child() && !ct.is_active() {
                    ct.set_active(true);
                }
            });
    }

    {
        let stack_ref = stack.clone();
        let actions_ref = code_actions_box.clone();
        let search_ref = search_handle.clone();
        code_toggle.connect_toggled(move |btn| {
            let in_code = btn.is_active();
            actions_ref.set_visible(in_code);
            if in_code {
                stack_ref.set_visible_child_name("code");
            } else {
                search_ref.hide_quietly();
                if let Some(rerender) = &rerender_cb {
                    rerender();
                }
                stack_ref.set_visible_child_name("rendered");
            }
        });
    }

    (editor_handle, Some(search_handle))
}

#[cfg(feature = "preview-webkit")]
fn build_webkit_diagram_view(
    kind: DiagramKind,
    host: &gtk::Box,
    live_source: Rc<dyn Fn() -> String>,
    event_handler: &PreviewEventHandler,
) -> Rc<dyn Fn()> {
    let session = webkit6::NetworkSession::new_ephemeral();
    let ucm = webkit6::UserContentManager::new();
    ucm.register_script_message_handler("agyDiagramSvg", None);

    let settings = webkit6::Settings::new();
    settings.set_allow_universal_access_from_file_urls(false);
    settings.set_allow_file_access_from_file_urls(false);
    settings.set_enable_javascript(true);

    let web_view = webkit6::WebView::builder()
        .network_session(&session)
        .user_content_manager(&ucm)
        .settings(&settings)
        .vexpand(true)
        .hexpand(true)
        .build();

    let captured_svg: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));
    {
        let svg_slot = Rc::clone(&captured_svg);
        ucm.connect_script_message_received(Some("agyDiagramSvg"), move |_, value| {
            let text = value.to_str().to_string();
            if !text.trim().is_empty() {
                *svg_slot.borrow_mut() = Some(text);
            }
        });
    }

    // Keep embedded links sandboxed inside diagrams.
    {
        let eh = Rc::clone(event_handler);
        web_view.connect_decide_policy(move |_wv, decision, dtype| {
            if !matches!(
                dtype,
                webkit6::PolicyDecisionType::NavigationAction
                    | webkit6::PolicyDecisionType::NewWindowAction
            ) {
                return false;
            }
            let Some(nav) = decision.downcast_ref::<webkit6::NavigationPolicyDecision>() else {
                return false;
            };
            let Some(action) = nav.navigation_action() else {
                return false;
            };
            let Some(uri_gs) = action.request().and_then(|r| r.uri()) else {
                return false;
            };
            let uri = uri_gs.as_str();
            let lower = uri.trim().to_ascii_lowercase();
            if lower == "about:blank"
                || lower == "about:srcdoc"
                || lower.starts_with("data:")
                || lower.starts_with("blob:")
            {
                decision.use_();
                return true;
            }
            decision.ignore();
            if (dtype == webkit6::PolicyDecisionType::NewWindowAction
                || action.navigation_type() == webkit6::NavigationType::LinkClicked)
                && (lower.starts_with("http://") || lower.starts_with("https://"))
            {
                emit_preview_event(&eh, PreviewEvent::OpenUri(uri.to_string()));
            }
            true
        });
    }

    // Action toolbar
    let action_bar = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(6)
        .valign(gtk::Align::Center)
        .css_classes(["workspace-sub-bar", "diagram-actions-bar"])
        .build();

    let make_btn = |icon: &str, label: &str, tooltip: &str| -> gtk::Button {
        let inner = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(5)
            .valign(gtk::Align::Center)
            .build();
        inner.append(&gtk::Image::from_icon_name(icon));
        inner.append(&gtk::Label::builder().label(label).css_classes(["caption"]).build());
        gtk::Button::builder()
            .child(&inner)
            .tooltip_text(tooltip)
            .focus_on_click(false)
            .css_classes(["flat", "diagram-action-btn"])
            .build()
    };

    let export_svg_btn = make_btn(
        "agy-save-symbolic",
        i18n::t("preview.diagram.export_svg"),
        i18n::t("preview.diagram.export_svg_tip"),
    );
    let export_png_btn = make_btn(
        "agy-photo-symbolic",
        i18n::t("preview.diagram.export_png"),
        i18n::t("preview.diagram.export_png_tip"),
    );
    let screenshot_btn = make_btn(
        "agy-camera-symbolic",
        i18n::t("preview.diagram.screenshot_to_chat"),
        i18n::t("preview.diagram.screenshot_to_chat_tip"),
    );

    action_bar.append(&export_svg_btn);
    action_bar.append(&export_png_btn);
    action_bar.append(&screenshot_btn);
    host.append(&action_bar);
    host.append(&web_view);

    // Export SVG
    {
        let svg_slot = Rc::clone(&captured_svg);
        let eh = Rc::clone(event_handler);
        let anchor = export_svg_btn.clone();
        export_svg_btn.connect_clicked(move |_| {
            let Some(svg_text) = svg_slot.borrow().clone() else {
                emit_preview_event(
                    &eh,
                    PreviewEvent::Toast(
                        i18n::t("preview.diagram.svg_not_ready_toast").to_string(),
                    ),
                );
                return;
            };
            save_bytes_via_dialog(
                &anchor,
                i18n::t("preview.diagram.dialog_export_svg"),
                kind.export_svg_name(),
                i18n::t("preview.diagram.filter_svg"),
                "*.svg",
                svg_text.into_bytes(),
                &eh,
                i18n::t("preview.diagram.svg_saved_prefix"),
            );
        });
    }

    // Export PNG
    {
        let wv = web_view.clone();
        let eh = Rc::clone(event_handler);
        let anchor = export_png_btn.clone();
        export_png_btn.connect_clicked(move |_| {
            let eh_cb = Rc::clone(&eh);
            let anchor_cb = anchor.clone();
            wv.snapshot(
                webkit6::SnapshotRegion::Visible,
                webkit6::SnapshotOptions::NONE,
                gio::Cancellable::NONE,
                move |res| match res {
                    Ok(texture) => {
                        let png_bytes = texture.save_to_png_bytes().to_vec();
                        save_bytes_via_dialog(
                            &anchor_cb,
                            i18n::t("preview.diagram.dialog_export_png"),
                            kind.export_png_name(),
                            i18n::t("preview.diagram.filter_png"),
                            "*.png",
                            png_bytes,
                            &eh_cb,
                            i18n::t("preview.diagram.png_saved_prefix"),
                        );
                    }
                    Err(err) => emit_preview_event(
                        &eh_cb,
                        PreviewEvent::Toast(i18n::tf(
                            "preview.diagram.png_snapshot_err",
                            &[("err", &err.to_string())],
                        )),
                    ),
                },
            );
        });
    }

    // Visual Feedback Loop: Screenshot -> chat
    {
        let wv = web_view.clone();
        let eh = Rc::clone(event_handler);
        screenshot_btn.connect_clicked(move |_| {
            let eh_cb = Rc::clone(&eh);
            wv.snapshot(
                webkit6::SnapshotRegion::Visible,
                webkit6::SnapshotOptions::NONE,
                gio::Cancellable::NONE,
                move |res| match res {
                    Ok(texture) => {
                        let png_bytes = texture.save_to_png_bytes().to_vec();
                        emit_preview_event(
                            &eh_cb,
                            PreviewEvent::AttachScreenshot {
                                name: kind.screenshot_name().to_string(),
                                png_bytes,
                            },
                        );
                    }
                    Err(err) => emit_preview_event(
                        &eh_cb,
                        PreviewEvent::Toast(i18n::tf(
                            "preview.common.screenshot_err_toast",
                            &[("err", &err.to_string())],
                        )),
                    ),
                },
            );
        });
    }

    let render_now: Rc<dyn Fn()> = Rc::new({
        let wv_weak = web_view.downgrade();
        let svg_slot = Rc::clone(&captured_svg);
        let get_src = Rc::clone(&live_source);
        move || {
            let Some(wv) = wv_weak.upgrade() else {
                return;
            };
            let is_dark = adw::StyleManager::default().is_dark();
            apply_webview_theme_bg(&wv, is_dark);
            *svg_slot.borrow_mut() = None;
            let html = kind.build_html(&get_src(), is_dark);
            wv.load_html(&html, None);
        }
    });

    // Dynamic Light/Dark theme synchronization with signal cleanup on destroy.
    let style_mgr = adw::StyleManager::default();
    let rerender_theme = Rc::clone(&render_now);
    let handler_id = style_mgr.connect_dark_notify(move |_| {
        rerender_theme();
    });
    let handler_slot = Rc::new(RefCell::new(Some(handler_id)));
    web_view.connect_destroy(move |wv| {
        if let Some(id) = handler_slot.borrow_mut().take() {
            adw::StyleManager::default().disconnect(id);
        }
        wv.stop_loading();
        wv.terminate_web_process();
    });

    render_now();
    render_now
}

#[cfg(feature = "preview-webkit")]
fn apply_webview_theme_bg(web_view: &webkit6::WebView, is_dark: bool) {
    let rgba = if is_dark {
        webkit6::gdk::RGBA::new(0.118, 0.118, 0.118, 1.0)
    } else {
        webkit6::gdk::RGBA::new(0.980, 0.980, 0.980, 1.0)
    };
    web_view.set_background_color(&rgba);
}

#[cfg(feature = "preview-webkit")]
#[allow(clippy::too_many_arguments)]
fn save_bytes_via_dialog(
    parent_anchor: &impl IsA<gtk::Widget>,
    title: &str,
    initial_name: &str,
    filter_name: &str,
    pattern: &str,
    bytes: Vec<u8>,
    event_handler: &PreviewEventHandler,
    success_prefix: &str,
) {
    let filter = gtk::FileFilter::new();
    filter.set_name(Some(filter_name));
    filter.add_pattern(pattern);
    let filters = gio::ListStore::new::<gtk::FileFilter>();
    filters.append(&filter);

    let dialog = gtk::FileDialog::builder()
        .title(title)
        .initial_name(initial_name)
        .filters(&filters)
        .modal(true)
        .build();

    let parent = parent_anchor
        .root()
        .and_then(|r| r.downcast::<gtk::Window>().ok());
    let eh = Rc::clone(event_handler);
    let ok_prefix = success_prefix.to_string();
    dialog.save(parent.as_ref(), gio::Cancellable::NONE, move |res| {
        let Ok(file) = res else {
            return;
        };
        let Some(path) = file.path() else {
            emit_preview_event(
                &eh,
                PreviewEvent::Toast(i18n::t("preview.diagram.no_save_path_toast").to_string()),
            );
            return;
        };
        match std::fs::write(&path, &bytes) {
            Ok(()) => {
                let name = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or_else(|| i18n::t("preview.tabs.fallback_filename"));
                emit_preview_event(
                    &eh,
                    PreviewEvent::Toast(i18n::tf(
                        "preview.diagram.file_saved_toast",
                        &[("prefix", &ok_prefix), ("name", name)],
                    )),
                );
            }
            Err(err) => {
                emit_preview_event(
                    &eh,
                    PreviewEvent::Toast(i18n::tf(
                        "preview.diagram.file_write_err_toast",
                        &[("err", &err.to_string())],
                    )),
                );
            }
        }
    });
}

#[cfg(not(feature = "preview-webkit"))]
fn build_fallback_diagram_view(
    kind: DiagramKind,
    host: &gtk::Box,
    code_toggle: &gtk::ToggleButton,
    file_path: Option<&Path>,
    event_handler: &PreviewEventHandler,
) {
    let (title, desc, code_btn_lbl) = match kind {
        DiagramKind::Mermaid => (
            i18n::t("preview.diagram.fallback_mermaid_title"),
            i18n::t("preview.diagram.fallback_mermaid_desc"),
            i18n::t("preview.common.open_code"),
        ),
        DiagramKind::Latex => (
            i18n::t("preview.diagram.fallback_latex_title"),
            i18n::t("preview.diagram.fallback_latex_desc"),
            i18n::t("preview.diagram.fallback_latex_btn"),
        ),
    };

    let card = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(10)
        .vexpand(true)
        .valign(gtk::Align::Center)
        .halign(gtk::Align::Center)
        .margin_top(18)
        .margin_bottom(18)
        .margin_start(20)
        .margin_end(20)
        .css_classes(["web-fallback-card"])
        .build();
    card.append(&build_empty_placeholder("agy-objects-symbolic", title, desc));

    let btn_row = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(8)
        .halign(gtk::Align::Center)
        .build();

    let code_btn = gtk::Button::builder()
        .label(code_btn_lbl)
        .focus_on_click(false)
        .css_classes(["suggested-action", "pill"])
        .build();
    let ct = code_toggle.clone();
    code_btn.connect_clicked(move |_| ct.set_active(true));
    btn_row.append(&code_btn);

    if let Some(p) = file_path {
        let open_btn = gtk::Button::builder()
            .label(i18n::t("preview.common.open_browser"))
            .focus_on_click(false)
            .css_classes(["pill"])
            .build();
        let eh = Rc::clone(event_handler);
        let p_buf = p.to_path_buf();
        open_btn.connect_clicked(move |_| {
            emit_preview_event(&eh, PreviewEvent::OpenExternalFile(p_buf.clone()));
        });
        btn_row.append(&open_btn);
    }

    card.append(&btn_row);
    host.append(&card);
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{build_latex_html, build_mermaid_html, is_mermaid_extension};

    #[test]
    fn detects_mermaid_extensions_case_insensitively() {
        assert!(is_mermaid_extension(Path::new("architecture.mmd")));
        assert!(is_mermaid_extension(Path::new("docs/FLOW.MMD")));
        assert!(is_mermaid_extension(Path::new("state.mermaid")));
        assert!(is_mermaid_extension(Path::new("GRAPH.MERMAID")));
        assert!(!is_mermaid_extension(Path::new("diagram.svg")));
        assert!(!is_mermaid_extension(Path::new("README.md")));
    }

    #[test]
    fn builds_mermaid_html_with_theme_escaping_and_offline_fallback() {
        let evil = "flowchart TD\n  A[\"</script><script>alert(1)</script>\"] --> B[Done]";
        let dark_html = build_mermaid_html(evil, true);
        let light_html = build_mermaid_html("sequenceDiagram\n  A->>B: Hi", false);

        assert!(dark_html.contains("#1e1e1e"));
        assert!(dark_html.contains("data-theme=\"dark\""));
        assert!(light_html.contains("#fafafa"));
        assert!(light_html.contains("data-theme=\"light\""));

        // Must neutralize script breakout
        assert!(!dark_html.contains("\"</script><script>alert(1)</script>\""));
        assert!(dark_html.contains("\\u003c/script\\u003e"));

        // Must include offline SVG renderer and IPC hook
        assert!(dark_html.contains("buildOfflineMermaidSvg"));
        assert!(dark_html.contains("renderFlowchartSvg"));
        assert!(dark_html.contains("renderSequenceSvg"));
        assert!(dark_html.contains("agyDiagramSvg"));
        assert!(dark_html.contains("3000"));
    }

    #[test]
    fn builds_latex_html_with_theme_escaping_and_offline_fallback() {
        let formula = r#"$$\frac{-b \pm \sqrt{b^2 - 4ac}}{2a} + \sum_{i=1}^{\infty} \alpha_i </script><img onerror=alert(1)>"#;
        let dark_html = build_latex_html(formula, true);
        let light_html = build_latex_html(r#"\int_0^1 x^2\,dx = \frac{1}{3}"#, false);

        assert!(dark_html.contains("#1e1e1e"));
        assert!(dark_html.contains("data-theme=\"dark\""));
        assert!(light_html.contains("#fafafa"));
        assert!(light_html.contains("data-theme=\"light\""));

        // Must neutralize HTML/script injection inside source JSON
        assert!(!dark_html.contains("</script><img"));
        assert!(dark_html.contains("\\u003c/script\\u003e"));

        // Must include KaTeX setup + offline parser + foreignObject SVG export
        assert!(dark_html.contains("parseLatexToHtml"));
        assert!(dark_html.contains("agy-math-frac"));
        assert!(dark_html.contains("agy-math-sqrt"));
        assert!(dark_html.contains("foreignObject"));
        assert!(dark_html.contains("agyDiagramSvg"));
    }
}
