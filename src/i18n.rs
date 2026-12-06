//! Bilingual (Simplified Chinese / English) UI text and active language state.

use std::sync::atomic::{AtomicU8, Ordering};

/// Supported interface languages.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Language {
    #[default]
    Zh,
    En,
}

static CURRENT: AtomicU8 = AtomicU8::new(0);

impl Language {
    pub fn from_code(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "en" | "en-us" | "english" => Self::En,
            _ => Self::Zh,
        }
    }

    pub const fn code(self) -> &'static str {
        match self {
            Self::Zh => "zh",
            Self::En => "en",
        }
    }

    /// Picks the Chinese or English static string for this language.
    #[inline]
    pub const fn pick(self, zh: &'static str, en: &'static str) -> &'static str {
        match self {
            Self::Zh => zh,
            Self::En => en,
        }
    }

    pub fn version(self, version: &str) -> String {
        match self {
            Self::Zh => format!("版本 {version}"),
            Self::En => format!("Version {version}"),
        }
    }

    pub fn dimensions(self, width: u32, height: u32) -> String {
        match self {
            Self::Zh => format!("{width} × {height} 像素"),
            Self::En => format!("{width} × {height} px"),
        }
    }

    pub fn all_pages(self, count: u32) -> String {
        match self {
            Self::Zh => format!("全部 {count} 页"),
            Self::En if count == 1 => "1 page".into(),
            Self::En => format!("All {count} pages"),
        }
    }

    pub fn selected_pages(self, count: usize) -> String {
        match self {
            Self::Zh if count == 0 => "未选择".into(),
            Self::Zh => format!("已选 {count} 页"),
            Self::En => format!("{count} selected"),
        }
    }

    pub fn export_selected_summary(self, pages: &[u32]) -> String {
        if pages.is_empty() {
            return self.pick("未选择页面", "No pages selected").into();
        }
        if pages.len() == 1 {
            let page = pages[0] + 1;
            return match self {
                Self::Zh => format!("已选：第 {page} 页"),
                Self::En => format!("Selected: Page {page}"),
            };
        }
        let mut ranges: Vec<(u32, u32)> = Vec::new();
        for &page in pages {
            let number = page + 1;
            match ranges.last_mut() {
                Some((_, end)) if number == *end + 1 => *end = number,
                _ => ranges.push((number, number)),
            }
        }
        const MAX_SEGMENTS: usize = 4;
        let truncated = ranges.len() > MAX_SEGMENTS;
        let parts: Vec<String> = ranges
            .iter()
            .take(MAX_SEGMENTS)
            .map(|&(start, end)| {
                if start == end {
                    start.to_string()
                } else {
                    format!("{start}–{end}")
                }
            })
            .collect();
        let joined = parts.join(", ");
        let suffix = if truncated { "…" } else { "" };
        let count = pages.len();
        match self {
            Self::Zh => format!("已选：第 {joined}{suffix} 页（{count} 页）"),
            Self::En => format!("Selected: Pages {joined}{suffix} ({count})"),
        }
    }

    pub fn export_selected_meta(self, count: usize) -> String {
        match self {
            Self::Zh => format!("选定 {count} 页"),
            Self::En if count == 1 => "1 selected page".into(),
            Self::En => format!("{count} selected pages"),
        }
    }

    pub fn opening_file(self, name: &str) -> String {
        match self {
            Self::Zh => format!("正在打开 {name}…"),
            Self::En => format!("Opening {name}…"),
        }
    }

    pub fn find_progress(self, current: usize, count: usize, capped: bool) -> String {
        let more = if capped { "+" } else { "" };
        match self {
            Self::Zh => format!("{current} / {count}{more}"),
            Self::En => format!("{current} of {count}{more}"),
        }
    }

    pub fn opening_link(self, place: &str) -> String {
        match self {
            Self::Zh => format!("正在打开 {place}"),
            Self::En => format!("Opening {place}"),
        }
    }

    pub fn copied_pages(self, count: u32) -> String {
        match self {
            Self::Zh if count == 1 => "已复制 1 页".into(),
            Self::Zh => format!("已复制 {count} 页"),
            Self::En if count == 1 => "Copied 1 page".into(),
            Self::En => format!("Copied {count} pages"),
        }
    }

    pub fn inserted_pages(self, count: u32) -> String {
        match self {
            Self::Zh => format!("已插入 {count} 页，可撤销；按 Ctrl+S 保存"),
            Self::En if count == 1 => "Inserted 1 page (undoable; press Ctrl+S to save)".into(),
            Self::En => format!("Inserted {count} pages (undoable; press Ctrl+S to save)"),
        }
    }

    pub fn exported_file(self, name: &str) -> String {
        match self {
            Self::Zh => format!("已导出 {name}"),
            Self::En => format!("Exported {name}"),
        }
    }

    pub fn saved_file(self, name: &str) -> String {
        match self {
            Self::Zh => format!("已保存 {name}"),
            Self::En => format!("Saved {name}"),
        }
    }

    pub fn extracted_pages(self, pages: u32, name: &str) -> String {
        match self {
            Self::Zh => format!("已提取 {pages} 页至 {name}"),
            Self::En if pages == 1 => format!("Extracted 1 page to {name}"),
            Self::En => format!("Extracted {pages} pages to {name}"),
        }
    }

    pub fn compact_kept_original(self, after: &str, before: &str) -> String {
        match self {
            Self::Zh => format!("原文件已保留：整理后为 {after}，未小于当前文件（{before}）"),
            Self::En => format!(
                "Original file kept: optimized size {after} is not smaller than current ({before})"
            ),
        }
    }

    pub fn compact_reduced(self, name: &str, before: &str, after: &str, saved: f64) -> String {
        match self {
            Self::Zh => format!("已压缩 {name}：{before} → {after}（减小 {saved:.0}%）"),
            Self::En => format!("Compressed {name}: {before} → {after} ({saved:.0}% smaller)"),
        }
    }

    pub fn compact_copy_not_smaller(self, name: &str, after: &str, before: &str) -> String {
        match self {
            Self::Zh => {
                format!("已保存压缩副本 {name}，大小 {after}；未小于当前文件（{before}）")
            }
            Self::En => {
                format!("Saved compressed copy {name} ({after}; not smaller than {before})")
            }
        }
    }

    pub fn cannot_open(self, name: &str, error: &str) -> String {
        match self {
            Self::Zh => format!("无法打开 {name}。{error}"),
            Self::En => format!("Could not open {name}. {error}"),
        }
    }

    pub fn cannot_edit(self, error: &str) -> String {
        match self {
            Self::Zh => format!("无法编辑 PDF。{error}"),
            Self::En => format!("Could not edit PDF. {error}"),
        }
    }

    pub fn save_reading_error(self, error: &str) -> String {
        match self {
            Self::Zh => format!("无法保存阅读记录：{error}"),
            Self::En => format!("Could not save reading history: {error}"),
        }
    }

    pub fn save_remember_error(self, error: &str) -> String {
        match self {
            Self::Zh => format!("无法保存阅读设置：{error}"),
            Self::En => format!("Could not save reading preference: {error}"),
        }
    }

    pub fn clear_reading_error(self, error: &str) -> String {
        match self {
            Self::Zh => format!("无法清除阅读记录：{error}"),
            Self::En => format!("Could not clear reading history: {error}"),
        }
    }

    pub fn default_pdf_error(self, error: &str) -> String {
        match self {
            Self::Zh => format!("无法打开默认应用设置：{error}"),
            Self::En => format!("Could not open default apps settings: {error}"),
        }
    }

    pub fn save_theme_error(self, error: &str) -> String {
        match self {
            Self::Zh => format!("无法保存主题设置：{error}"),
            Self::En => format!("Could not save theme preference: {error}"),
        }
    }

    pub fn save_language_error(self, error: &str) -> String {
        match self {
            Self::Zh => format!("无法保存语言设置：{error}"),
            Self::En => format!("Could not save language preference: {error}"),
        }
    }

    pub fn job_failed(self, what: &str, error: &str) -> String {
        match self {
            Self::Zh => format!("{what}。{error}"),
            Self::En => format!("{what}. {error}"),
        }
    }

    pub fn overwrite_export_folder(self, folder: &str) -> String {
        match self {
            Self::Zh => format!("文件夹“{folder}”已存在。是否继续导出并覆盖其中的同名图片？"),
            Self::En => format!(
                "Folder \"{folder}\" already exists. Continue and overwrite images with the same names?"
            ),
        }
    }

    pub fn compact_filename(self, stem: &str) -> String {
        match self {
            Self::Zh => format!("{stem}-压缩.pdf"),
            Self::En => format!("{stem}-compressed.pdf"),
        }
    }

    pub fn image_pdf_filename(self, stem: &str) -> String {
        match self {
            Self::Zh => format!("{stem}-纯图.pdf"),
            Self::En => format!("{stem}-image-only.pdf"),
        }
    }

    pub fn navigate_back_hint(self, page: Option<u32>) -> String {
        let key = if cfg!(target_os = "macos") {
            "⌘["
        } else {
            "Alt+←"
        };
        match (self, page) {
            (Self::Zh, Some(page)) => format!("返回第 {} 页  {key}", page + 1),
            (Self::Zh, None) => format!("返回  {key}"),
            (Self::En, Some(page)) => format!("Back to page {}  {key}", page + 1),
            (Self::En, None) => format!("Back  {key}"),
        }
    }

    pub fn navigate_forward_hint(self, page: Option<u32>) -> String {
        let key = if cfg!(target_os = "macos") {
            "⌘]"
        } else {
            "Alt+→"
        };
        match (self, page) {
            (Self::Zh, Some(page)) => format!("前进至第 {} 页  {key}", page + 1),
            (Self::Zh, None) => format!("前进  {key}"),
            (Self::En, Some(page)) => format!("Forward to page {}  {key}", page + 1),
            (Self::En, None) => format!("Forward  {key}"),
        }
    }
}

/// Returns the active language for worker/background modules that do not hold `App`.
pub fn current() -> Language {
    match CURRENT.load(Ordering::Relaxed) {
        1 => Language::En,
        _ => Language::Zh,
    }
}

/// Updates the active language read by background modules.
pub fn set_current(language: Language) {
    CURRENT.store(
        match language {
            Language::Zh => 0,
            Language::En => 1,
        },
        Ordering::Relaxed,
    );
}

/// Picks a static string using the active background language.
#[inline]
pub fn pick(zh: &'static str, en: &'static str) -> &'static str {
    current().pick(zh, en)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_language_codes_and_defaults_to_chinese() {
        assert_eq!(Language::from_code("zh"), Language::Zh);
        assert_eq!(Language::from_code("zh-CN"), Language::Zh);
        assert_eq!(Language::from_code(""), Language::Zh);
        assert_eq!(Language::from_code("unknown"), Language::Zh);
        assert_eq!(Language::from_code("en"), Language::En);
        assert_eq!(Language::from_code("EN\n"), Language::En);
        assert_eq!(Language::from_code("en-US"), Language::En);
        assert_eq!(Language::from_code("English"), Language::En);
    }

    #[test]
    fn formats_singular_and_plural_english_strings() {
        assert_eq!(Language::Zh.all_pages(1), "全部 1 页");
        assert_eq!(Language::En.all_pages(1), "1 page");
        assert_eq!(Language::En.all_pages(5), "All 5 pages");

        assert_eq!(
            Language::Zh.extracted_pages(1, "a.pdf"),
            "已提取 1 页至 a.pdf"
        );
        assert_eq!(
            Language::En.extracted_pages(1, "a.pdf"),
            "Extracted 1 page to a.pdf"
        );
        assert_eq!(
            Language::En.extracted_pages(3, "a.pdf"),
            "Extracted 3 pages to a.pdf"
        );

        assert_eq!(Language::Zh.selected_pages(0), "未选择");
        assert_eq!(Language::Zh.selected_pages(2), "已选 2 页");
        assert_eq!(Language::En.selected_pages(0), "0 selected");
        assert_eq!(Language::En.selected_pages(2), "2 selected");

        assert_eq!(Language::Zh.export_selected_summary(&[]), "未选择页面");
        assert_eq!(
            Language::En.export_selected_summary(&[]),
            "No pages selected"
        );
        assert_eq!(Language::Zh.export_selected_summary(&[2]), "已选：第 3 页");
        assert_eq!(
            Language::En.export_selected_summary(&[2]),
            "Selected: Page 3"
        );
        assert_eq!(
            Language::Zh.export_selected_summary(&[0, 2, 3, 4]),
            "已选：第 1, 3–5 页（4 页）"
        );
        assert_eq!(
            Language::En.export_selected_summary(&[0, 2, 3, 4]),
            "Selected: Pages 1, 3–5 (4)"
        );
        assert_eq!(
            Language::Zh.export_selected_summary(&[0, 2, 4, 6, 8, 10]),
            "已选：第 1, 3, 5, 7… 页（6 页）"
        );
        assert_eq!(
            Language::En.export_selected_summary(&[0, 2, 4, 6, 8, 10]),
            "Selected: Pages 1, 3, 5, 7… (6)"
        );
        assert_eq!(Language::Zh.export_selected_meta(1), "选定 1 页");
        assert_eq!(Language::En.export_selected_meta(1), "1 selected page");
        assert_eq!(Language::En.export_selected_meta(3), "3 selected pages");
    }
}
