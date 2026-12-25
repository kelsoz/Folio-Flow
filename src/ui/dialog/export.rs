//! Leave confirmation, export, and compress dialogs.

use iced::widget::{Column, button, column, container, row, space, text};
use iced::{Center, Element, Fill};

use super::super::theme;
use super::*;
use crate::app::{App, Message as AppMessage};
use crate::engine::raster::Format;

pub(super) fn view_leave<'a>(
    app: &'a App,
    content: Column<'a, AppMessage>,
) -> Column<'a, AppMessage> {
    let p = app.palette;
    let lang = app.language;
    content
        .push(note(
            lang.pick(
                "文档有未保存的页面编辑。",
                "This document has unsaved page edits.",
            ),
            p,
        ))
        .push(rule(p))
        .push(
            row![
                secondary_button(
                    p,
                    lang.pick("取消", "Cancel"),
                    AppMessage::Dialog(super::Message::Close)
                ),
                space().width(Fill),
                secondary_button(
                    p,
                    lang.pick("不保存", "Don't Save"),
                    AppMessage::Dialog(super::Message::Leave(crate::app::LeaveChoice::Discard)),
                ),
                primary_button(
                    p,
                    lang.pick("保存并继续", "Save & Continue"),
                    AppMessage::Dialog(super::Message::Leave(crate::app::LeaveChoice::Save)),
                )
            ]
            .spacing(8),
        )
}

pub(super) fn view_export_or_compress<'a>(
    app: &'a App,
    state: &'a State,
    mut content: Column<'a, AppMessage>,
) -> Column<'a, AppMessage> {
    let p = app.palette;
    let lang = app.language;
    let enabled = !state.choosing;
    if state.kind == Kind::Export {
        content = content.push(field(
            note(lang.pick("文件格式", "Format"), p),
            row![
                format_card(
                    "Markdown",
                    lang.pick("提取文字", "Extract text"),
                    state.format == ExportFormat::Markdown,
                    enabled,
                    AppMessage::Dialog(super::Message::Format(ExportFormat::Markdown)),
                    p
                ),
                format_card(
                    "PDF",
                    lang.pick("原生文档", "Native PDF"),
                    state.format == ExportFormat::Pdf,
                    enabled,
                    AppMessage::Dialog(super::Message::Format(ExportFormat::Pdf)),
                    p
                ),
                format_card(
                    "JPG",
                    lang.pick("体积更小", "Smaller size"),
                    state.format == ExportFormat::Jpg,
                    enabled,
                    AppMessage::Dialog(super::Message::Format(ExportFormat::Jpg)),
                    p
                ),
                format_card(
                    "PNG",
                    lang.pick("清晰无损", "Lossless quality"),
                    state.format == ExportFormat::Png,
                    enabled,
                    AppMessage::Dialog(super::Message::Format(ExportFormat::Png)),
                    p
                ),
            ]
            .spacing(8),
        ));
        let scope_hint = match state.scope {
            ExportScope::All => lang.pick("导出全部页", "Export all pages").into(),
            ExportScope::Selected => lang.export_selected_summary(&state.selected_pages),
        };
        content = content.push(field(
            dimension_label(lang.pick("导出范围", "Page range"), scope_hint, p),
            segment(
                vec![
                    choice(
                        lang.pick("全部页面", "All pages"),
                        state.scope == ExportScope::All,
                        enabled,
                        AppMessage::Dialog(super::Message::Scope(ExportScope::All)),
                        p,
                    ),
                    choice(
                        lang.pick("选定页面", "Selected pages"),
                        state.scope == ExportScope::Selected,
                        enabled && !state.selected_pages.is_empty(),
                        AppMessage::Dialog(super::Message::Scope(ExportScope::Selected)),
                        p,
                    ),
                ],
                p,
            ),
        ));
        if state.format == ExportFormat::Markdown {
            content = content.push(note(
                lang.pick(
                    "保留文字与基本排版，保存为 .md 文件。",
                    "Preserve text and basic layout as a .md file.",
                ),
                p,
            ));
        } else if state.format == ExportFormat::Pdf {
            content = content.push(note(
                if state.scope == ExportScope::Selected {
                    lang.pick(
                        "将所选页面提取并保存为新的 .pdf 文件。",
                        "Extract selected pages into a new .pdf file.",
                    )
                } else {
                    lang.pick(
                        "保留原样与当前编辑，另存为新的 .pdf 文件。",
                        "Save all pages with current edits as a new .pdf file.",
                    )
                },
                p,
            ));
        } else if let Operation::Raster(settings) = state.operation() {
            content = content.push(field(
                dimension_label(
                    lang.pick("图片尺寸", "Image size"),
                    dimensions(app, state, settings),
                    p,
                ),
                segment(
                    vec![
                        choice(
                            "1×",
                            state.scale == 1.0,
                            enabled,
                            AppMessage::Dialog(super::Message::Scale(1.0)),
                            p,
                        ),
                        choice(
                            "1.5×",
                            state.scale == 1.5,
                            enabled,
                            AppMessage::Dialog(super::Message::Scale(1.5)),
                            p,
                        ),
                        choice(
                            "2×",
                            state.scale == 2.0,
                            enabled,
                            AppMessage::Dialog(super::Message::Scale(2.0)),
                            p,
                        ),
                        choice(
                            "3×",
                            state.scale == 3.0,
                            enabled,
                            AppMessage::Dialog(super::Message::Scale(3.0)),
                            p,
                        ),
                    ],
                    p,
                ),
            ));
        }
    } else {
        content = content.push(field(
            note(lang.pick("压缩方式", "Method"), p),
            segment(
                vec![
                    choice(
                        lang.pick("无损整理", "Lossless"),
                        state.compression_method == CompressionMethod::Lossless,
                        enabled,
                        AppMessage::Dialog(super::Message::CompressionMethod(
                            CompressionMethod::Lossless,
                        )),
                        p,
                    ),
                    choice(
                        lang.pick("智能压缩", "Smart"),
                        state.compression_method == CompressionMethod::Smart,
                        enabled,
                        AppMessage::Dialog(super::Message::CompressionMethod(
                            CompressionMethod::Smart,
                        )),
                        p,
                    ),
                    choice(
                        lang.pick("纯图压缩", "Image-only"),
                        state.compression_method == CompressionMethod::ImageOnly,
                        enabled,
                        AppMessage::Dialog(super::Message::CompressionMethod(
                            CompressionMethod::ImageOnly,
                        )),
                        p,
                    ),
                ],
                p,
            ),
        ));
        if state.compression_method == CompressionMethod::ImageOnly {
            if let Operation::Raster(settings) = state.operation() {
                content = content.push(field(
                    dimension_label(
                        lang.pick("清晰度", "Resolution"),
                        dimensions(app, state, settings),
                        p,
                    ),
                    segment(
                        vec![
                            choice(
                                lang.pick("轻巧", "Compact"),
                                state.dpi == 72.0,
                                enabled,
                                AppMessage::Dialog(super::Message::Dpi(72.0)),
                                p,
                            ),
                            choice(
                                lang.pick("标准", "Standard"),
                                state.dpi == 144.0,
                                enabled,
                                AppMessage::Dialog(super::Message::Dpi(144.0)),
                                p,
                            ),
                            choice(
                                lang.pick("高清", "High"),
                                state.dpi == 216.0,
                                enabled,
                                AppMessage::Dialog(super::Message::Dpi(216.0)),
                                p,
                            ),
                        ],
                        p,
                    ),
                ));
            }
        } else if state.compression_method == CompressionMethod::Smart {
            use crate::engine::smart_compression::Preset;
            content = content.push(field(
                note(lang.pick("图片质量", "Image quality"), p),
                segment(
                    vec![
                        choice(
                            lang.pick("较小", "Smaller"),
                            state.smart_preset == Preset::Small,
                            enabled,
                            AppMessage::Dialog(super::Message::SmartPreset(Preset::Small)),
                            p,
                        ),
                        choice(
                            lang.pick("均衡", "Balanced"),
                            state.smart_preset == Preset::Balanced,
                            enabled,
                            AppMessage::Dialog(super::Message::SmartPreset(Preset::Balanced)),
                            p,
                        ),
                        choice(
                            lang.pick("高清", "High"),
                            state.smart_preset == Preset::High,
                            enabled,
                            AppMessage::Dialog(super::Message::SmartPreset(Preset::High)),
                            p,
                        ),
                    ],
                    p,
                ),
            ));
            content = content.push(note(
                match state.smart_preset {
                    Preset::Small => lang.pick(
                        "180 dpi，照片尝试 JPEG 优化。",
                        "180 dpi, with JPEG optimization for photos.",
                    ),
                    Preset::Balanced => lang.pick(
                        "180 dpi，优先保留无损图片格式。",
                        "180 dpi, retaining lossless image formats.",
                    ),
                    Preset::High => lang.pick(
                        "240 dpi，优先保证图片清晰度。",
                        "240 dpi, prioritizing image detail.",
                    ),
                },
                p,
            ));
            content = content.push(note(
                lang.pick(
                    "只压缩文档内的位图，保留文字、矢量、链接、书签和文档结构。",
                    "Compress embedded images only; preserve text, vectors, links, bookmarks, and document structure.",
                ), p,
            ));
        } else {
            content = content.push(note(
                lang.pick(
                    "保留内容与画质，优化文件结构。体积可能不变或增大。",
                    "Keep content and visual quality while optimizing structure. File size may stay the same or increase.",
                ),
                p,
            ));
        }
    }
    if let Operation::Raster(settings) = state.operation() {
        if settings.format != Format::Png {
            content = content.push(field(
                note(lang.pick("图片质量", "Image quality"), p),
                segment(
                    vec![
                        choice(
                            lang.pick("体积优先", "Smaller"),
                            state.quality == 60,
                            enabled,
                            AppMessage::Dialog(super::Message::Quality(60)),
                            p,
                        ),
                        choice(
                            lang.pick("均衡", "Balanced"),
                            state.quality == 75,
                            enabled,
                            AppMessage::Dialog(super::Message::Quality(75)),
                            p,
                        ),
                        choice(
                            lang.pick("画质优先", "Higher"),
                            state.quality == 90,
                            enabled,
                            AppMessage::Dialog(super::Message::Quality(90)),
                            p,
                        ),
                    ],
                    p,
                ),
            ));
        }
        if settings.format == Format::Pdf {
            content = content.push(
                container(note(
                    lang.pick(
                        "仅保留页面外观，文字将无法搜索或复制，链接、书签与表单数据也会移除。",
                        "Preserves page appearance only. Text cannot be searched or copied, and links, bookmarks, and form data will be removed.",
                    ),
                    p,
                ))
                .padding(12)
                .style(move |_| container::Style {
                    background: Some(p.raised.into()),
                    border: iced::Border {
                        radius: p.radii().card.into(),
                        ..Default::default()
                    },
                    ..Default::default()
                }),
            );
        } else {
            content = content.push(note(
                lang.pick(
                    "每页一张图片，保存到新文件夹。",
                    "One image per page, saved to a new folder.",
                ),
                p,
            ));
        }
        let mixed_sizes = app.tab.viewer.document().is_some_and(|doc| {
            if state.kind == Kind::Export && state.scope == ExportScope::Selected {
                let mut sizes = state
                    .selected_pages
                    .iter()
                    .filter_map(|&page| doc.pages.get(page as usize));
                let Some(first) = sizes.next() else {
                    return false;
                };
                sizes.any(|size| size != first)
            } else {
                doc.pages.windows(2).any(|pages| pages[0] != pages[1])
            }
        });
        if mixed_sizes {
            content = content.push(note(
                lang.pick(
                    "尺寸以当前页为参考，各页按自身尺寸输出。",
                    "Dimensions reflect the current page; each page is exported at its own size.",
                ),
                p,
            ));
        }
    }
    if state.kind == Kind::Compress {
        let estimate = if state.compression_method == CompressionMethod::Smart {
            match state.smart_stage.as_ref().and_then(|s| s.result.as_ref()) {
                Some(Ok(prepared)) => crate::app::format_bytes(prepared.bytes.len() as u64),
                Some(Err(_)) => lang.pick("未完成", "Not prepared").into(),
                None if state.smart_stage.is_some() => {
                    match state.smart_stage.as_ref().and_then(|s| s.progress) {
                        Some(progress) => format!("{}%", (progress * 100.0).round() as u32),
                        None => lang.pick("正在分析…", "Analyzing…").into(),
                    }
                }
                None => lang.pick("未预导出", "Not prepared").into(),
            }
        } else if state.compression_method == CompressionMethod::ImageOnly {
            match &state.estimate {
                None => lang.pick("估算中…", "Estimating…").into(),
                Some(Ok(bytes)) => format!("≈ {}", crate::app::format_bytes(*bytes)),
                Some(Err(_)) => lang.pick("暂无法估算", "Unavailable").into(),
            }
        } else {
            lang.pick("完成后显示", "Shown after saving").into()
        };
        let original = state
            .original_bytes
            .map(crate::app::format_bytes)
            .unwrap_or_else(|| "—".into());
        content = content.push(
            container(
                row![
                    column![
                        note(lang.pick("原文件", "Original"), p),
                        text(original).size(theme::TEXT_EMPHASIS)
                    ]
                    .spacing(4),
                    space().width(Fill),
                    column![
                        note(
                            if state.compression_method == CompressionMethod::Smart {
                                lang.pick("预导出大小", "Prepared size")
                            } else {
                                lang.pick("预计大小", "Estimated")
                            },
                            p
                        ),
                        if state.compression_method == CompressionMethod::Smart
                            && state
                                .smart_stage
                                .as_ref()
                                .is_none_or(|s| s.result.as_ref().is_some_and(|r| r.is_err()))
                        {
                            Element::from(secondary_button(
                                p,
                                lang.pick("预导出", "Prepare"),
                                AppMessage::Dialog(super::Message::SmartPrepare),
                            ))
                        } else {
                            Element::from(text(estimate).size(theme::TEXT_READOUT))
                        }
                    ]
                    .spacing(4)
                ]
                .align_y(Center),
            )
            .padding(16)
            .style(move |_| container::Style {
                background: Some(p.raised.into()),
                border: iced::Border {
                    radius: p.radii().card.into(),
                    ..Default::default()
                },
                ..Default::default()
            }),
        );
        if state.compression_method == CompressionMethod::Smart {
            content = content.push(note(
                match state.smart_stage.as_ref().and_then(|s| s.result.as_ref()) {
                    Some(Err(error)) => error.as_str(),
                    Some(Ok(_)) => lang.pick(
                        "已完成预导出，保存时直接使用此结果。",
                        "Prepared successfully; saving reuses this result.",
                    ),
                    None => lang.pick(
                        "预导出生成实际文件数据，可直接保存，不必再次压缩。",
                        "Prepare the actual PDF data; save directly without recompressing.",
                    ),
                },
                p,
            ));
        }
        if state.compression_method == CompressionMethod::ImageOnly {
            content = content.push(note(
                lang.pick(
                    "抽样估算，实际大小可能有差异。",
                    "Sample-based estimate; actual size may vary.",
                ),
                p,
            ));
        }
    }
    let can_export = enabled
        && state
            .smart_stage
            .as_ref()
            .is_none_or(|s| s.result.is_some())
        && app.tab.viewer.document().is_some_and(|doc| {
            let target_valid = if state.kind == Kind::Export && state.scope == ExportScope::Selected
            {
                !state.selected_pages.is_empty()
                    && state
                        .selected_pages
                        .iter()
                        .all(|&page| (page as usize) < doc.pages.len())
            } else {
                !doc.pages.is_empty()
            };
            target_valid
                && match state.operation() {
                    Operation::Raster(settings) => {
                        if state.kind == Kind::Export && state.scope == ExportScope::Selected {
                            state
                                .selected_pages
                                .iter()
                                .all(|&page| settings.dimensions(doc.pages[page as usize]).is_ok())
                        } else {
                            doc.pages.iter().all(|p| settings.dimensions(*p).is_ok())
                        }
                    }
                    _ => true,
                }
        });
    let meta = if state.kind == Kind::Compress {
        lang.pick("原文件不变", "Original unchanged").into()
    } else if state.scope == ExportScope::Selected {
        lang.export_selected_meta(state.selected_pages.len())
    } else {
        lang.all_pages(app.tab.viewer.page_count())
    };
    content.push(rule(p)).push(
        row![
            note(meta, p),
            secondary_button(
                p,
                lang.pick("取消", "Cancel"),
                AppMessage::Dialog(super::Message::Close)
            ),
            button(
                text(if state.choosing {
                    lang.pick("选择保存位置…", "Choose location…")
                } else if state.kind == Kind::Compress {
                    lang.pick("另存为副本…", "Save as copy…")
                } else {
                    lang.pick("选择保存位置…", "Choose location…")
                })
                .size(theme::TEXT_CHROME)
                .font(super::super::strong())
            )
            .padding([8, 16])
            .on_press_maybe(can_export.then_some(AppMessage::Dialog(super::Message::Confirm)))
            .style(move |_, status| theme::primary_button(p, status))
        ]
        .spacing(8)
        .align_y(Center),
    )
}

pub(super) fn format_card<'a>(
    name: &'a str,
    hint: &'a str,
    active: bool,
    enabled: bool,
    message: AppMessage,
    p: theme::Palette,
) -> Element<'a, AppMessage> {
    button(
        column![
            text(if active {
                "✓"
            } else if name == "Markdown" {
                "≡"
            } else if name == "PDF" {
                "▤"
            } else {
                "▧"
            })
            .size(theme::TEXT_EMPHASIS)
            .height(18)
            .color(if active { p.text } else { p.faint }),
            space().height(12),
            column![
                text(name)
                    .size(theme::TEXT_UI)
                    .line_height(1.6)
                    .font(super::super::strong()),
                text(hint)
                    .size(theme::TEXT_CAPTION)
                    .line_height(1.6)
                    .color(p.muted)
            ]
            .spacing(3),
        ]
        .spacing(0),
    )
    .padding([14, 8])
    .width(Fill)
    .on_press_maybe(enabled.then_some(message))
    .style(move |_, status| {
        let mut style = theme::ghost_button(p, status, false);
        if active {
            style.background = Some(p.raised.into());
        }
        style.border = iced::Border {
            color: if active { p.accent } else { p.border },
            width: 1.0,
            radius: p.radii().card.into(),
        };
        style
    })
    .into()
}
