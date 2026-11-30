//! Windows three-capsule top chrome layout.

use iced::widget::{container, row, scrollable};
use iced::{Center, Element, Fill, Length, Padding};

use crate::app::{App, Message};

use super::{
    ACTION_WIDTH, CAPSULE_PADDING_X, CAPSULE_PADDING_Y, FILE_WIDTH, FULL_WIDTH, WIDE_ACTION_WIDTH,
    WINDOW_WIDTH, action_capsule, capsule, capsule_scroller, compact_capsule_width, drag_area,
    drag_space, file_capsule, read_tools, window_controls,
};

pub(super) fn view(app: &App, width: f32) -> Element<'_, Message> {
    let layout = app.top_chrome_layout_at(width);
    let edge = layout.top_edge;
    let height = layout.primary_height;
    let palette = app.palette;

    let content: Element<'_, Message> = if width < FULL_WIDTH {
        let read_width = compact_capsule_width(app, width);
        let inner_height = (height - CAPSULE_PADDING_Y * 2.0).max(1.0);
        let tools = container(read_tools(app, true, true))
            .width((read_width - CAPSULE_PADDING_X * 2.0).max(1.0))
            .height(inner_height)
            .align_y(Center);
        let scroll = scrollable(tools)
            .direction(scrollable::Direction::Horizontal(
                scrollable::Scrollbar::hidden(),
            ))
            .width(Fill)
            .height(inner_height)
            .style(move |_, status| capsule_scroller(palette, status));

        row![
            capsule(scroll, read_width, height, palette),
            drag_space(Fill, height),
            capsule(window_controls(app), WINDOW_WIDTH, height, palette),
        ]
        .align_y(Center)
        .into()
    } else {
        let action_width = if width >= 1560.0 {
            WIDE_ACTION_WIDTH
        } else {
            ACTION_WIDTH
        };
        row![
            capsule(file_capsule(app), FILE_WIDTH, height, palette),
            drag_space(Fill, height),
            capsule(
                read_tools(app, false, true),
                Length::Shrink,
                height,
                palette
            ),
            drag_space(Fill, height),
            capsule(
                action_capsule(app, width >= 1560.0),
                action_width,
                height,
                palette,
            ),
        ]
        .align_y(Center)
        .into()
    };

    let panel = container(content)
        .width(Fill)
        .height(layout.chrome_box_height())
        .padding(Padding {
            top: edge,
            right: edge,
            bottom: 0.0,
            left: edge,
        });

    drag_area(panel)
}
