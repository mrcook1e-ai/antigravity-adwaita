use std::collections::HashMap;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU8, Ordering};

use crate::state::LanguagePref;

/// Resolved active UI language.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Lang {
    En = 0,
    Ru = 1,
    ZhCn = 2,
}

#[allow(dead_code)]
impl Lang {
    pub const ALL: [Self; 3] = [Self::En, Self::Ru, Self::ZhCn];

    pub const fn code(self) -> &'static str {
        match self {
            Self::En => "en",
            Self::Ru => "ru",
            Self::ZhCn => "zh_cn",
        }
    }

    const fn from_u8(raw: u8) -> Self {
        match raw {
            1 => Self::Ru,
            2 => Self::ZhCn,
            _ => Self::En,
        }
    }
}

/// Global active UI language.
///
/// Defaults deterministically to `Lang::En` until [`init_language`] is called at
/// startup so unit tests produce identical output regardless of host `$LANG`.
static ACTIVE_LANG: AtomicU8 = AtomicU8::new(Lang::En as u8);

/// Captures the initial language chosen at startup so Preferences can show a
/// subtle restart notice whenever the user switches to a different language.
static STARTUP_LANG: OnceLock<Lang> = OnceLock::new();

struct Catalogs {
    en: HashMap<&'static str, &'static str>,
    ru: HashMap<&'static str, &'static str>,
    zh_cn: HashMap<&'static str, &'static str>,
}

static CATALOGS: OnceLock<Catalogs> = OnceLock::new();

const DOMAIN_SOURCES: [(&str, &str, &str, &str); 5] = [
    (
        "common",
        include_str!("../data/i18n/common/en.json"),
        include_str!("../data/i18n/common/ru.json"),
        include_str!("../data/i18n/common/zh_cn.json"),
    ),
    (
        "chat",
        include_str!("../data/i18n/chat/en.json"),
        include_str!("../data/i18n/chat/ru.json"),
        include_str!("../data/i18n/chat/zh_cn.json"),
    ),
    (
        "shell",
        include_str!("../data/i18n/shell/en.json"),
        include_str!("../data/i18n/shell/ru.json"),
        include_str!("../data/i18n/shell/zh_cn.json"),
    ),
    (
        "prefs",
        include_str!("../data/i18n/prefs/en.json"),
        include_str!("../data/i18n/prefs/ru.json"),
        include_str!("../data/i18n/prefs/zh_cn.json"),
    ),
    (
        "preview",
        include_str!("../data/i18n/preview/en.json"),
        include_str!("../data/i18n/preview/ru.json"),
        include_str!("../data/i18n/preview/zh_cn.json"),
    ),
];

fn load_catalog_map(sources: impl IntoIterator<Item = (&'static str, &'static str)>) -> HashMap<&'static str, &'static str> {
    let mut out = HashMap::new();
    for (domain, raw) in sources {
        let parsed: HashMap<String, String> = serde_json::from_str(raw)
            .unwrap_or_else(|e| panic!("invalid i18n JSON in domain `{domain}`: {e}"));
        for (k, v) in parsed {
            let k_static: &'static str = Box::leak(k.into_boxed_str());
            let v_static: &'static str = Box::leak(v.into_boxed_str());
            out.insert(k_static, v_static);
        }
    }
    out
}

fn catalogs() -> &'static Catalogs {
    CATALOGS.get_or_init(|| Catalogs {
        en: load_catalog_map(DOMAIN_SOURCES.iter().map(|(d, en, _, _)| (*d, *en))),
        ru: load_catalog_map(DOMAIN_SOURCES.iter().map(|(d, _, ru, _)| (*d, *ru))),
        zh_cn: load_catalog_map(DOMAIN_SOURCES.iter().map(|(d, _, _, zh)| (*d, *zh))),
    })
}

/// Detects the preferred language from POSIX locale environment variables.
pub fn detect_system_lang() -> Lang {
    for var in ["LC_ALL", "LC_MESSAGES", "LANGUAGE", "LANG"] {
        if let Ok(val) = std::env::var(var) {
            let trimmed = val.trim();
            if !trimmed.is_empty() && trimmed != "C" && trimmed != "POSIX" {
                return parse_locale_tag(trimmed);
            }
        }
    }
    Lang::En
}

/// Parses a POSIX/BCP-47 locale tag (or colon-separated `LANGUAGE` list) into [`Lang`].
pub fn parse_locale_tag(raw: &str) -> Lang {
    for part in raw.split(':') {
        let lower = part.trim().to_ascii_lowercase();
        if lower.is_empty() || lower == "c" || lower == "posix" {
            continue;
        }
        if lower.starts_with("ru") {
            return Lang::Ru;
        }
        if lower.starts_with("zh") {
            return Lang::ZhCn;
        }
        if lower.starts_with("en") {
            return Lang::En;
        }
    }
    Lang::En
}

/// Resolves a user [`LanguagePref`] into a concrete [`Lang`].
pub fn resolve_language(pref: LanguagePref) -> Lang {
    match pref {
        LanguagePref::System => detect_system_lang(),
        LanguagePref::En => Lang::En,
        LanguagePref::Ru => Lang::Ru,
        LanguagePref::ZhCn => Lang::ZhCn,
    }
}

/// Initializes the active UI language once at application startup and records [`startup_lang`].
pub fn init_language(pref: LanguagePref) -> Lang {
    let resolved = resolve_language(pref);
    let _ = STARTUP_LANG.set(resolved);
    ACTIVE_LANG.store(resolved as u8, Ordering::Relaxed);
    resolved
}

/// Updates the active UI language at runtime (for newly built views/dialogs/notifications).
#[allow(dead_code)]
pub fn set_language(pref: LanguagePref) -> Lang {
    let resolved = resolve_language(pref);
    ACTIVE_LANG.store(resolved as u8, Ordering::Relaxed);
    resolved
}

/// Returns the currently active UI language.
pub fn current_lang() -> Lang {
    Lang::from_u8(ACTIVE_LANG.load(Ordering::Relaxed))
}

/// Returns the language that was active when the process started.
#[allow(dead_code)]
pub fn startup_lang() -> Lang {
    *STARTUP_LANG.get().unwrap_or(&current_lang())
}

/// Internal zero-allocation lookup returning `None` if `key` is missing from both `lang` and `En`.
fn lookup(lang: Lang, key: &str) -> Option<&'static str> {
    let cats = catalogs();
    let map = match lang {
        Lang::En => &cats.en,
        Lang::Ru => &cats.ru,
        Lang::ZhCn => &cats.zh_cn,
    };
    if let Some(&val) = map.get(key) {
        return Some(val);
    }
    cats.en.get(key).copied()
}

/// Looks up a static localized string for `lang`, falling back to English and then `key`.
pub fn t_for(lang: Lang, key: &'static str) -> &'static str {
    if let Some(val) = lookup(lang, key) {
        return val;
    }
    tracing::warn!(key, ?lang, "missing i18n translation key");
    key
}

/// Looks up a static localized string for the currently active UI language.
#[allow(dead_code)]
pub fn t(key: &'static str) -> &'static str {
    t_for(current_lang(), key)
}

fn interpolate(template: &str, args: &[(&str, &str)]) -> String {
    if args.is_empty() || !template.contains('{') {
        return template.to_string();
    }
    let mut out = String::with_capacity(template.len() + 16);
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after_open = &rest[open + 1..];
        if let Some(close) = after_open.find('}') {
            let name = &after_open[..close];
            if let Some((_, val)) = args.iter().find(|(k, _)| *k == name) {
                out.push_str(val);
            } else {
                out.push('{');
                out.push_str(name);
                out.push('}');
            }
            rest = &after_open[close + 1..];
        } else {
            out.push('{');
            rest = after_open;
        }
    }
    out.push_str(rest);
    out
}

/// Looks up a localized template for `lang` and substitutes `{name}` placeholders.
pub fn tf_for(lang: Lang, key: &str, args: &[(&str, &str)]) -> String {
    let template = match lookup(lang, key) {
        Some(v) => v,
        None => {
            tracing::warn!(key, ?lang, "missing i18n template key");
            key
        }
    };
    interpolate(template, args)
}

/// Looks up a localized template for the active UI language and substitutes `{name}` placeholders.
#[allow(dead_code)]
pub fn tf(key: &str, args: &[(&str, &str)]) -> String {
    tf_for(current_lang(), key, args)
}

/// Returns the CLDR plural suffix (`"one"`, `"few"`, `"many"`, or `"other"`) for `(lang, count)`.
///
/// - English: `1` -> `"one"`, everything else -> `"other"`.
/// - Russian: `n%10==1 && n%100!=11` -> `"one"`; `2..=4 && !(12..=14)` -> `"few"`; else `"many"`.
/// - Simplified Chinese: always `"other"`.
pub const fn plural_suffix(lang: Lang, count: usize) -> &'static str {
    match lang {
        Lang::En => {
            if count == 1 {
                "one"
            } else {
                "other"
            }
        }
        Lang::Ru => {
            let m10 = count % 10;
            let m100 = count % 100;
            if m10 == 1 && m100 != 11 {
                "one"
            } else if m10 >= 2 && m10 <= 4 && !(m100 >= 12 && m100 <= 14) {
                "few"
            } else {
                "many"
            }
        }
        Lang::ZhCn => "other",
    }
}

/// Looks up a pluralized localized template (`"{key_prefix}.{suffix}"`) for `lang` and replaces `{n}`.
///
/// Falls back cleanly to `"{key_prefix}.other"` (and `"{key_prefix}.many"` for Russian) if a
/// specific plural form is omitted, so EN catalogs only need `.one`/`.other`, RU catalogs define
/// `.one`/`.few`/`.many` (or `.other`), and ZH-CN catalogs only need `.other`.
pub fn tn_for(lang: Lang, key_prefix: &str, count: usize) -> String {
    let cats = catalogs();
    let map = match lang {
        Lang::En => &cats.en,
        Lang::Ru => &cats.ru,
        Lang::ZhCn => &cats.zh_cn,
    };
    let suffix = plural_suffix(lang, count);
    let primary_key = format!("{key_prefix}.{suffix}");
    let fallback_other = format!("{key_prefix}.other");
    let count_str = count.to_string();

    if map.contains_key(primary_key.as_str()) {
        return tf_for(lang, &primary_key, &[("n", &count_str)]);
    }
    if map.contains_key(fallback_other.as_str()) {
        return tf_for(lang, &fallback_other, &[("n", &count_str)]);
    }
    // Fallback to English plural form
    let en_key = format!("{key_prefix}.{}", plural_suffix(Lang::En, count));
    if cats.en.contains_key(en_key.as_str()) {
        return tf_for(Lang::En, &en_key, &[("n", &count_str)]);
    }
    tf_for(Lang::En, &fallback_other, &[("n", &count_str)])
}

/// Looks up a pluralized localized template for the active UI language and replaces `{n}`.
#[allow(dead_code)]
pub fn tn(key_prefix: &str, count: usize) -> String {
    tn_for(current_lang(), key_prefix, count)
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use super::*;

    fn extract_placeholders(s: &str) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        let mut rest = s;
        while let Some(open) = rest.find('{') {
            let after = &rest[open + 1..];
            if let Some(close) = after.find('}') {
                let name = &after[..close];
                if !name.is_empty()
                    && name
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'_')
                {
                    out.insert(name.to_string());
                }
                rest = &after[close + 1..];
            } else {
                break;
            }
        }
        out
    }

    fn strip_plural_suffix(key: &str) -> Option<&str> {
        key.strip_suffix(".one")
            .or_else(|| key.strip_suffix(".few"))
            .or_else(|| key.strip_suffix(".many"))
            .or_else(|| key.strip_suffix(".other"))
    }

    fn has_cyrillic(s: &str) -> bool {
        s.chars().any(|c| ('\u{0400}'..='\u{04FF}').contains(&c))
    }

    fn has_cjk(s: &str) -> bool {
        s.chars().any(|c| ('\u{4E00}'..='\u{9FFF}').contains(&c))
    }

    #[test]
    fn parses_posix_and_bcp47_locale_tags() {
        assert_eq!(parse_locale_tag("ru_RU.UTF-8"), Lang::Ru);
        assert_eq!(parse_locale_tag("zh_CN.UTF-8"), Lang::ZhCn);
        assert_eq!(parse_locale_tag("zh-Hans-CN"), Lang::ZhCn);
        assert_eq!(parse_locale_tag("en_US.UTF-8"), Lang::En);
        assert_eq!(parse_locale_tag("C:ru_RU:en_US"), Lang::Ru);
        assert_eq!(parse_locale_tag("fr_FR.UTF-8"), Lang::En);
        assert_eq!(parse_locale_tag(""), Lang::En);
    }

    #[test]
    fn cldr_plural_rules_cover_en_ru_and_zh() {
        assert_eq!(plural_suffix(Lang::En, 0), "other");
        assert_eq!(plural_suffix(Lang::En, 1), "one");
        assert_eq!(plural_suffix(Lang::En, 2), "other");

        assert_eq!(plural_suffix(Lang::Ru, 0), "many");
        assert_eq!(plural_suffix(Lang::Ru, 1), "one");
        assert_eq!(plural_suffix(Lang::Ru, 2), "few");
        assert_eq!(plural_suffix(Lang::Ru, 4), "few");
        assert_eq!(plural_suffix(Lang::Ru, 5), "many");
        assert_eq!(plural_suffix(Lang::Ru, 11), "many");
        assert_eq!(plural_suffix(Lang::Ru, 12), "many");
        assert_eq!(plural_suffix(Lang::Ru, 14), "many");
        assert_eq!(plural_suffix(Lang::Ru, 21), "one");
        assert_eq!(plural_suffix(Lang::Ru, 22), "few");
        assert_eq!(plural_suffix(Lang::Ru, 25), "many");
        assert_eq!(plural_suffix(Lang::Ru, 101), "one");
        assert_eq!(plural_suffix(Lang::Ru, 111), "many");

        for n in [0, 1, 2, 5, 11, 21] {
            assert_eq!(plural_suffix(Lang::ZhCn, n), "other");
        }
    }

    #[test]
    fn all_domain_catalogs_have_strict_key_placeholder_and_script_parity() {
        let mut global_en_keys: BTreeMap<String, &'static str> = BTreeMap::new();

        for (domain, en_raw, ru_raw, zh_raw) in DOMAIN_SOURCES {
            let en: BTreeMap<String, String> = serde_json::from_str(en_raw)
                .unwrap_or_else(|e| panic!("invalid EN JSON in {domain}: {e}"));
            let ru: BTreeMap<String, String> = serde_json::from_str(ru_raw)
                .unwrap_or_else(|e| panic!("invalid RU JSON in {domain}: {e}"));
            let zh: BTreeMap<String, String> = serde_json::from_str(zh_raw)
                .unwrap_or_else(|e| panic!("invalid ZH_CN JSON in {domain}: {e}"));

            // Detect duplicate keys across domains
            for k in en.keys() {
                if let Some(prev) = global_en_keys.insert(k.clone(), domain) {
                    panic!("duplicate i18n key `{k}` in both `{prev}` and `{domain}`");
                }
            }

            // Group plural families vs plain keys so RU can have (.one/.few/.many),
            // EN (.one/.other), and ZH_CN (.other).
            let mut en_plain = BTreeSet::new();
            let mut ru_plain = BTreeSet::new();
            let mut zh_plain = BTreeSet::new();
            let mut en_plurals = BTreeSet::new();
            let mut ru_plurals = BTreeSet::new();
            let mut zh_plurals = BTreeSet::new();

            for (k, v) in &en {
                assert!(!v.trim().is_empty(), "empty EN value for `{domain}:{k}`");
                if !k.starts_with("lang.name.") {
                    assert!(
                        !has_cyrillic(v) && !has_cjk(v),
                        "unexpected non-Latin script in EN `{domain}:{k}` = {v:?}"
                    );
                }
                if let Some(prefix) = strip_plural_suffix(k) {
                    en_plurals.insert(prefix.to_string());
                } else {
                    en_plain.insert(k.clone());
                }
            }
            for (k, v) in &ru {
                assert!(!v.trim().is_empty(), "empty RU value for `{domain}:{k}`");
                if !k.starts_with("lang.name.") {
                    assert!(
                        !has_cjk(v),
                        "unexpected CJK script in RU `{domain}:{k}` = {v:?}"
                    );
                }
                if let Some(prefix) = strip_plural_suffix(k) {
                    ru_plurals.insert(prefix.to_string());
                } else {
                    ru_plain.insert(k.clone());
                }
            }
            for (k, v) in &zh {
                assert!(!v.trim().is_empty(), "empty ZH_CN value for `{domain}:{k}`");
                if !k.starts_with("lang.name.") {
                    assert!(
                        !has_cyrillic(v),
                        "unexpected Cyrillic script in ZH_CN `{domain}:{k}` = {v:?}"
                    );
                }
                if let Some(prefix) = strip_plural_suffix(k) {
                    zh_plurals.insert(prefix.to_string());
                } else {
                    zh_plain.insert(k.clone());
                }
            }

            assert_eq!(
                en_plain, ru_plain,
                "plain key mismatch between EN and RU in domain `{domain}`"
            );
            assert_eq!(
                en_plain, zh_plain,
                "plain key mismatch between EN and ZH_CN in domain `{domain}`"
            );
            assert_eq!(
                en_plurals, ru_plurals,
                "plural family mismatch between EN and RU in domain `{domain}`"
            );
            assert_eq!(
                en_plurals, zh_plurals,
                "plural family mismatch between EN and ZH_CN in domain `{domain}`"
            );

            // Verify every plural family has required forms per language
            for prefix in &en_plurals {
                assert!(
                    en.contains_key(&format!("{prefix}.one"))
                        && en.contains_key(&format!("{prefix}.other")),
                    "EN plural `{domain}:{prefix}` must define `.one` and `.other`"
                );
                assert!(
                    ru.contains_key(&format!("{prefix}.one"))
                        && ru.contains_key(&format!("{prefix}.few"))
                        && ru.contains_key(&format!("{prefix}.many")),
                    "RU plural `{domain}:{prefix}` must define `.one`, `.few`, and `.many`"
                );
                assert!(
                    zh.contains_key(&format!("{prefix}.other")),
                    "ZH_CN plural `{domain}:{prefix}` must define `.other`"
                );
            }

            // Placeholder parity for every plain key
            for k in &en_plain {
                let p_en = extract_placeholders(&en[k]);
                let p_ru = extract_placeholders(&ru[k]);
                let p_zh = extract_placeholders(&zh[k]);
                assert_eq!(
                    p_en, p_ru,
                    "placeholder mismatch EN vs RU for `{domain}:{k}`: en={:?} ru={:?}",
                    en[k], ru[k]
                );
                assert_eq!(
                    p_en, p_zh,
                    "placeholder mismatch EN vs ZH_CN for `{domain}:{k}`: en={:?} zh={:?}",
                    en[k], zh[k]
                );
            }

            // Placeholder parity for every plural family (all forms must expose the same vars)
            for prefix in &en_plurals {
                let en_other = &en[&format!("{prefix}.other")];
                let expected = extract_placeholders(en_other);
                for (lang_code, map, suffixes) in [
                    ("en", &en, &["one", "other"][..]),
                    ("ru", &ru, &["one", "few", "many"][..]),
                    ("zh_cn", &zh, &["other"][..]),
                ] {
                    for sfx in suffixes {
                        let full = format!("{prefix}.{sfx}");
                        let got = extract_placeholders(&map[&full]);
                        assert_eq!(
                            got, expected,
                            "plural placeholder mismatch in `{domain}:{full}` ({lang_code}): got={got:?} expected={expected:?}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn all_referenced_i18n_keys_in_source_exist_in_catalogs() {
        use std::fs;
        use std::path::{Path, PathBuf};

        fn collect_rs(dir: &Path, out: &mut Vec<PathBuf>) {
            let Ok(rd) = fs::read_dir(dir) else { return };
            for ent in rd.flatten() {
                let p = ent.path();
                if p.is_dir() {
                    collect_rs(&p, out);
                } else if p.extension().and_then(|e| e.to_str()) == Some("rs") {
                    out.push(p);
                }
            }
        }

        fn extract_first_string_arg(s: &str) -> Option<&str> {
            let trimmed = s.trim_start();
            let rest = trimmed.strip_prefix('"')?;
            let bytes = rest.as_bytes();
            let mut i = 0;
            while i < bytes.len() {
                if bytes[i] == b'\\' {
                    i += 2;
                    continue;
                }
                if bytes[i] == b'"' {
                    return Some(&rest[..i]);
                }
                i += 1;
            }
            None
        }

        let cats = catalogs();
        let src_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = Vec::new();
        collect_rs(&src_dir, &mut files);

        let mut missing = Vec::new();
        let patterns: [(&str, bool); 6] = [
            ("i18n::t(", false),
            ("i18n::tf(", false),
            ("i18n::tn(", true),
            ("crate::i18n::t(", false),
            ("crate::i18n::tf(", false),
            ("crate::i18n::tn(", true),
        ];

        for file in files {
            if file.file_name().and_then(|n| n.to_str()) == Some("i18n.rs") {
                continue;
            }
            let text = fs::read_to_string(&file).expect("read source");
            for (pat, is_plural) in patterns {
                let mut offset = 0;
                while let Some(pos) = text[offset..].find(pat) {
                    let after = &text[offset + pos + pat.len()..];
                    if let Some(key) = extract_first_string_arg(after) {
                        let exists = if is_plural {
                            cats.en.contains_key(format!("{key}.other").as_str())
                        } else {
                            cats.en.contains_key(key)
                        };
                        if !exists {
                            missing.push(format!("{}: `{key}` (via `{pat}`)", file.display()));
                        }
                    }
                    offset += pos + pat.len();
                }
            }
        }

        assert!(
            missing.is_empty(),
            "Found references to missing i18n keys:\n{}",
            missing.join("\n")
        );
    }
}
