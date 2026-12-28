//! Persisted palette values, presets and migration rules.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Palette {
    pub background: u32,
    pub surface: u32,
    pub text: u32,
    pub muted: u32,
    pub border: u32,
    pub divider: u32,
    pub hover: u32,
    pub pressed: u32,
    pub accent: u32,
    pub on_accent: u32,
    pub code_background: u32,
    pub terminal_background: u32,
    pub selection: u32,
    pub danger: u32,
}

impl Default for Palette {
    fn default() -> Self {
        Self::light()
    }
}

impl Palette {
    /// Previous built-in light palette, kept for one-time migration of unmodified settings.
    pub const LEGACY_LIGHT: Self = Self {
        background: 0xf7f6f5,
        surface: 0xffffff,
        text: 0x37352f,
        muted: 0x787774,
        border: 0xe8e7e3,
        divider: 0xe8e7e3,
        hover: 0xefefed,
        pressed: 0xe4e3df,
        accent: 0x52769a,
        on_accent: 0xffffff,
        code_background: 0xf5f5f5,
        terminal_background: 0x24273a,
        selection: 0xe8e7e4,
        danger: 0xd4373f,
    };

    /// Previous built-in dark palette (warm charcoal), kept for one-time migration.
    pub const LEGACY_DARK: Self = Self {
        background: 0x141413,
        surface: 0x20201e,
        text: 0xfaf9f5,
        muted: 0xb0aea5,
        border: 0x3d3c38,
        divider: 0x3d3c38,
        hover: 0x2d2c29,
        pressed: 0x383732,
        accent: 0xd97757,
        on_accent: 0x141413,
        code_background: 0x191918,
        terminal_background: 0x24273a,
        selection: 0x44352e,
        danger: 0xf08c86,
    };

    /// Claude Classic Light: crisp paper white, whisper-light neutral chrome and terracotta accent.
    pub const fn light() -> Self {
        Self {
            background: 0xfafafa,
            surface: 0xffffff,
            text: 0x161616,
            muted: 0x70696b,
            border: 0xe9e9e9,
            divider: 0xe9e9e9,
            hover: 0xf2f2f1,
            pressed: 0xe6e6e5,
            accent: 0xd97757,
            on_accent: 0xffffff,
            code_background: 0xf7f7f7,
            terminal_background: 0x24273a,
            selection: 0xebebea,
            danger: 0xd4373f,
        }
    }

    /// Obsidian Blue-Dark: unified blue-black chrome, subtle elevated paper, cool-white ink and cobalt accent.
    pub const fn dark() -> Self {
        Self {
            background: 0x13161d,
            surface: 0x161922,
            text: 0xf4f9ff,
            muted: 0x88929f,
            border: 0x23262e,
            divider: 0x23262e,
            hover: 0x22252d,
            pressed: 0x2c313d,
            accent: 0x4d6bfe,
            on_accent: 0xf2f7ff,
            code_background: 0x1b1e26,
            terminal_background: 0x24273a,
            selection: 0x262b36,
            danger: 0xef8585,
        }
    }

    pub fn get(self, role: ColorRole) -> u32 {
        *self.field(role)
    }

    pub fn set(&mut self, role: ColorRole, color: u32) {
        *self.field_mut(role) = color;
    }

    fn field(&self, role: ColorRole) -> &u32 {
        match role {
            ColorRole::Background => &self.background,
            ColorRole::Surface => &self.surface,
            ColorRole::Text => &self.text,
            ColorRole::Muted => &self.muted,
            ColorRole::Border => &self.border,
            ColorRole::Divider => &self.divider,
            ColorRole::Hover => &self.hover,
            ColorRole::Pressed => &self.pressed,
            ColorRole::Accent => &self.accent,
            ColorRole::OnAccent => &self.on_accent,
            ColorRole::Code => &self.code_background,
            ColorRole::Terminal => &self.terminal_background,
            ColorRole::Selection => &self.selection,
            ColorRole::Danger => &self.danger,
        }
    }

    fn field_mut(&mut self, role: ColorRole) -> &mut u32 {
        match role {
            ColorRole::Background => &mut self.background,
            ColorRole::Surface => &mut self.surface,
            ColorRole::Text => &mut self.text,
            ColorRole::Muted => &mut self.muted,
            ColorRole::Border => &mut self.border,
            ColorRole::Divider => &mut self.divider,
            ColorRole::Hover => &mut self.hover,
            ColorRole::Pressed => &mut self.pressed,
            ColorRole::Accent => &mut self.accent,
            ColorRole::OnAccent => &mut self.on_accent,
            ColorRole::Code => &mut self.code_background,
            ColorRole::Terminal => &mut self.terminal_background,
            ColorRole::Selection => &mut self.selection,
            ColorRole::Danger => &mut self.danger,
        }
    }
}

#[derive(Clone, Copy)]
pub enum ColorRole {
    Background,
    Surface,
    Text,
    Muted,
    Border,
    Divider,
    Hover,
    Pressed,
    Accent,
    OnAccent,
    Code,
    Terminal,
    Selection,
    Danger,
}

impl ColorRole {
    pub const ALL: [(Self, crate::i18n::BiText); 14] = [
        (Self::Background, crate::i18n::preferences::COLOR_BACKGROUND),
        (Self::Surface, crate::i18n::preferences::COLOR_SURFACE),
        (Self::Text, crate::i18n::preferences::COLOR_TEXT),
        (Self::Muted, crate::i18n::preferences::COLOR_MUTED),
        (Self::Border, crate::i18n::preferences::COLOR_BORDER),
        (Self::Divider, crate::i18n::preferences::COLOR_DIVIDER),
        (Self::Hover, crate::i18n::preferences::COLOR_HOVER),
        (Self::Pressed, crate::i18n::preferences::COLOR_PRESSED),
        (Self::Accent, crate::i18n::preferences::COLOR_ACCENT),
        (Self::OnAccent, crate::i18n::preferences::COLOR_ON_ACCENT),
        (Self::Code, crate::i18n::preferences::COLOR_CODE),
        (Self::Terminal, crate::i18n::preferences::COLOR_TERMINAL),
        (Self::Selection, crate::i18n::preferences::COLOR_SELECTION),
        (Self::Danger, crate::i18n::preferences::COLOR_DANGER),
    ];
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ThemeSettings {
    pub active: String,
    pub palette: Palette,
    pub saved: BTreeMap<String, Palette>,
}

impl Default for ThemeSettings {
    fn default() -> Self {
        Self {
            active: "浅色".into(),
            palette: Palette::light(),
            saved: BTreeMap::new(),
        }
    }
}

impl ThemeSettings {
    pub fn select(&mut self, name: &str) {
        // Saved colors may override a preset; built-in palettes remain the
        // authoritative defaults restored by the appearance reset action.
        let palette = self.saved.get(name).copied().or_else(|| match name {
            "浅色" => Some(Palette::light()),
            "深色" => Some(Palette::dark()),
            _ => None,
        });
        if let Some(palette) = palette {
            self.palette = palette;
            self.active = name.to_owned();
        }
    }

    pub fn save(&mut self, name: &str) -> Result<(), &'static str> {
        let name = name.trim();
        if name.is_empty() {
            return Err(crate::i18n::preferences::ERR_THEME_NAME_EMPTY.get());
        }
        if name == "自定义（未保存）" {
            return Err(crate::i18n::preferences::ERR_THEME_NAME_RESERVED.get());
        }
        self.saved.insert(name.to_owned(), self.palette);
        self.active = name.to_owned();
        Ok(())
    }

    /// Discard preset overrides while retaining separately named user themes.
    pub fn restore_presets(&mut self) {
        self.saved.remove("浅色");
        self.saved.remove("深色");
        self.select("浅色");
    }

    /// Upgrade unmodified legacy built-in palettes to the current Light / Dark defaults
    /// while leaving any user-saved overrides or custom edits untouched.
    pub fn migrate_builtin_defaults(&mut self) {
        if self.active == "浅色"
            && !self.saved.contains_key("浅色")
            && self.palette == Palette::LEGACY_LIGHT
        {
            self.palette = Palette::light();
        } else if self.active == "深色"
            && !self.saved.contains_key("深色")
            && self.palette == Palette::LEGACY_DARK
        {
            self.palette = Palette::dark();
        }
    }
}
