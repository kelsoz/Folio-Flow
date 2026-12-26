use super::*;
use iced::widget::Column;

const CHANGELOG: &str = include_str!("../../../CHANGELOG.md");

struct Release<'a> {
    version: &'a str,
    lines: Vec<&'a str>,
}

/// The repository changelog has one level-two section per release and
/// level-three language headings. Render only the selected language.
fn releases(raw: &str, lang: Language) -> Vec<Release<'_>> {
    raw.split("\n## ")
        .skip(1)
        .filter_map(|part| {
            let (version, body) = part.split_once('\n')?;
            let mut visible = false;
            let mut lines = Vec::new();
            for line in body.lines() {
                let line = line.trim();
                match line {
                    "### 中文" => visible = lang == Language::Zh,
                    "### English" => visible = lang == Language::En,
                    _ if visible && !line.is_empty() => lines.push(line),
                    _ => {}
                }
            }
            (!lines.is_empty()).then_some(Release {
                version: version.trim(),
                lines,
            })
        })
        .collect()
}

/// Display the controlled Markdown's inline labels without exposing raw
/// formatting or sending the user to an external page.
fn inline_text(line: &str) -> String {
    let mut text = line.replace("**", "").replace('`', "");
    while let Some(middle) = text.find("](") {
        let Some(start) = text[..middle].rfind('[') else {
            break;
        };
        let Some(end) = text[middle + 2..].find(')') else {
            break;
        };
        let label = text[start + 1..middle].to_owned();
        text.replace_range(start..middle + 3 + end, &label);
    }
    text
}

pub(super) fn view<'a>(
    app: &'a App,
    mut content: Column<'a, AppMessage>,
) -> Column<'a, AppMessage> {
    let p = app.palette;
    let lang = app.language;
    content = content.push(
        row![
            secondary_button(
                p,
                lang.pick("‹ 返回关于", "‹ Back to About"),
                AppMessage::ShowAbout,
            )
            .padding(0),
            space().width(Fill),
            secondary_button(
                p,
                lang.pick("下载新版 ↗", "Download new version ↗"),
                AppMessage::OpenProject(true),
            ),
        ]
        .align_y(Center),
    );
    for release in releases(CHANGELOG, lang) {
        let version = release.version;
        content = content.push(rule(p)).push(
            text(version)
                .size(22)
                .font(super::super::strong())
                .color(p.text),
        );
        let mut body = Column::new().spacing(10).width(Fill);
        for line in release.lines {
            if let Some(heading) = line.strip_prefix("#### ") {
                body = body.push(
                    text(inline_text(heading))
                        .font(super::super::strong())
                        .size(theme::TEXT_UI)
                        .color(p.text),
                );
            } else if let Some(bullet) = line.strip_prefix("- ") {
                body = body.push(
                    row![
                        text("•").size(theme::TEXT_UI).color(p.muted),
                        text(inline_text(bullet))
                            .size(theme::TEXT_UI)
                            .line_height(1.5)
                            .color(p.text)
                            .width(Fill)
                    ]
                    .spacing(10),
                );
            } else {
                body = body.push(
                    text(inline_text(line))
                        .size(theme::TEXT_UI)
                        .line_height(1.5)
                        .color(p.text)
                        .width(Fill),
                );
            }
        }
        content = content.push(body);
    }
    content.push(rule(p)).push(
        row![
            space().width(Fill),
            primary_button(
                p,
                lang.pick("完成", "Done"),
                AppMessage::Dialog(Message::Close)
            )
        ]
        .align_y(Center),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_changelog_contains_localized_current_and_historical_versions() {
        for lang in [Language::Zh, Language::En] {
            let releases = releases(CHANGELOG, lang);
            assert!(
                releases
                    .iter()
                    .any(|release| release.version == env!("CARGO_PKG_VERSION"))
            );
            assert!(releases.iter().any(|release| release.version == "0.3.9"));
            assert!(releases.iter().all(|release| !release.lines.is_empty()));
        }
        assert_eq!(
            inline_text("**Title:** [#65](https://example.test/pull/65)"),
            "Title: #65"
        );
    }

    #[test]
    fn about_release_notes_opens_local_dialog() {
        let (mut app, _) = App::boot(crate::app::Options::default());
        let _ = app.update(AppMessage::ShowAbout);
        app.dialog_motion = crate::motion::Tween::new(1.0);
        let size = iced::Size::new(1360.0, 870.0);
        let mut ui = iced_test::Simulator::with_size(
            iced::Settings::default(),
            size,
            crate::ui::view_at(&app, size),
        );
        ui.click("更新说明").unwrap();
        let messages: Vec<_> = ui.into_messages().collect();
        assert!(
            messages
                .iter()
                .any(|m| matches!(m, AppMessage::ShowChangelog))
        );
        assert!(
            !messages
                .iter()
                .any(|m| matches!(m, AppMessage::OpenProject(_)))
        );
        let _ = app.update(AppMessage::ShowChangelog);
        assert_eq!(app.dialog.as_ref().map(|d| d.kind), Some(Kind::Changelog));
    }
}
