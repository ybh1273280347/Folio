//! In-app Chinese/English selection translation popover with Google & Baidu providers.
mod popover;
mod provider;

pub(crate) use popover::TranslatePopover;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TranslateDictEntry {
    pub pos: String,
    pub terms: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct TranslateResult {
    pub provider: &'static str,
    pub translated: String,
    pub detected_lang: String,
    pub dict: Vec<TranslateDictEntry>,
}

fn default_target_lang(text: &str) -> &'static str {
    let mut cjk = 0usize;
    let mut non_cjk = 0usize;
    for ch in text.chars() {
        if ('\u{4E00}'..='\u{9FFF}').contains(&ch)
            || ('\u{3400}'..='\u{4DBF}').contains(&ch)
        {
            cjk += 1;
        } else if ch.is_ascii_alphabetic() {
            non_cjk += 1;
        }
    }
    if cjk > 0 && cjk * 2 >= non_cjk {
        "en"
    } else {
        "zh"
    }
}

fn lang_label(code: &str) -> String {
    match code.to_ascii_lowercase().as_str() {
        "zh-cn" | "zh" | "zh-hans" | "zh-tw" | "zh-hant" | "cht" | "en" | "ja" | "jp" | "ko"
        | "kor" | "fr" | "fra" | "de" | "es" | "spa" | "ru" | "la" => {
            crate::i18n::media::lang_name(code)
        }
        other => other.to_uppercase(),
    }
}

#[cfg(test)]
mod tests {
    use super::default_target_lang;

    #[test]
    fn auto_picks_zh_or_en_only() {
        assert_eq!(default_target_lang("Hello world"), "zh");
        assert_eq!(default_target_lang("你好世界"), "en");
    }
}
