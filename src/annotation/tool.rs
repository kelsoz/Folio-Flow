//! Declarative annotation tool registry.
//!
//! Adding a new annotation tool requires registering one [`ToolDescriptor`] in
//! [`TOOL_REGISTRY`]; the vertical toolbar rail, dividers, tooltips, per-tool
//! style persistence, and context property popover all derive from this table.

use crate::i18n::Language;
use crate::ui::icon::Icon;

use super::model::AnnotationStyle;

/// Unique identifier for each annotation tool.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ToolId {
    #[default]
    Select,
    Scale,
    Highlight,
    Freehand,
    Rect,
    Ellipse,
    Line,
    Arrow,
    Text,
    Bubble,
}

/// Visual grouping in the vertical toolbar; a divider is inserted between groups.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolGroup {
    Pointer,
    Draw,
    Shape,
    Text,
}

/// Implementation readiness of a registered tool.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolStatus {
    /// Active in UI and ready for interaction.
    Ready,
    /// Rendered as a muted placeholder button with a "coming soon" tooltip.
    #[allow(dead_code)]
    Placeholder,
}

/// Declarative property-panel capabilities exposed by a tool.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ToolCapabilities {
    pub color: bool,
    pub stroke_width: Option<(f32, f32)>,
    pub corner_radius: Option<(f32, f32)>,
    pub opacity: bool,
    pub fill: bool,
    pub font_size: Option<(f32, f32)>,
}

impl ToolCapabilities {
    pub const NONE: Self = Self {
        color: false,
        stroke_width: None,
        corner_radius: None,
        opacity: false,
        fill: false,
        font_size: None,
    };

    pub const fn has_any(self) -> bool {
        self.color
            || self.stroke_width.is_some()
            || self.corner_radius.is_some()
            || self.opacity
            || self.fill
            || self.font_size.is_some()
    }
}

/// Static specification of a single annotation tool.
#[derive(Debug, Clone, Copy)]
pub struct ToolDescriptor {
    pub id: ToolId,
    pub group: ToolGroup,
    pub icon: Icon,
    pub label_zh: &'static str,
    pub label_en: &'static str,
    /// Single-key shortcut active inside annotation mode (case-insensitive).
    pub shortcut: Option<char>,
    pub status: ToolStatus,
    pub capabilities: ToolCapabilities,
    pub default_style: fn() -> AnnotationStyle,
}

impl ToolDescriptor {
    pub fn label(&self, lang: Language) -> &'static str {
        lang.pick(self.label_zh, self.label_en)
    }

    pub fn is_ready(&self) -> bool {
        self.status == ToolStatus::Ready
    }
}

/// Single source of truth for the ordered list of annotation tools.
pub const TOOL_REGISTRY: &[ToolDescriptor] = &[
    ToolDescriptor {
        id: ToolId::Select,
        group: ToolGroup::Pointer,
        icon: Icon::Select,
        label_zh: "选择(双击显/隐属性)",
        label_en: "Select (double-click to toggle properties)",
        shortcut: Some('v'),
        status: ToolStatus::Ready,
        capabilities: ToolCapabilities::NONE,
        default_style: AnnotationStyle::default_shape,
    },
    ToolDescriptor {
        id: ToolId::Scale,
        group: ToolGroup::Pointer,
        icon: Icon::Scale,
        label_zh: "缩放（同步缩放描边与字号）",
        label_en: "Scale (scales stroke & font)",
        shortcut: Some('s'),
        status: ToolStatus::Ready,
        capabilities: ToolCapabilities::NONE,
        default_style: AnnotationStyle::default_shape,
    },
    ToolDescriptor {
        id: ToolId::Highlight,
        group: ToolGroup::Draw,
        icon: Icon::Highlight,
        label_zh: "高亮",
        label_en: "Highlight",
        shortcut: Some('h'),
        status: ToolStatus::Ready,
        capabilities: ToolCapabilities {
            color: true,
            stroke_width: Some((4.0, 40.0)),
            corner_radius: None,
            opacity: true,
            fill: false,
            font_size: None,
        },
        default_style: AnnotationStyle::default_highlight,
    },
    ToolDescriptor {
        id: ToolId::Freehand,
        group: ToolGroup::Draw,
        icon: Icon::Freehand,
        label_zh: "自由画笔",
        label_en: "Freehand pen",
        shortcut: Some('b'),
        status: ToolStatus::Ready,
        capabilities: ToolCapabilities {
            color: true,
            stroke_width: Some((1.0, 20.0)),
            corner_radius: None,
            opacity: true,
            fill: false,
            font_size: None,
        },
        default_style: AnnotationStyle::default_freehand,
    },
    ToolDescriptor {
        id: ToolId::Rect,
        group: ToolGroup::Shape,
        icon: Icon::Rect,
        label_zh: "矩形",
        label_en: "Rectangle",
        shortcut: Some('r'),
        status: ToolStatus::Ready,
        capabilities: ToolCapabilities {
            color: true,
            stroke_width: Some((1.0, 12.0)),
            corner_radius: Some((0.0, 48.0)),
            opacity: true,
            fill: true,
            font_size: None,
        },
        default_style: AnnotationStyle::default_shape,
    },
    ToolDescriptor {
        id: ToolId::Ellipse,
        group: ToolGroup::Shape,
        icon: Icon::Ellipse,
        label_zh: "椭圆",
        label_en: "Ellipse",
        shortcut: Some('o'),
        status: ToolStatus::Ready,
        capabilities: ToolCapabilities {
            color: true,
            stroke_width: Some((1.0, 12.0)),
            corner_radius: None,
            opacity: true,
            fill: true,
            font_size: None,
        },
        default_style: AnnotationStyle::default_shape,
    },
    ToolDescriptor {
        id: ToolId::Line,
        group: ToolGroup::Shape,
        icon: Icon::Line,
        label_zh: "直线",
        label_en: "Line",
        shortcut: Some('l'),
        status: ToolStatus::Ready,
        capabilities: ToolCapabilities {
            color: true,
            stroke_width: Some((1.0, 12.0)),
            corner_radius: None,
            opacity: true,
            fill: false,
            font_size: None,
        },
        default_style: AnnotationStyle::default_shape,
    },
    ToolDescriptor {
        id: ToolId::Arrow,
        group: ToolGroup::Shape,
        icon: Icon::Arrow,
        label_zh: "箭头",
        label_en: "Arrow",
        shortcut: Some('a'),
        status: ToolStatus::Ready,
        capabilities: ToolCapabilities {
            color: true,
            stroke_width: Some((1.0, 12.0)),
            corner_radius: None,
            opacity: true,
            fill: false,
            font_size: None,
        },
        default_style: AnnotationStyle::default_shape,
    },
    ToolDescriptor {
        id: ToolId::Text,
        group: ToolGroup::Text,
        icon: Icon::TextTool,
        label_zh: "文字",
        label_en: "Text",
        shortcut: Some('t'),
        status: ToolStatus::Ready,
        capabilities: ToolCapabilities {
            color: true,
            stroke_width: None,
            corner_radius: None,
            opacity: true,
            fill: false,
            font_size: Some((10.0, 48.0)),
        },
        default_style: AnnotationStyle::default_text,
    },
    ToolDescriptor {
        id: ToolId::Bubble,
        group: ToolGroup::Text,
        icon: Icon::Bubble,
        label_zh: "气泡批注",
        label_en: "Bubble",
        shortcut: Some('c'),
        status: ToolStatus::Ready,
        capabilities: ToolCapabilities {
            color: true,
            stroke_width: None,
            corner_radius: None,
            opacity: true,
            fill: false,
            font_size: Some((10.0, 32.0)),
        },
        default_style: AnnotationStyle::default_bubble,
    },
];

/// Looks up a ready annotation tool by its registered single-key shortcut.
pub fn tool_by_shortcut(ch: char) -> Option<ToolId> {
    let target = ch.to_ascii_lowercase();
    TOOL_REGISTRY
        .iter()
        .find(|entry| entry.is_ready() && entry.shortcut == Some(target))
        .map(|entry| entry.id)
}

impl ToolId {
    /// Returns `true` for pointer/selection tools (`Select` and `Scale`).
    pub const fn is_pointer(self) -> bool {
        matches!(self, Self::Select | Self::Scale)
    }

    pub fn descriptor(self) -> &'static ToolDescriptor {
        TOOL_REGISTRY
            .iter()
            .find(|entry| entry.id == self)
            .expect("every ToolId must be registered in TOOL_REGISTRY")
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    #[test]
    fn registry_has_unique_ids_shortcuts_and_valid_capabilities() {
        let mut seen = HashSet::new();
        let mut shortcuts = HashSet::new();
        for entry in TOOL_REGISTRY {
            assert!(seen.insert(entry.id), "duplicate tool id: {:?}", entry.id);
            if let Some(ch) = entry.shortcut {
                assert!(
                    shortcuts.insert(ch.to_ascii_lowercase()),
                    "duplicate tool shortcut {:?} on {:?}",
                    ch,
                    entry.id
                );
            }
            if let Some((min, max)) = entry.capabilities.stroke_width {
                assert!(min < max, "{:?}: invalid stroke range", entry.id);
            }
            if let Some((min, max)) = entry.capabilities.font_size {
                assert!(min < max, "{:?}: invalid font size range", entry.id);
            }
        }
        assert_eq!(tool_by_shortcut('s'), Some(ToolId::Scale));
        assert_eq!(tool_by_shortcut('R'), Some(ToolId::Rect));
        assert_eq!(tool_by_shortcut('b'), Some(ToolId::Freehand));
        assert_eq!(tool_by_shortcut('o'), Some(ToolId::Ellipse));
        assert_eq!(tool_by_shortcut('l'), Some(ToolId::Line));
        assert_eq!(tool_by_shortcut('a'), Some(ToolId::Arrow));
        assert_eq!(tool_by_shortcut('t'), Some(ToolId::Text));
        assert_eq!(tool_by_shortcut('c'), Some(ToolId::Bubble));
        assert!(!ToolId::Select.descriptor().capabilities.has_any());
        assert!(!ToolId::Scale.descriptor().capabilities.has_any());
        assert!(ToolId::Highlight.descriptor().capabilities.has_any());
        assert!(ToolId::Rect.descriptor().capabilities.fill);
        assert!(!ToolId::Line.descriptor().capabilities.fill);
    }
}
