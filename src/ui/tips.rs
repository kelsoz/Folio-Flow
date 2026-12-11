//! Welcome-page tips. Add another `{ "zh", "en" }` object to
//! `assets/welcome-tips.json`; the welcome page picks them up on the next build.

use std::sync::LazyLock;

use serde::Deserialize;

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Tip {
    pub zh: String,
    pub en: String,
}

static TIPS: LazyLock<Vec<Tip>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../../assets/welcome-tips.json"))
        .expect("assets/welcome-tips.json")
});

pub(crate) fn all() -> &'static [Tip] {
    TIPS.as_slice()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn welcome_tips_are_paired_sentences_and_mention_the_space_hand() {
        let tips = all();
        assert!(
            tips.len() >= 2,
            "add at least two tips so the buttons do something"
        );
        assert!(
            tips.iter()
                .all(|tip| !tip.zh.is_empty() && !tip.en.is_empty() && tip.zh != tip.en),
            "every tip needs its own Chinese and English sentence"
        );
        assert!(
            tips.iter()
                .any(|tip| tip.zh.contains("空格") && tip.en.to_ascii_lowercase().contains("space")),
            "the space-to-pan tip should stay in both languages"
        );
    }
}
