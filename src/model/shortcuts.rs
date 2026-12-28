use super::AppSettings;
use crate::i18n::{BiText, preferences as pref_i18n};

#[derive(Clone, Copy, Debug)]
pub struct ShortcutDef {
    pub id: &'static str,
    pub category: BiText,
    pub label: BiText,
    pub default_key: &'static str,
}

pub const SHORTCUT_DEFS: &[ShortcutDef] = &[
    ShortcutDef {
        id: "save",
        category: pref_i18n::CAT_WORKSPACE,
        label: pref_i18n::SC_SAVE,
        default_key: "ctrl-s",
    },
    ShortcutDef {
        id: "save_all",
        category: pref_i18n::CAT_WORKSPACE,
        label: pref_i18n::SC_SAVE_ALL,
        default_key: "ctrl-alt-s",
    },
    ShortcutDef {
        id: "open_project",
        category: pref_i18n::CAT_WORKSPACE,
        label: pref_i18n::SC_OPEN_PROJECT,
        default_key: "ctrl-o",
    },
    ShortcutDef {
        id: "open_file",
        category: pref_i18n::CAT_WORKSPACE,
        label: pref_i18n::SC_OPEN_FILE,
        default_key: "ctrl-shift-o",
    },
    ShortcutDef {
        id: "compile",
        category: pref_i18n::CAT_WORKSPACE,
        label: pref_i18n::SC_COMPILE,
        default_key: "ctrl-enter",
    },
    ShortcutDef {
        id: "synctex_forward",
        category: pref_i18n::CAT_WORKSPACE,
        label: pref_i18n::SC_SYNCTEX_FORWARD,
        default_key: "ctrl-shift-j",
    },
    ShortcutDef {
        id: "latex_find_refs",
        category: pref_i18n::CAT_WORKSPACE,
        label: pref_i18n::SC_LATEX_FIND_REFS,
        default_key: "shift-f12",
    },
    ShortcutDef {
        id: "latex_rename",
        category: pref_i18n::CAT_WORKSPACE,
        label: pref_i18n::SC_LATEX_RENAME,
        default_key: "f2",
    },
    ShortcutDef {
        id: "latex_inline_math",
        category: pref_i18n::CAT_WORKSPACE,
        label: pref_i18n::SC_LATEX_INLINE_MATH,
        default_key: "ctrl-shift-m",
    },
    ShortcutDef {
        id: "toggle_sidebar",
        category: pref_i18n::CAT_WORKSPACE,
        label: pref_i18n::SC_TOGGLE_SIDEBAR,
        default_key: "ctrl-\\",
    },
    ShortcutDef {
        id: "find_file",
        category: pref_i18n::CAT_WORKSPACE,
        label: pref_i18n::SC_FIND_FILE,
        default_key: "ctrl-p",
    },
    ShortcutDef {
        id: "toggle_ai",
        category: pref_i18n::CAT_WORKSPACE,
        label: pref_i18n::SC_TOGGLE_AI,
        default_key: "ctrl-shift-a",
    },
    ShortcutDef {
        id: "ask_ai",
        category: pref_i18n::CAT_WORKSPACE,
        label: pref_i18n::SC_ASK_AI,
        default_key: "ctrl-shift-l",
    },
    ShortcutDef {
        id: "toggle_terminal",
        category: pref_i18n::CAT_WORKSPACE,
        label: pref_i18n::SC_TOGGLE_TERMINAL,
        default_key: "ctrl-`",
    },
    ShortcutDef {
        id: "toggle_zen",
        category: pref_i18n::CAT_WORKSPACE,
        label: pref_i18n::SC_TOGGLE_ZEN,
        default_key: "f11",
    },
    ShortcutDef {
        id: "close_tab",
        category: pref_i18n::CAT_WORKSPACE,
        label: pref_i18n::SC_CLOSE_TAB,
        default_key: "ctrl-w",
    },
    ShortcutDef {
        id: "toggle_source",
        category: pref_i18n::CAT_MARKDOWN,
        label: pref_i18n::SC_TOGGLE_SOURCE,
        default_key: "ctrl-/",
    },
    ShortcutDef {
        id: "md_bold",
        category: pref_i18n::CAT_MARKDOWN,
        label: pref_i18n::SC_MD_BOLD,
        default_key: "ctrl-b",
    },
    ShortcutDef {
        id: "md_italic",
        category: pref_i18n::CAT_MARKDOWN,
        label: pref_i18n::SC_MD_ITALIC,
        default_key: "ctrl-i",
    },
    ShortcutDef {
        id: "md_underline",
        category: pref_i18n::CAT_MARKDOWN,
        label: pref_i18n::SC_MD_UNDERLINE,
        default_key: "ctrl-u",
    },
    ShortcutDef {
        id: "md_strikethrough",
        category: pref_i18n::CAT_MARKDOWN,
        label: pref_i18n::SC_MD_STRIKETHROUGH,
        default_key: "ctrl-shift-s",
    },
    ShortcutDef {
        id: "md_code",
        category: pref_i18n::CAT_MARKDOWN,
        label: pref_i18n::SC_MD_CODE,
        default_key: "ctrl-e",
    },
    ShortcutDef {
        id: "md_highlight",
        category: pref_i18n::CAT_MARKDOWN,
        label: pref_i18n::SC_MD_HIGHLIGHT,
        default_key: "ctrl-shift-h",
    },
    ShortcutDef {
        id: "md_link",
        category: pref_i18n::CAT_MARKDOWN,
        label: pref_i18n::SC_MD_LINK,
        default_key: "ctrl-k",
    },
    ShortcutDef {
        id: "md_find",
        category: pref_i18n::CAT_MARKDOWN,
        label: pref_i18n::SC_MD_FIND,
        default_key: "ctrl-f",
    },
];

impl AppSettings {
    pub fn key_for(&self, id: &str) -> String {
        if let Some(custom) = self.keybindings.get(id).filter(|k| !k.trim().is_empty()) {
            return custom.clone();
        }
        SHORTCUT_DEFS
            .iter()
            .find(|def| def.id == id)
            .map(|def| def.default_key.to_owned())
            .unwrap_or_default()
    }

    pub fn format_key_badge(raw: &str) -> String {
        raw.split('-')
            .filter(|part| !part.is_empty())
            .map(|part| match part.to_ascii_lowercase().as_str() {
                "ctrl" | "control" => "Ctrl".to_owned(),
                "alt" => "Alt".to_owned(),
                "shift" => "Shift".to_owned(),
                "cmd" | "super" | "win" => "Win".to_owned(),
                "enter" => "Enter".to_owned(),
                "escape" | "esc" => "Esc".to_owned(),
                "backspace" => "Backspace".to_owned(),
                "delete" => "Del".to_owned(),
                "space" => "Space".to_owned(),
                "\\" => "\\".to_owned(),
                "/" => "/".to_owned(),
                other => other.to_ascii_uppercase(),
            })
            .collect::<Vec<_>>()
            .join(" + ")
    }
}
