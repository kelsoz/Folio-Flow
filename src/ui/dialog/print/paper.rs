//! Physical-side preview, followed by the existing clickable source thumbnails.
use super::*;
use crate::engine::print::layout::PT_PER_MM;
use crate::ui::icon::Icon;
use iced::widget::{column, image, slider};

pub(super) fn view<'a>(
    app: &'a App,
    state: &'a State,
    pages: &[u32],
    height: f32,
) -> Element<'a, AppMessage> {
    let p = app.palette;
    let lang = app.language;
    let enabled = !state.busy();
    let paper = state.paper();
    let count = state.plan.as_ref().map_or(0, |plan| plan.count);
    let sheets = if state.output_duplex() == Duplex::Simplex {
        count
    } else {
        count.div_ceil(2)
    };
    let sheets = u64::from(sheets) * u64::from(state.copies);
    let summary = match lang {
        Language::Zh if state.copies > 1 => format!("每份 {count} 面 · 共用纸 {sheets} 张"),
        Language::En if state.copies > 1 => format!("{count} sides/copy · {sheets} sheets total"),
        Language::Zh => format!("共 {count} 面 · 用纸 {sheets} 张"),
        Language::En => format!("{count} sides · {sheets} sheets"),
    };
    let dimensions = format!(
        "{:.0} × {:.0} mm",
        paper.width / PT_PER_MM,
        paper.height / PT_PER_MM
    );
    let dimensions = if matches!(state.device, Some(Ok(_))) {
        dimensions
    } else {
        format!("{} · {dimensions}", lang.pick("估算", "Estimate"))
    };
    let title = row![
        text(lang.pick("打印预览", "Print preview"))
            .font(crate::ui::strong())
            .size(theme::TEXT_CHROME)
            .color(p.text),
        space().width(Fill),
        text(dimensions).size(theme::TEXT_CAPTION).color(p.muted),
    ]
    .align_y(Center);
    let surface: Element<'a, AppMessage> =
        if let Some(error) = state.validation.as_ref().or(state.preview_error.as_ref()) {
            text(error).size(theme::TEXT_CHROME).color(p.danger).into()
        } else if let Some(handle) = &state.image {
            image(handle.clone())
                .width(Fill)
                .height(Fill)
                .content_fit(iced::ContentFit::Contain)
                .into()
        } else {
            text(lang.pick("正在生成预览…", "Preparing preview…"))
                .size(theme::TEXT_CHROME)
                .color(p.muted)
                .into()
        };
    let picture = container(surface)
        .center(Fill)
        .padding(16)
        .style(move |_| container::Style {
            background: Some(p.raised.into()),
            border: iced::border::rounded(p.radii().card)
                .width(1)
                .color(p.border),
            ..Default::default()
        });
    let side = state.plan.as_ref().and_then(|plan| plan.side(state.side));
    let caption = side
        .as_ref()
        .map(|side| {
            if let Some(label) = &side.label {
                return format!("{} {label}", lang.pick("海报", "Poster"));
            }
            let numbers = side.items.iter().map(|item| item.page).collect::<Vec<_>>();
            if numbers.is_empty() {
                return lang.pick("留白", "Blank side").to_string();
            }
            let range = if numbers.len() > 6 && state.reverse {
                format!("{} → {}", numbers[0] + 1, numbers[numbers.len() - 1] + 1)
            } else {
                format_range(&numbers)
            };
            format!("{} {range}", lang.pick("原页码", "Pages"))
        })
        .unwrap_or_default();
    let button_step = move |icon: Icon, message: Option<Message>| {
        let active = enabled && message.is_some();
        button(icon.view(15.0, if active { p.text } else { p.faint }))
            .padding(5)
            .on_press_maybe(message.filter(|_| enabled).map(event))
            .style(move |_, status| theme::ghost_button(p, status, false))
    };
    let index = state.side;
    let mut pager = row![
        button_step(Icon::ArrowLeft, index.checked_sub(1).map(Message::Side)),
        text(if count == 0 {
            "–".to_owned()
        } else {
            format!("{} / {count}", index + 1)
        })
        .color(p.text)
        .size(theme::TEXT_CAPTION),
    ]
    .align_y(Center)
    .spacing(8);
    if count > 1 {
        pager = pager.push(
            slider(0..=count - 1, index, |n| event(Message::Side(n)))
                .width(Fill)
                .height(18)
                .style(move |_, status| theme::slider(p, status)),
        );
    } else {
        pager = pager.push(space().width(Fill));
    }
    pager = pager.push(button_step(
        Icon::ArrowRight,
        (index + 1 < count).then_some(Message::Side(index + 1)),
    ));
    let details = row![
        text(caption)
            .color(p.muted)
            .size(theme::TEXT_CAPTION)
            .width(Fill),
        text(summary).color(p.muted).size(theme::TEXT_CAPTION),
    ]
    .align_y(Center)
    .spacing(8);
    let mut header = row![
        text(lang.pick("点击缩略图选页", "Click thumbnails to select pages"))
            .size(theme::TEXT_CAPTION)
            .color(p.muted),
        space().width(Fill)
    ]
    .align_y(Center)
    .spacing(6);
    if state.page_count > PREVIEW_PAGE_LIMIT {
        let group = state.preview_pages();
        header = header
            .push(button_step(
                Icon::ArrowLeft,
                group
                    .start
                    .checked_sub(PREVIEW_PAGE_LIMIT)
                    .map(Message::PreviewStart),
            ))
            .push(
                text(format!(
                    "{}–{} / {}",
                    group.start + 1,
                    group.end,
                    state.page_count
                ))
                .size(theme::TEXT_CAPTION)
                .color(p.muted),
            )
            .push(button_step(
                Icon::ArrowRight,
                (group.end < state.page_count).then_some(Message::PreviewStart(group.end)),
            ));
    }
    column![
        title,
        picture,
        pager,
        details,
        header,
        preview(
            app,
            state,
            pages,
            p,
            if height < 380.0 { 90.0 } else { 120.0 }
        ),
    ]
    .spacing(9)
    .width(Fill)
    .height(height)
    .into()
}
