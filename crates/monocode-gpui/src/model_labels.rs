//! Display-only model names. Never use a label to launch a provider or save a choice.
use gpui::SharedString;
use monocode_core::{catalog, provider::Kind};

use std::{cell::RefCell, collections::HashMap};

#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub(crate) struct Aliases {
    pub models: HashMap<String, HashMap<String, String>>,
    pub servers: HashMap<String, String>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Target {
    Model(Kind, String),
    Server(String),
}

impl Target {
    pub fn id(&self) -> &str {
        match self {
            Self::Model(_, id) | Self::Server(id) => id,
        }
    }
    pub fn get<'a>(&self, aliases: &'a Aliases) -> Option<&'a str> {
        match self {
            Self::Model(kind, id) => aliases.models.get(kind.id())?.get(id),
            Self::Server(id) => aliases.servers.get(id),
        }
        .map(String::as_str)
        .filter(|name| !name.trim().is_empty() && safe_detail(name))
    }

    pub fn set(&self, aliases: &mut Aliases, value: &str) {
        let value = value.trim();
        if !safe_detail(self.id()) || !safe_detail(value) {
            return;
        }
        let names = match self {
            Self::Model(kind, _) => aliases.models.entry(kind.id().into()).or_default(),
            Self::Server(_) => &mut aliases.servers,
        };
        if value.is_empty() {
            names.remove(self.id());
            aliases.models.retain(|_, names| !names.is_empty());
        } else {
            names.insert(self.id().into(), value.chars().take(48).collect());
        }
    }
}

// As with the theme, synchronous render helpers without an App borrow read
// a UI-thread snapshot. Workspace preferences remain the source of truth.
thread_local! {
    static ACTIVE: RefCell<Aliases> = RefCell::default();
}

pub(crate) fn install(aliases: &Aliases) -> bool {
    ACTIVE.with_borrow_mut(|active| {
        if active == aliases {
            return false;
        }
        active.clone_from(aliases);
        true
    })
}

fn custom(kind: Kind, id: &str) -> Option<SharedString> {
    ACTIVE.with_borrow(|a| {
        a.models
            .get(kind.id())?
            .get(id)
            .filter(|s| !s.is_empty() && safe_detail(s) && safe_detail(id))
            .map(|s| SharedString::from(s.clone()))
    })
}

/// Friendly names used before a provider's live catalog arrives.
const CLAUDE_MODELS: &[(&str, &str)] = &[
    ("claude-sonnet-5", "Claude Sonnet 5"),
    ("claude-opus-5", "Claude Opus 5"),
    ("claude-opus-5-5", "Claude Opus 5.5"),
    ("claude-fable-5", "Claude Fable 5"),
    ("claude-opus-4-6", "Opus 4.6"),
    ("claude-sonnet-4-6", "Sonnet 4.6"),
    ("claude-haiku-4-5", "Haiku 4.5"),
    ("claude-opus-4-5", "Opus 4.5"),
];

fn contains_account_id(value: &str) -> bool {
    value.match_indices("account-").any(|(offset, _)| {
        let tail = &value[offset + "account-".len()..];
        let end = tail
            .find(|c: char| !c.is_ascii_hexdigit() && c != '-')
            .unwrap_or(tail.len());
        let token = tail[..end].trim_end_matches('-');
        let canonical = token.len() == 36
            && token.bytes().enumerate().all(|(i, b)| {
                if [8, 13, 18, 23].contains(&i) {
                    b == b'-'
                } else {
                    b.is_ascii_hexdigit()
                }
            });
        (token.len() == 32 && token.bytes().all(|b| b.is_ascii_hexdigit())) || canonical
    })
}

/// A model's name from a cached catalog, else its friendly fallback.
pub(crate) fn cached_model_name(kind: Kind, id: Option<&str>) -> SharedString {
    id.and_then(|id| catalog::cached_name(kind, id).map(|name| model_display_name(kind, id, &name)))
        .unwrap_or_else(|| model_name(kind, id))
}
pub(crate) fn safe_detail(value: &str) -> bool {
    !contains_account_id(value)
        && !value.contains("://")
        && !value.contains('@')
        && !value.contains('?')
        && !value.chars().any(char::is_control)
}

fn parts(kind: Kind, id: &str) -> (Option<&str>, &str) {
    if kind.is_pi()
        && let Some((provider, model)) = id.split_once('/')
    {
        return (Some(provider), model);
    }
    (None, id)
}

/// Keep a short machine name for tailnet servers, including any duplicate suffix.
pub(crate) fn source(kind: Kind, id: &str) -> Option<String> {
    if !safe_detail(id) {
        return None;
    }
    let key = parts(kind, id).0?;
    let provider = key.strip_prefix("local-")?;
    if let Some(alias) = ACTIVE.with_borrow(|a| {
        a.servers
            .get(key)
            .filter(|s| !s.is_empty() && safe_detail(s))
            .cloned()
    }) {
        return Some(alias);
    }
    if let Some((host, tail)) = provider.rsplit_once("-tail")
        && let Some((network, suffix)) = tail.split_once("-ts-net")
        && network.chars().all(|c| c.is_ascii_alphanumeric())
    {
        return Some(format!("{host}{suffix}"));
    }
    Some(provider.to_owned())
}

pub(crate) fn model_name(kind: Kind, model: Option<&str>) -> SharedString {
    let Some(id) = model.filter(|id| !id.is_empty() && safe_detail(id)) else {
        return kind.label().into();
    };
    if let Some(alias) = custom(kind, id) {
        return alias;
    }
    let (provider, raw) = parts(kind, id);
    let local = provider.is_some_and(|p| p.starts_with("local-"));
    let raw = if local {
        raw.strip_suffix(":latest").unwrap_or(raw)
    } else {
        raw
    };
    if let Some((_, label)) = CLAUDE_MODELS.iter().find(|(key, _)| *key == raw) {
        return (*label).into();
    }
    match raw {
        "sonnet" => "Sonnet".into(),
        "opus" => "Opus".into(),
        "haiku" => "Haiku".into(),
        _ => friendly(raw)
            .unwrap_or_else(|| if local { raw } else { id }.to_owned())
            .into(),
    }
}

fn friendly(raw: &str) -> Option<String> {
    let lower = raw.to_ascii_lowercase();
    let (family, rest) = if let Some(rest) = lower.strip_prefix("gpt-") {
        if !rest.starts_with(|c: char| c.is_ascii_digit()) {
            return Some(format!("GPT-{}", &raw[4..]));
        }
        ("GPT-", &raw[4..])
    } else if let Some(rest) = lower.strip_prefix("claude-") {
        let mut fields = rest.split('-');
        let family = match fields.next()? {
            "sonnet" => "Sonnet",
            "haiku" => "Haiku",
            "opus" => "Opus",
            _ => return None,
        };
        let (major, minor) = (fields.next()?, fields.next()?);
        if fields.next().is_some() || major.parse::<u8>().is_err() || minor.parse::<u8>().is_err() {
            return None;
        }
        return Some(format!("{family} {major}.{minor}"));
    } else {
        let (prefix, label) = [
            ("deepseek-", "DeepSeek"),
            ("qwen", "Qwen"),
            ("gemma", "Gemma"),
            ("gemini-", "Gemini"),
            ("nomic-", "Nomic"),
        ]
        .into_iter()
        .find(|(prefix, _)| lower.starts_with(prefix))?;
        let rest = raw[prefix.len()..].trim_start_matches('-');
        if matches!(prefix, "qwen" | "gemma") && !rest.starts_with(|c: char| c.is_ascii_digit()) {
            return None;
        }
        (label, rest)
    };
    let mut name = family.to_owned();
    for word in rest.split(['-', ':']).filter(|w| !w.is_empty()) {
        if !name.ends_with('-') {
            name.push(' ');
        }
        if word.chars().any(|c| c.is_ascii_digit()) {
            name.push_str(&word.to_ascii_uppercase());
        } else {
            let mut chars = word.chars();
            name.push(chars.next()?.to_ascii_uppercase());
            name.push_str(chars.as_str());
        }
    }
    Some(name)
}

pub(crate) fn model_display_name(kind: Kind, id: &str, name: &str) -> SharedString {
    let (provider, raw) = parts(kind, id);
    if let Some(alias) = custom(kind, id) {
        return alias;
    }
    let name = name.trim();
    // The local extension supplies "<model id> (<endpoint label>)".
    let generated = provider.is_some_and(|p| p.starts_with("local-"))
        && name
            .strip_prefix(raw)
            .is_some_and(|suffix| suffix.starts_with(" (") && suffix.ends_with(')'));
    if generated || name.is_empty() || !safe_detail(name) || name == raw || name == id {
        model_name(kind, Some(id))
    } else if !name.contains(' ') && name.eq_ignore_ascii_case(raw) {
        friendly(raw).unwrap_or_else(|| name.to_owned()).into()
    } else {
        name.to_owned().into()
    }
}

/// Menus with a single text slot still need to distinguish local servers.
pub(crate) fn menu_label(kind: Kind, model: &catalog::Model) -> SharedString {
    let label = model_display_name(kind, &model.id, &model.name);
    match source(kind, &model.id) {
        Some(server) => format!("{label} · {server}").into(),
        None => label,
    }
}

/// Older turns saved the extension's generated label, without the provider ID.
pub(crate) fn saved_turn_label(label: &str) -> Option<String> {
    let (raw, host) = label.rsplit_once(" (")?;
    let host = host.strip_suffix(')')?;
    if !host.ends_with(".ts.net") || raw.contains(' ') || !safe_detail(raw) {
        return None;
    }
    let raw = raw.strip_suffix(":latest").unwrap_or(raw);
    Some(friendly(raw).unwrap_or_else(|| raw.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alias_round_trip_preserves_identity_and_reset_restores_generated_names() {
        let id = "local-office-tail123-ts-net/qwen3:14b";
        let target = Target::Model(Kind::Omp, id.into());
        let server = Target::Server("local-office-tail123-ts-net".into());
        let mut prefs: crate::settings::Preferences = serde_json::from_str("{}").unwrap();
        target.set(&mut prefs.aliases, "  Worker  ");
        server.set(&mut prefs.aliases, "Desktop");
        let mut loaded: crate::settings::Preferences =
            serde_json::from_str(&serde_json::to_string(&prefs).unwrap()).unwrap();
        install(&loaded.aliases);
        assert_eq!(model_display_name(Kind::Omp, id, "Qwen").as_ref(), "Worker");
        assert_eq!(model_name(Kind::Pi, Some(id)).as_ref(), "Qwen 3 14B");
        assert_eq!(source(Kind::Pi, id).as_deref(), Some("Desktop"));
        assert_eq!(source(Kind::Omp, id).as_deref(), Some("Desktop"));
        assert_eq!(
            model_name(Kind::Omp, Some("local-other/qwen3:14b")).as_ref(),
            "Qwen 3 14B"
        );
        target.set(&mut loaded.aliases, "");
        server.set(&mut loaded.aliases, "");
        assert_eq!(loaded.aliases, Aliases::default());
        install(&loaded.aliases);
        assert_eq!(model_name(Kind::Omp, Some(id)).as_ref(), "Qwen 3 14B");
        assert_eq!(source(Kind::Omp, id).as_deref(), Some("office"));
    }

    #[test]
    fn local_models_have_the_same_label_before_and_after_discovery() {
        for (raw, label) in [
            ("qwen3.8-27b-architect:latest", "Qwen 3.8 27B Architect"),
            ("qwen3-14b-worker:latest", "Qwen 3 14B Worker"),
            ("qwen4:35b-a3b", "Qwen 4 35B A3B"),
            ("deepseek-r1:14b", "DeepSeek R1 14B"),
            ("gemma3:12b", "Gemma 3 12B"),
            ("nomic-embed-text:latest", "Nomic Embed Text"),
            ("qwen3:8b-q4_K_M", "Qwen 3 8B Q4_K_M"),
            ("custom-model:v2", "custom-model:v2"),
        ] {
            let id = format!("local-gpu-box-tail123-ts-net/{raw}");
            let name = format!("{raw} (gpu-box.tail123.ts.net)");
            assert_eq!(saved_turn_label(&name).as_deref(), Some(label));
            for kind in [Kind::Pi, Kind::Omp] {
                assert_eq!(model_name(kind, Some(&id)).as_ref(), label);
                assert_eq!(model_display_name(kind, &id, &name).as_ref(), label);
                assert_eq!(source(kind, &id).as_deref(), Some("gpu-box"));
            }
        }
    }

    #[test]
    fn known_families_keep_versions_and_readable_custom_labels_win() {
        for (id, expected) in [
            ("gemini-4-hydrogen-sonar", "Gemini 4 Hydrogen Sonar"),
            ("claude-sonnet-5-5", "Sonnet 5.5"),
            ("gpt-6.3-astra", "GPT-6.3 Astra"),
            ("owner/unknown-model:fp16", "owner/unknown-model:fp16"),
        ] {
            assert_eq!(model_name(Kind::OpenCode, Some(id)).as_ref(), expected);
        }
        assert_eq!(
            model_display_name(Kind::Omp, "local-gpu/qwen3:14b", "My worker").as_ref(),
            "My worker"
        );
        assert!(source(Kind::Omp, "local-https://user:pass@host/model").is_none());
    }
}
