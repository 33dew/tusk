use std::collections::{BTreeMap, HashMap};

use gpui::{App, Global, KeyBinding, Keystroke};

use crate::settings::Settings;

#[derive(Default)]
struct Applied(Option<BTreeMap<String, String>>);

impl Global for Applied {}

pub fn apply(cx: &mut App) {
    let overrides = cx.try_global::<Settings>().map(|s| s.keymap.clone()).unwrap_or_default();
    if cx.try_global::<Applied>().and_then(|a| a.0.as_ref()) == Some(&overrides) {
        return;
    }
    let defaults = crate::actions::default_bindings();
    let mut contexts: HashMap<String, Option<std::rc::Rc<gpui::KeyBindingContextPredicate>>> = HashMap::new();
    for b in &defaults {
        contexts.entry(b.action().name().to_string()).or_insert_with(|| b.predicate());
    }
    let mut bindings: Vec<KeyBinding> = defaults.into_iter().filter(|b| !overrides.contains_key(b.action().name())).collect();
    for (name, keys) in &overrides {
        if keys.trim().is_empty() {
            continue;
        }
        let Ok(action) = cx.build_action(name, None) else { continue };
        let ctx = contexts.get(name).cloned().flatten();
        if let Ok(b) = KeyBinding::load(keys, action, ctx, false, None, cx) {
            bindings.push(b);
        }
    }
    cx.clear_key_bindings();
    cx.bind_keys(bindings);
    cx.set_global(Applied(Some(overrides)));
}

pub fn keystroke_string(k: &Keystroke) -> Option<String> {
    if matches!(k.key.as_str(), "shift" | "control" | "alt" | "platform" | "function" | "") {
        return None;
    }
    let mut s = String::new();
    if k.modifiers.control {
        s.push_str("ctrl-");
    }
    if k.modifiers.alt {
        s.push_str("alt-");
    }
    if k.modifiers.shift {
        s.push_str("shift-");
    }
    if k.modifiers.platform {
        s.push_str("cmd-");
    }
    if k.modifiers.function && !k.key.starts_with('f') {
        s.push_str("fn-");
    }
    s.push_str(&k.key);
    Some(s)
}

pub fn display(keys: &str) -> String {
    keys.split_whitespace()
        .map(|stroke| {
            let mut out = String::new();
            let (mods, key): (Vec<&str>, String) = if stroke == "-" {
                (Vec::new(), "-".into())
            } else if let Some(m) = stroke.strip_suffix("--") {
                (m.split('-').collect(), "-".into())
            } else {
                let mut parts: Vec<&str> = stroke.split('-').collect();
                let k = parts.pop().unwrap_or_default().to_string();
                (parts, k)
            };
            for m in ["ctrl", "alt", "shift", "cmd"] {
                if mods.iter().any(|x| *x == m || (m == "cmd" && *x == "secondary") || (m == "ctrl" && *x == "control")) {
                    out.push_str(match m {
                        "ctrl" => "⌃",
                        "alt" => "⌥",
                        "shift" => "⇧",
                        _ => "⌘",
                    });
                }
            }
            let k = match key.as_str() {
                "enter" => "↵".to_string(),
                "escape" => "⎋".to_string(),
                "backspace" => "⌫".to_string(),
                "delete" => "⌦".to_string(),
                "tab" => "⇥".to_string(),
                "space" => "Space".to_string(),
                "up" => "↑".to_string(),
                "down" => "↓".to_string(),
                "left" => "←".to_string(),
                "right" => "→".to_string(),
                "pageup" => "PgUp".to_string(),
                "pagedown" => "PgDn".to_string(),
                "home" => "Home".to_string(),
                "end" => "End".to_string(),
                k if k.len() > 1 && k.starts_with('f') && k[1..].chars().all(|c| c.is_ascii_digit()) => k.to_uppercase(),
                k => k.to_uppercase(),
            };
            out.push_str(&k);
            out
        })
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn label_for(action_name: &str, default: &str, cx: &App) -> String {
    match cx.try_global::<Settings>().and_then(|s| s.keymap.get(action_name)) {
        Some(k) => display(k),
        None => default.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn displays_keystrokes() {
        assert_eq!(display("cmd-shift-a"), "⇧⌘A");
        assert_eq!(display("alt-f7"), "⌥F7");
        assert_eq!(display("cmd--"), "⌘-");
        assert_eq!(display("ctrl-alt-tab"), "⌃⌥⇥");
        assert_eq!(display("cmd-k cmd-s"), "⌘K ⌘S");
    }

    #[test]
    fn builds_keystroke_strings() {
        let k = Keystroke::parse("cmd-shift-p").unwrap();
        assert_eq!(keystroke_string(&k).as_deref(), Some("shift-cmd-p"));
        assert_eq!(keystroke_string(&Keystroke::parse("shift").unwrap()), None);
    }
}
