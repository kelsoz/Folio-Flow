//! Password prompt dialog for encrypted PDFs.

use iced::widget::{Column, button, row, space, text, text_input};
use iced::{Center, Fill};

use crate::app::{App, Message as AppMessage};

use super::{Message, PasswordState, State, note, rule, secondary_button, theme};

pub(super) fn view_password<'a>(
    app: &'a App,
    state: &'a State,
    content: Column<'a, AppMessage>,
) -> Column<'a, AppMessage> {
    let p = app.palette;
    let lang = app.language;
    let Some(pw) = state.password.as_ref() else {
        return content;
    };
    let name = pw
        .path
        .file_name()
        .map(|file| file.to_string_lossy().into_owned())
        .unwrap_or_default();
    let can_submit = !pw.value.is_empty();

    let mut body = content.push(note(
        if name.is_empty() {
            lang.pick(
                "此文档受密码保护，请输入打开密码。",
                "This document is password-protected. Enter the password to open it.",
            )
            .to_owned()
        } else {
            match lang {
                crate::i18n::Language::Zh => {
                    format!("「{name}」受密码保护，请输入打开密码。")
                }
                crate::i18n::Language::En => {
                    format!("“{name}” is password-protected. Enter the password to open it.")
                }
            }
        },
        p,
    ));

    let input = text_input(lang.pick("请输入密码", "Password"), &pw.value)
        .id(PasswordState::FIELD)
        .secure(true)
        .size(theme::TEXT_UI)
        .padding([8, 12])
        .width(Fill)
        .on_input(|value| AppMessage::Dialog(Message::Password(super::PasswordInput(value))))
        .on_submit(AppMessage::Dialog(Message::SubmitPassword))
        .style(move |_, status| theme::input(p, status));

    body = body.push(note(
        lang.pick(
            "解锁将在内存中移除密码保护，打开不会修改原件。随后保存的 PDF 不再受密码保护。仅在有权移除保护时继续。",
            "Unlocking removes password protection in memory; opening leaves the original unchanged. Saved PDFs will no longer be password-protected. Continue only if authorized.",
        ).to_owned(),
        p,
    )).push(input);

    let error: iced::Element<'_, AppMessage> = if pw.wrong_password {
        text(lang.pick(
            "密码不正确，请重试。",
            "Incorrect password. Please try again.",
        ))
        .size(theme::TEXT_CHROME)
        .color(p.danger)
        .into()
    } else {
        space().height(0).into()
    };
    body = body.push(error);

    body.push(rule(p)).push(
        row![
            space().width(Fill),
            secondary_button(
                p,
                lang.pick("取消", "Cancel"),
                AppMessage::Dialog(Message::Close),
            ),
            super::super::tactile::press_bounce(
                button(
                    text(lang.pick("解锁", "Unlock"))
                        .size(theme::TEXT_CHROME)
                        .font(super::super::strong()),
                )
                .padding([8, 16])
                .on_press_maybe(can_submit.then_some(AppMessage::Dialog(Message::SubmitPassword)))
                .style(move |_, status| theme::primary_button(p, status)),
            ),
        ]
        .spacing(8)
        .align_y(Center),
    )
}
