//! Controls for the Windows print dialog.
use super::*;
use crate::engine::print::layout::Order;
use iced::widget::{checkbox, column, pick_list};

type Control<'a> = Element<'a, AppMessage>;

fn check<'a>(
    label: &'static str,
    value: bool,
    enabled: bool,
    change: impl Fn(bool) -> Message + 'a,
) -> Control<'a> {
    checkbox(value)
        .label(label)
        .text_size(theme::TEXT_CHROME)
        .size(16)
        .spacing(7)
        .on_toggle_maybe(enabled.then_some(move |value| event(change(value))))
        .into()
}

fn number<'a>(state: &State, field: Number, hint: &str, p: theme::Palette) -> Control<'a> {
    text_input(hint, &state.number_text(field))
        .width(62)
        .size(theme::TEXT_CHROME)
        .padding([6, 7])
        .on_input_maybe(
            (!state.busy()).then_some(move |value| event(Message::Number(field, value))),
        )
        .style(move |_, status| theme::input(p, status))
        .into()
}

fn options<'a, T: Copy + Eq>(
    p: theme::Palette,
    enabled: bool,
    selected: T,
    choices: &[(T, &'static str)],
    change: impl Fn(T) -> Message,
) -> Control<'a> {
    segment(
        choices
            .iter()
            .map(|&(value, title)| {
                choice(title, selected == value, enabled, event(change(value)), p)
            })
            .collect(),
        p,
    )
}

fn printer<'a>(state: &State, p: theme::Palette, lang: Language) -> Control<'a> {
    match &state.printers {
        None => note(lang.pick("正在读取打印机…", "Reading printers…"), p),
        Some(Err(error)) => text(error.clone())
            .size(theme::TEXT_CHROME)
            .color(p.danger)
            .into(),
        Some(Ok(printers)) if printers.is_empty() => {
            note(lang.pick("没有找到可用的打印机。", "No printers found."), p)
        }
        Some(Ok(printers)) => {
            let names = printers
                .iter()
                .map(|printer| printer.name.clone())
                .collect::<Vec<_>>();
            pick_list(
                names,
                (!state.selected.is_empty()).then(|| state.selected.clone()),
                |name| event(Message::SelectPrinter(name)),
            )
            .placeholder(lang.pick("请选择打印机", "Select a printer"))
            .text_size(theme::TEXT_CHROME)
            .padding([8, 10])
            .width(Fill)
            .style(move |_, _| pick_list::Style {
                text_color: p.text,
                placeholder_color: p.muted,
                handle_color: p.muted,
                background: p.raised.into(),
                border: iced::border::rounded(p.radii().control)
                    .width(1)
                    .color(p.border),
            })
            .into()
        }
    }
}

fn copies<'a>(state: &State, p: theme::Palette, lang: Language) -> Control<'a> {
    let enabled = !state.busy();
    let step = move |label: &'static str, value: u16, available: bool| {
        button(text(label).size(theme::TEXT_CHROME))
            .padding([3, 9])
            .on_press_maybe((enabled && available).then_some(event(Message::Copies(value))))
            .style(move |_, status| theme::ghost_button(p, status, false))
    };
    row![
        text(lang.pick("份数", "Copies"))
            .size(theme::TEXT_CHROME)
            .color(p.text),
        step("−", state.copies.saturating_sub(1), state.copies > 1),
        number(state, Number::Copies, "1", p),
        step("+", state.copies.saturating_add(1), state.copies < 999),
        space().width(Fill),
        check(
            lang.pick("逐份打印", "Collate"),
            state.collate,
            enabled && state.copies > 1,
            Message::Collate
        ),
    ]
    .spacing(6)
    .align_y(Center)
    .into()
}

pub(super) fn view<'a>(
    state: &'a State,
    p: theme::Palette,
    lang: Language,
) -> Column<'a, AppMessage> {
    let enabled = !state.busy();
    let layout = state.layout;
    let appearance = state.appearance;
    let mut settings = column![
        presets::view(state, p, lang),
        rule(p),
        row![
            note(lang.pick("打印机", "Printer"), p),
            properties_button(p, lang, state, enabled),
        ]
        .align_y(Center),
        printer(state, p, lang),
    ]
    .spacing(10)
    .width(Fill);
    if let Some(Err(error)) = &state.device {
        settings = settings.push(text(error).size(theme::TEXT_CHROME).color(p.danger));
    } else if state.properties_open {
        settings = settings.push(note(
            lang.pick("正在调整打印机属性…", "Adjusting printer properties…"),
            p,
        ));
    } else if state.device_pending() && !state.selected.is_empty() {
        settings = settings.push(note(
            lang.pick(
                "正在读取纸张和打印区域…",
                "Reading paper and printable area…",
            ),
            p,
        ));
    }
    if state.layout_pdf_too_large() {
        settings = settings.push(note(
            lang.pick(
                "纸张过大，无法按当前分辨率保存排版 PDF。请降低分辨率或改用矢量输出；打印不受影响。",
                "The sheet is too large to save as a PDF at this resolution. Lower DPI or use vector output. Printing is unaffected.",
            ),
            p,
        ));
    }
    if let Some(error) = &state.error {
        settings = settings.push(text(error).size(theme::TEXT_CHROME).color(p.danger));
    }
    let paper_choices = match &state.device {
        Some(Ok(device)) => Some((device.papers.clone(), device.paper_choice(), false)),
        _ if !state.device_pending() => Some((
            PaperChoice::standard().collect(),
            Some(state.offline_paper.clone()),
            true,
        )),
        _ => None,
    };
    if let Some((papers, selected, offline)) = paper_choices
        && !papers.is_empty()
    {
        let size = pick_list(papers, selected, move |paper| {
            event(if offline {
                Message::OfflinePaper(paper)
            } else {
                Message::SelectPaper(paper)
            })
        })
        .placeholder(lang.pick("驱动默认", "Printer default"))
        .padding([6, 9])
        .text_size(theme::TEXT_CHROME)
        .width(Fill)
        .style(move |_, _| pick_list::Style {
            text_color: p.text,
            placeholder_color: p.muted,
            handle_color: p.muted,
            background: p.raised.into(),
            border: iced::border::rounded(p.radii().control)
                .width(1)
                .color(p.border),
        });
        settings = settings.push(
            row![
                text(if offline {
                    lang.pick("排版 PDF 纸张", "Layout PDF paper")
                } else {
                    lang.pick("纸张尺寸", "Paper size")
                })
                .size(theme::TEXT_CHROME)
                .color(p.muted),
                size,
            ]
            .align_y(Center)
            .spacing(12),
        );
    }
    settings = settings
        .push(copies(state, p, lang))
        .push(
            row![
                check(
                    lang.pick("灰度打印", "Grayscale"),
                    appearance.grayscale,
                    enabled,
                    move |grayscale| Message::Appearance(Appearance {
                        grayscale,
                        ..appearance
                    })
                ),
                check(
                    lang.pick("节省墨水 / 墨粉", "Save ink / toner"),
                    appearance.save_ink,
                    enabled,
                    move |save_ink| Message::Appearance(Appearance {
                        save_ink,
                        ..appearance
                    })
                ),
            ]
            .spacing(22),
        )
        .push(rule(p))
        .push(
            row![
                dimension_label(
                    lang.pick("页面范围", "Pages"),
                    count_note(lang, state.pages().len()),
                    p
                ),
                check(
                    lang.pick("逆序", "Reverse"),
                    state.reverse,
                    enabled,
                    Message::Reverse
                ),
            ]
            .align_y(Center)
            .spacing(18),
        )
        .push(scope_control(state, p, lang));
    if !state.from_organizer.is_empty() {
        let count = state.from_organizer.len();
        let label = match lang {
            Language::Zh => format!("使用整理视图选中的 {count} 页"),
            Language::En => format!("Use {count} selected organizer pages"),
        };
        settings = settings.push(
            button(text(label).size(theme::TEXT_CHROME))
                .padding([3, 6])
                .on_press_maybe(
                    enabled.then_some(event(Message::Range(format_range(&state.from_organizer)))),
                )
                .style(move |_, status| theme::ghost_button(p, status, false)),
        );
    }
    if state.scope == Scope::Range {
        settings = settings
            .push(
                text_input(range_hint(lang), &state.range)
                    .on_input_maybe(enabled.then_some(|value| event(Message::Range(value))))
                    .padding([7, 9])
                    .size(theme::TEXT_CHROME)
                    .style(move |_, status| theme::input(p, status)),
            )
            .push(options(
                p,
                enabled,
                state.subset,
                &[
                    (Subset::All, lang.pick("范围内全部", "All in range")),
                    (Subset::Odd, lang.pick("仅奇数页", "Odd only")),
                    (Subset::Even, lang.pick("仅偶数页", "Even only")),
                ],
                Message::Subset,
            ));
    }
    settings = settings
        .push(rule(p))
        .push(note(
            lang.pick("页面大小和排版", "Page sizing and handling"),
            p,
        ))
        .push(options(
            p,
            enabled,
            layout.mode,
            &[
                (Mode::Size, lang.pick("大小", "Size")),
                (Mode::Poster, lang.pick("海报", "Poster")),
                (Mode::Multiple, lang.pick("多页", "Multiple")),
                (Mode::Booklet, lang.pick("小册子", "Booklet")),
            ],
            |mode| Message::Layout(Layout { mode, ..layout }),
        ))
        .push(mode_options(state, p, lang))
        .push(rule(p))
        .push(note(lang.pick("纸张方向", "Paper orientation"), p))
        .push(options(
            p,
            enabled,
            state.orientation,
            &[
                (Orientation::Auto, lang.pick("自动", "Auto")),
                (Orientation::Portrait, lang.pick("纵向", "Portrait")),
                (Orientation::Landscape, lang.pick("横向", "Landscape")),
            ],
            Message::Orientation,
        ))
        .push(check(
            lang.pick("自动旋转页面以匹配纸张", "Auto-rotate pages to fit"),
            layout.auto_rotate,
            enabled,
            move |auto_rotate| {
                Message::Layout(Layout {
                    auto_rotate,
                    ..layout
                })
            },
        ));

    if matches!(layout.mode, Mode::Size | Mode::Multiple) {
        settings = settings
            .push(note(lang.pick("双面打印", "Two-sided"), p))
            .push(segment(
                [
                    (Duplex::Simplex, lang.pick("单面", "Single")),
                    (Duplex::LongEdge, lang.pick("长边翻转", "Long edge")),
                    (Duplex::ShortEdge, lang.pick("短边翻转", "Short edge")),
                ]
                .into_iter()
                .map(|(duplex, name)| {
                    choice(
                        name,
                        duplex == state.output_duplex(),
                        enabled && (duplex == Duplex::Simplex || state.can_duplex()),
                        event(Message::Duplex(duplex)),
                        p,
                    )
                })
                .collect(),
                p,
            ));
        if !state.can_duplex() && matches!(state.device, Some(Ok(_))) {
            settings = settings.push(note(
                lang.pick(
                    "此打印机不支持自动双面打印。",
                    "This printer does not support automatic duplex.",
                ),
                p,
            ));
        }
    }
    settings = settings
        .push(rule(p))
        .push(
            row![
                note(lang.pick("打印内容", "Print content"), p),
                button(
                    text(lang.pick("注释小结…", "Summarize comments…")).size(theme::TEXT_CHROME)
                )
                .padding([2, 0])
                .on_press_maybe(
                    (enabled && state.plan.is_some()).then_some(event(Message::SaveComments))
                )
                .style(move |_, status| theme::ghost_button(p, status, false)),
            ]
            .align_y(Center),
        )
        .push(options(
            p,
            enabled,
            appearance.annotations,
            &[
                (true, lang.pick("文档和标注", "Document and markups")),
                (false, lang.pick("仅文档", "Document only")),
            ],
            |annotations| {
                Message::Appearance(Appearance {
                    annotations,
                    ..appearance
                })
            },
        ))
        .push(check(
            lang.pick("按图像打印", "Print as image"),
            appearance.image_dpi.is_some(),
            enabled,
            move |on| {
                Message::Appearance(Appearance {
                    image_dpi: on.then_some(300),
                    ..appearance
                })
            },
        ));
    if let Some(dpi) = appearance.image_dpi {
        settings = settings.push(options(
            p,
            enabled,
            dpi,
            &[(150, "150 DPI"), (300, "300 DPI"), (600, "600 DPI")],
            |dpi| {
                Message::Appearance(Appearance {
                    image_dpi: Some(dpi),
                    ..appearance
                })
            },
        ));
    } else if appearance.grayscale || appearance.save_ink {
        settings = settings.push(note(
            lang.pick(
                "灰度或省墨模式以 300 DPI 渲染。",
                "Grayscale and ink saving use 300 DPI.",
            ),
            p,
        ));
    }
    settings
}

fn mode_options<'a>(state: &State, p: theme::Palette, lang: Language) -> Control<'a> {
    let l = state.layout;
    let enabled = !state.busy();
    let mut group = Column::new().spacing(10).width(Fill);
    match l.mode {
        Mode::Size => {
            group = group.push(options(
                p,
                enabled,
                l.scale,
                &[
                    (Scale::Fit, lang.pick("适合", "Fit")),
                    (Scale::Actual, lang.pick("实际大小", "Actual")),
                    (Scale::Shrink, lang.pick("缩小大页", "Shrink")),
                    (Scale::Custom, lang.pick("自定义", "Custom")),
                ],
                |scale| Message::Layout(Layout { scale, ..l }),
            ));
            if l.scale == Scale::Custom {
                group = group.push(
                    row![
                        note(lang.pick("缩放比例", "Scale"), p),
                        number(state, Number::Percent, "100", p),
                        text("%").size(theme::TEXT_CHROME),
                    ]
                    .align_y(Center)
                    .spacing(6),
                );
            }
            group = group.push(check(
                lang.pick("居中打印", "Center on paper"),
                l.center,
                enabled,
                move |center| Message::Layout(Layout { center, ..l }),
            ));
        }
        Mode::Multiple => {
            group = group
                .push(note(lang.pick("每张纸打印的页数", "Pages per sheet"), p))
                .push(options(
                    p,
                    enabled,
                    (!state.custom_grid).then_some((l.columns, l.rows)),
                    &[
                        (Some((2, 1)), "2"),
                        (Some((2, 2)), "4"),
                        (Some((3, 2)), "6"),
                        (Some((3, 3)), "9"),
                        (Some((4, 4)), "16"),
                        (None, lang.pick("自定", "More")),
                    ],
                    Message::Grid,
                ));
            if state.custom_grid {
                group = group.push(
                    row![
                        note(lang.pick("列 × 行", "Columns × rows"), p),
                        number(state, Number::Columns, "2", p),
                        text("×").size(theme::TEXT_CHROME),
                        number(state, Number::Rows, "1", p),
                    ]
                    .spacing(8)
                    .align_y(Center),
                );
            }
            group = group
                .push(note(lang.pick("页面顺序", "Page order"), p))
                .push(options(
                    p,
                    enabled,
                    l.order,
                    &[
                        (Order::Across, lang.pick("横向", "Across")),
                        (Order::AcrossReverse, lang.pick("横向反序", "Across ←")),
                        (Order::Down, lang.pick("纵向", "Down")),
                        (Order::DownReverse, lang.pick("纵向反序", "Down ←")),
                    ],
                    |order| Message::Layout(Layout { order, ..l }),
                ))
                .push(check(
                    lang.pick("打印页面边框", "Print page borders"),
                    l.border,
                    enabled,
                    move |border| Message::Layout(Layout { border, ..l }),
                ));
        }
        Mode::Poster => {
            group = group
                .push(
                    row![
                        note(lang.pick("拼贴比例", "Tile scale"), p),
                        number(state, Number::TileScale, "100", p),
                        text("%").size(theme::TEXT_CHROME),
                        space().width(10),
                        note(lang.pick("重叠", "Overlap"), p),
                        number(state, Number::Overlap, "5", p),
                        text("mm").size(theme::TEXT_CHROME),
                    ]
                    .spacing(6)
                    .align_y(Center),
                )
                .push(
                    row![
                        check(
                            lang.pick("裁剪标记", "Cut marks"),
                            l.cut_marks,
                            enabled,
                            move |cut_marks| Message::Layout(Layout { cut_marks, ..l })
                        ),
                        check(
                            lang.pick("标签", "Labels"),
                            l.labels,
                            enabled,
                            move |labels| Message::Layout(Layout { labels, ..l })
                        ),
                    ]
                    .spacing(22),
                )
                .push(check(
                    lang.pick("仅拼贴大页面", "Tile only large pages"),
                    l.large_only,
                    enabled,
                    move |large_only| Message::Layout(Layout { large_only, ..l }),
                ));
        }
        Mode::Booklet => {
            group = group
                .push(options(
                    p,
                    enabled,
                    l.sides,
                    &[
                        (Sides::Both, lang.pick("正反两面", "Both sides")),
                        (Sides::Front, lang.pick("仅正面", "Front only")),
                        (Sides::Back, lang.pick("仅反面", "Back only")),
                    ],
                    |sides| Message::Layout(Layout { sides, ..l }),
                ))
                .push(options(
                    p,
                    enabled,
                    l.right_binding,
                    &[
                        (false, lang.pick("左侧装订", "Left binding")),
                        (true, lang.pick("右侧装订", "Right binding")),
                    ],
                    |right_binding| Message::Layout(Layout { right_binding, ..l }),
                ))
                .push(
                    row![
                        note(lang.pick("纸张范围", "Sheets"), p),
                        number(state, Number::First, "1", p),
                        text("–"),
                        number(
                            state,
                            Number::Last,
                            &state.pages().len().div_ceil(4).to_string(),
                            p
                        ),
                    ]
                    .spacing(8)
                    .align_y(Center),
                );
            let help = match state.output_duplex() {
                Duplex::ShortEdge => lang.pick(
                    "双面打印，沿短边翻转。",
                    "Prints duplex with short-edge flip.",
                ),
                Duplex::LongEdge => lang.pick(
                    "双面打印，沿长边翻转。",
                    "Prints duplex with long-edge flip.",
                ),
                Duplex::Simplex if l.sides == Sides::Both => lang.pick(
                    "当前打印机将单面输出。手动双面请分别打印正面和反面。",
                    "Single-sided printer. Print fronts and backs separately for manual duplex.",
                ),
                _ => lang.pick(
                    "手动双面时，请按打印机的进纸方向翻纸。",
                    "Reload the paper according to your printer’s feed direction.",
                ),
            };
            group = group.push(note(help, p));
        }
    }
    group.into()
}
