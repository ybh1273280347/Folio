//! Retain an outgoing draft until the host acknowledges it. Rejection restores
//! the submitted content before anything typed while the acknowledgement was pending.

use super::InputContent;

#[derive(Default)]
pub(super) enum PromptDisplay {
    #[default]
    Auto,
    Folded(InputContent),
    Expanded,
}

impl PromptDisplay {
    pub(super) fn should_fold(&self, text: &str) -> bool {
        !matches!(self, Self::Expanded)
            && (text.chars().nth(999).is_some() || text.lines().nth(19).is_some())
    }

    pub(super) fn content(&self, input: InputContent) -> InputContent {
        match self {
            Self::Folded(prefix) => join_drafts(prefix.clone(), "", input),
            _ => input,
        }
    }
}

pub(super) enum SubmittedDraft<T> {
    Empty,
    Pending(InputContent, Vec<T>),
    Rejected(InputContent, Vec<T>),
}

impl<T> SubmittedDraft<T> {
    pub(super) fn acknowledge(&mut self, accepted: bool) {
        if accepted {
            *self = Self::Empty;
        } else if matches!(self, Self::Pending(..)) {
            let Self::Pending(draft, images) = std::mem::replace(self, Self::Empty) else {
                unreachable!();
            };
            *self = Self::Rejected(draft, images);
        }
    }

    pub(super) fn restore(
        &mut self,
        current: impl FnOnce() -> InputContent,
        images: &mut Vec<T>,
    ) -> Option<InputContent> {
        if !matches!(self, Self::Rejected(..)) {
            return None;
        }
        let Self::Rejected(draft, mut submitted_images) = std::mem::replace(self, Self::Empty)
        else {
            unreachable!();
        };
        submitted_images.append(images);
        *images = submitted_images;
        Some(join_drafts(draft, "\n\n", current()))
    }
}

fn join_drafts(draft: InputContent, separator: &str, current: InputContent) -> InputContent {
    if current.text().is_empty() {
        return draft;
    }
    if draft.text().is_empty() {
        return current;
    }
    let offset = draft.text().len() + separator.len();
    let mut merged = InputContent::new(format!("{}{separator}{}", draft.text(), current.text()));
    for span in draft.tokens() {
        merged = merged
            .with_token(span.range(), span.token().clone())
            .expect("draft token ranges are unchanged");
    }
    for span in current.tokens() {
        let range = span.range();
        merged = merged
            .with_token(
                range.start + offset..range.end + offset,
                span.token().clone(),
            )
            .expect("new draft tokens are shifted by the restored text");
    }
    merged
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ai::InlineToken;

    #[test]
    fn folded_prompt_preserves_whitespace_and_skill_after_utf8_prefix() {
        let prefix = "  中文🙂\n".repeat(20);
        let display = PromptDisplay::Folded(InputContent::new(prefix.clone()));
        let suffix = InputContent::new("/skill:read  ")
            .with_token(0..11, InlineToken::new("skill:read", "/skill:read").with_label("read"))
            .unwrap();
        let full = display.content(suffix);
        assert_eq!(full.text().as_ref(), format!("{prefix}/skill:read  "));
        assert_eq!(
            crate::ai::encode_prompt_body(&full),
            (format!("{}read", prefix.trim_start()), vec!["skill:read".into()])
        );
    }

    #[test]
    fn rejected_prompt_restores_images_and_keeps_new_utf8_token_ranges() {
        let mut submission = SubmittedDraft::Pending(InputContent::new("原稿"), vec!["sent.png"]);
        let mut images = vec!["new.png"];
        let current = || {
            InputContent::new("🙂 @note.md")
                .with_token(
                    "🙂 ".len().."🙂 @note.md".len(),
                    InlineToken::new("file:note.md", "@note.md"),
                )
                .unwrap()
        };
        assert!(submission.restore(current, &mut images).is_none());
        submission.acknowledge(false);
        let restored = submission.restore(current, &mut images).unwrap();
        assert_eq!(restored.text(), "原稿\n\n🙂 @note.md");
        assert_eq!(&restored.text()[restored.tokens()[0].range()], "@note.md");
        assert_eq!(images, ["sent.png", "new.png"]);
        assert!(submission.restore(current, &mut images).is_none());
    }
}
