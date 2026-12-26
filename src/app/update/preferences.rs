//! Menus, recent files, theme, language, preferences, and system integration.

use std::path::{Path, PathBuf};

use super::super::*;

impl App {
    /// Ordinary clicks retain their original commands. Alt only changes the
    /// explicitly selected preference, not all of the current document's state.
    pub(super) fn handle_toolbar_click(&mut self, control: ToolbarControl) -> Task<Message> {
        let normal = match control {
            ToolbarControl::Sidebar => Message::ToggleSidebar,
            ToolbarControl::Reader => Message::SetReadingLayout(false),
            ToolbarControl::DoublePage => Message::SetReadingLayout(true),
            ToolbarControl::Organizer => Message::SetView(ViewMode::Organizer),
            ToolbarControl::Zoom => Message::ZoomReset,
            ToolbarControl::FitWidth => Message::Fit(Fit::Width),
            ToolbarControl::FitPage => Message::Fit(Fit::Page),
            ToolbarControl::Grid => {
                Message::Organizer(organizer::Message::GridSize(organizer::DEFAULT_TRACK))
            }
            _ => return Task::none(),
        };
        if !self.modifiers.alt()
            || self.presenting()
            || self.document().is_none()
            || self.tab.opening.is_some()
        {
            return self.handle(normal);
        }

        use crate::preferences::{DefaultLayout as Layout, DefaultZoom as Zoom};
        let mut defaults = self.latest_reading_defaults();
        match control {
            ToolbarControl::Sidebar => {
                // Organizer hides the reader sidebar; edit its latent setting
                // rather than accidentally saving the forced hidden state.
                if self.tab.view_mode == ViewMode::Organizer {
                    self.tab.reader_sidebar_open = !self.tab.reader_sidebar_open;
                    defaults.sidebar_open = Some(self.tab.reader_sidebar_open);
                } else {
                    self.handle_toggle_sidebar();
                    self.tab.reader_sidebar_open = self.sidebar.open;
                    defaults.sidebar_open = Some(self.sidebar.open);
                }
            }
            ToolbarControl::Reader | ToolbarControl::DoublePage | ToolbarControl::Organizer => {
                defaults.layout = Some(match control {
                    ToolbarControl::Reader => Layout::Single,
                    ToolbarControl::DoublePage => Layout::Double,
                    _ => Layout::Organizer,
                });
                let _ = self.handle(normal);
            }
            ToolbarControl::FitWidth | ToolbarControl::FitPage => {
                // Clicking an already-active fit normally toggles it off; Alt
                // must deliberately select the requested fit instead.
                let (fit, zoom) = if control == ToolbarControl::FitWidth {
                    (Fit::Width, Zoom::FitWidth)
                } else {
                    (Fit::Page, Zoom::FitPage)
                };
                self.animate_viewer_transition(|viewer| viewer.set_fit(fit));
                defaults.zoom = Some(zoom);
            }
            ToolbarControl::Zoom => {
                let zoom = self.tab.viewer.zoom();
                self.tab.viewer.zoom_to(zoom, None);
                defaults.zoom = Some(Zoom::Manual(zoom));
            }
            ToolbarControl::Grid => defaults.organizer_track = Some(self.tab.organizer.track),
            _ => return Task::none(),
        }
        self.persist_reading_defaults(defaults);
        Task::none()
    }

    pub(super) fn handle_toolbar_slider_released(&mut self, control: ToolbarControl) {
        if !self.modifiers.alt()
            || self.presenting()
            || self.document().is_none()
            || self.tab.opening.is_some()
        {
            return;
        }
        let mut defaults = self.latest_reading_defaults();
        match control {
            ToolbarControl::Zoom if self.tab.view_mode == ViewMode::Reader => {
                let zoom = self.tab.viewer.zoom();
                self.tab.viewer.zoom_to(zoom, None);
                defaults.zoom = Some(DefaultZoom::Manual(zoom));
            }
            ToolbarControl::Grid if self.tab.view_mode == ViewMode::Organizer => {
                defaults.organizer_track = Some(self.tab.organizer.track);
            }
            _ => return,
        }
        self.persist_reading_defaults(defaults);
    }

    fn latest_reading_defaults(&self) -> ReadingDefaults {
        if cfg!(test) {
            self.reading_defaults
        } else {
            crate::preferences::load_reading_defaults()
        }
    }

    fn persist_reading_defaults(&mut self, defaults: ReadingDefaults) {
        // Merge above against the current on-disk preferences so another window
        // changing a different item is never overwritten by stale window state.
        if !cfg!(test)
            && let Err(error) = crate::preferences::save_reading_defaults(defaults)
        {
            self.notify(
                format!(
                    "{}: {error}",
                    self.language
                        .pick("保存默认设置失败", "Could not save default")
                ),
                Tone::Error,
            );
            return;
        }
        self.reading_defaults = defaults;
        self.notify(
            self.language
                .pick("已设为新文档默认设置", "Saved as default for new documents"),
            Tone::Info,
        );
    }

    pub(super) fn handle_toggle_more(&mut self) {
        self.more_open = !self.more_open;
        self.recent_menu_open = false;
        if self.more_open {
            self.can_merge_windows = self.sibling_windows
                || (self.window_rt.process_entry
                    && !cfg!(test)
                    && crate::instance::has_other_live_windows());
        }
    }

    pub(super) fn handle_clear_recent_files(&mut self) {
        self.recent_files.clear();
        if self
            .recent_hover
            .as_ref()
            .is_some_and(|hovered| !self.is_recent_pinned(hovered))
        {
            self.recent_hover = None;
        }
        self.recent_menu_open = false;
        if !cfg!(test) {
            let _ = crate::preferences::save_recent_files(&self.recent_files);
        }
    }

    pub(super) fn handle_toggle_recent_pin(&mut self, path: PathBuf) {
        if self.is_recent_pinned(&path) {
            crate::preferences::unpin_recent_file(
                &mut self.recent_files,
                &mut self.pinned_files,
                &path,
            );
        } else {
            crate::preferences::pin_recent_file(
                &mut self.recent_files,
                &mut self.pinned_files,
                path,
            );
        }
        self.save_recent_lists();
    }

    pub(super) fn handle_remove_recent(&mut self, path: PathBuf) {
        self.remove_recent(&path);
        if self
            .recent_hover
            .as_ref()
            .is_some_and(|hovered| same_recent(hovered, &path))
        {
            self.recent_hover = None;
        }
    }

    pub(super) fn handle_recent_card_hover(&mut self, path: PathBuf, hovered: bool) {
        if hovered {
            self.recent_hover = Some(path);
        } else if self
            .recent_hover
            .as_ref()
            .is_some_and(|current| same_recent(current, &path))
        {
            self.recent_hover = None;
        }
    }

    pub(super) fn handle_set_chrome_style(&mut self, style: theme::ChromeStyle) -> Task<Message> {
        if self.chrome_style == style && self.hidden.chrome == Some(style) {
            return Task::none();
        }
        self.chrome_style = style;
        self.hidden.chrome = Some(style);
        self.palette = resolve_palette(
            self.theme_mode,
            self.system_theme_light,
            self.chrome_style,
            self.hidden.accent,
        );
        let top_layout = self.top_chrome_layout();
        self.sidebar.height = (self.window_size.height
            - top_layout.sidebar_top
            - theme::sidebar_bottom_for(self.chrome_style)
            - sidebar::header_height(self.chrome_style)
            - sidebar::footer_height())
        .max(0.0);
        let insets = self.reader_insets_at(self.window_size.width);
        self.tab.viewer.set_viewport(Size::new(
            (self.window_size.width - insets.left - insets.right).max(1.0),
            (self.window_size.height - insets.top - insets.bottom).max(1.0),
        ));
        if !cfg!(test) {
            let _ = crate::preferences::save_hidden_preferences(self.hidden);
        }
        self.sync();
        native_window::shape_window_task(
            self.window_rt.id,
            self.window_rt.process_entry,
            native_window::window_border_color(self.palette),
            native_window::window_canvas_color(self.palette),
            self.palette.is_dark,
        )
    }

    pub(super) fn handle_set_font_rendering(&mut self, rendering: FontRendering) {
        if self.hidden.font_rendering == rendering {
            return;
        }
        let next = HiddenPreferences {
            font_rendering: rendering,
            ..self.hidden
        };
        if self.store_advanced_preferences(next) {
            self.tab.set_font_rendering(rendering);
            self.edit_animation = None;
            self.view_transition = None;
            self.sync();
        }
    }

    pub(super) fn handle_set_wheel_behavior(&mut self, behavior: WheelBehavior) {
        if self.hidden.wheel_behavior == behavior {
            return;
        }
        self.hidden.wheel_behavior = behavior;
        self.sync_wheel_zoom();
        if !cfg!(test) {
            let _ = crate::preferences::save_hidden_preferences(self.hidden);
        }
    }

    pub(super) fn handle_set_left_button(&mut self, habit: crate::preferences::LeftButtonHabit) {
        if self.left_button == habit {
            return;
        }
        self.left_button = habit;
        if !cfg!(test) {
            let _ = crate::preferences::save_left_button(habit);
        }
    }

    pub(super) fn handle_set_single_page_wheel(&mut self, behavior: WheelBehavior) {
        if self.single_page_wheel == behavior {
            return;
        }
        self.single_page_wheel = behavior;
        self.sync_wheel_zoom();
        if !cfg!(test) {
            let _ = crate::preferences::save_single_page_wheel(behavior);
        }
    }

    pub(crate) fn sync_wheel_zoom(&mut self) {
        let tab = &mut *self.tab;
        tab.viewer
            .set_wheel_zoom_default(crate::preferences::wheel_zooms_by_default(
                tab.viewer.page_count(),
                self.single_page_wheel,
                self.hidden.wheel_behavior,
            ));
    }

    pub(super) fn copy_document_path(&mut self) -> Task<Message> {
        let Some(path) = self.tab.document_path() else {
            return Task::none();
        };
        let path = std::path::absolute(path).unwrap_or_else(|_| path.to_owned());
        self.notify(
            self.language.pick("已复制文件路径", "Copied file path"),
            Tone::Info,
        );
        iced::clipboard::write(path.display().to_string())
    }

    fn store_advanced_preferences(&mut self, next: HiddenPreferences) -> bool {
        if !cfg!(test)
            && let Err(error) = crate::preferences::save_hidden_preferences(next)
        {
            self.notify(
                format!(
                    "{}: {error}",
                    self.language
                        .pick("无法保存设置", "Unable to save settings")
                ),
                Tone::Error,
            );
            return false;
        }
        self.hidden = next;
        true
    }

    pub(super) fn handle_toggle_page_night_mode(&mut self) {
        let next = HiddenPreferences {
            page_night_mode: !self.hidden.page_night_mode,
            ..self.hidden
        };
        if self.store_advanced_preferences(next) {
            self.sync_page_night_mode();
        }
    }

    fn sync_page_night_mode(&mut self) {
        let enabled = self.hidden.page_night_mode && self.palette.is_dark;
        if self.tab.viewer.page_night_mode() != enabled {
            self.tab.set_page_night_mode(enabled);
            self.edit_animation = None;
            self.view_transition = None;
            self.sync();
        }
    }

    pub(super) fn handle_toggle_high_zoom(&mut self) {
        let next = HiddenPreferences {
            high_zoom: !self.hidden.high_zoom,
            ..self.hidden
        };
        if self.store_advanced_preferences(next) {
            self.tab
                .set_reader_options(self.hidden.high_zoom, self.hidden.scroll_inertia);
            self.sync();
        }
    }

    pub(super) fn handle_toggle_scroll_inertia(&mut self) -> Task<Message> {
        let next = HiddenPreferences {
            scroll_inertia: !self.hidden.scroll_inertia,
            ..self.hidden
        };
        if self.store_advanced_preferences(next) {
            self.apply_reader_options()
        } else {
            Task::none()
        }
    }

    fn apply_reader_options(&mut self) -> Task<Message> {
        self.tab
            .set_reader_options(self.hidden.high_zoom, self.hidden.scroll_inertia);
        self.sync();
        if !self.hidden.scroll_inertia {
            let tab = &*self.tab;
            self.sidebar
                .stop_scroll_immediately(&tab.order, &tab.viewer_order)
        } else {
            Task::none()
        }
    }

    pub(super) fn handle_toggle_portable_mode(&mut self) {
        if !cfg!(windows) {
            return;
        }
        let next = !self.portable_mode_requested;
        if !cfg!(test)
            && let Err(error) = crate::preferences::request_portable_mode(next)
        {
            self.notify(
                format!(
                    "{}: {error}",
                    self.language
                        .pick("无法切换便携模式", "Unable to change portable mode")
                ),
                Tone::Error,
            );
            return;
        }
        self.portable_mode_requested = next;
        if next != crate::preferences::portable_mode_active() {
            self.notify(
                self.language.pick(
                    "已保存。关闭全部 Folio Flow 窗口并重新启动后生效",
                    "Saved. Close all Folio Flow windows and restart to apply",
                ),
                Tone::Info,
            );
        } else {
            self.notify(
                self.language.pick(
                    "已恢复当前存储模式",
                    "Restored the storage mode currently in use",
                ),
                Tone::Info,
            );
        }
    }

    /// Keep any already-open windows in the same process on the same advanced
    /// settings; the originating window has already persisted the change.
    pub(in crate::app) fn sync_advanced_preferences(
        &mut self,
        source: HiddenPreferences,
        portable: bool,
    ) -> Task<Message> {
        let reader_changed = self.hidden.high_zoom != source.high_zoom
            || self.hidden.scroll_inertia != source.scroll_inertia;
        let font_changed = self.hidden.font_rendering != source.font_rendering;
        self.hidden.font_rendering = source.font_rendering;
        if font_changed {
            self.tab.set_font_rendering(source.font_rendering);
            self.edit_animation = None;
            self.view_transition = None;
            self.sync();
        }
        self.hidden.high_zoom = source.high_zoom;
        self.hidden.scroll_inertia = source.scroll_inertia;
        self.hidden.vrr_compat = source.vrr_compat;
        self.hidden.page_night_mode = source.page_night_mode;
        self.sync_page_night_mode();
        self.portable_mode_requested = portable;
        if reader_changed {
            self.apply_reader_options()
        } else {
            Task::none()
        }
    }

    pub(super) fn handle_toggle_vrr_compat(&mut self) {
        if !cfg!(windows) {
            return;
        }
        let next = HiddenPreferences {
            vrr_compat: !self.hidden.vrr_compat,
            ..self.hidden
        };
        if !self.store_advanced_preferences(next) {
            return;
        }
        if self.hidden.vrr_compat != self.vrr_compat_active {
            self.notify(
                self.language.pick(
                    "已保存，重新启动 Folio Flow 后生效",
                    "Saved. Restart Folio Flow to apply",
                ),
                Tone::Info,
            );
        } else {
            self.notify(
                self.language.pick(
                    "已恢复当前运行设置",
                    "Restored the setting currently in use",
                ),
                Tone::Info,
            );
        }
    }

    pub(super) fn handle_set_accent_style(&mut self, accent: AccentStyle) {
        if self.hidden.accent == accent {
            return;
        }
        self.hidden.accent = accent;
        self.palette = resolve_palette(
            self.theme_mode,
            self.system_theme_light,
            self.chrome_style,
            self.hidden.accent,
        );
        if !cfg!(test) {
            let _ = crate::preferences::save_hidden_preferences(self.hidden);
        }
    }

    pub(super) fn handle_toggle_remember(&mut self) {
        let enabled = !self.remember_reading;
        match crate::preferences::save_remember(enabled) {
            Ok(()) => {
                self.remember_reading = enabled;
                self.tab.reading_suppressed = false;
            }
            Err(error) => self.notify(
                self.language.save_remember_error(&error.to_string()),
                Tone::Error,
            ),
        }
    }

    pub(super) fn handle_toggle_open_in_tabs(&mut self) {
        let enabled = !self.open_in_tabs;
        if cfg!(test) {
            self.open_in_tabs = enabled;
        } else {
            match crate::preferences::save_open_in_tabs(enabled) {
                Ok(()) => self.open_in_tabs = enabled,
                Err(error) => self.notify(
                    format!(
                        "{}{error}",
                        self.language
                            .pick("无法保存标签页设置：", "Could not save tab preference: ",)
                    ),
                    Tone::Error,
                ),
            }
        }
    }

    pub(super) fn handle_clear_reading(&mut self) {
        let empty = crate::reading::Store::default();
        if let Some(path) = &self.reading_path {
            match empty.save(path) {
                Ok(()) => {
                    self.reading_store = empty;
                    self.tab.reading_suppressed = true;
                    self.notify(
                        self.language
                            .pick("已清除阅读记录", "Reading history cleared"),
                        Tone::Info,
                    );
                }
                Err(error) => self.notify(
                    self.language.clear_reading_error(&error.to_string()),
                    Tone::Error,
                ),
            }
        }
    }

    pub(super) fn handle_open_project(&self, releases: bool) {
        if let Some(address) = web::Address::parse(if releases {
            "https://github.com/kelsoz/Folio-Flow/releases"
        } else {
            "https://github.com/kelsoz/Folio-Flow"
        }) {
            address.open();
        }
    }

    pub(super) fn handle_check_updates(&mut self) -> Task<Message> {
        let (channel, cmd) = if cfg!(windows) {
            (
                "Scoop",
                "scoop bucket add kelsoz https://github.com/kelsoz/scoop-bucket; scoop update; if ($?) { scoop install kelsoz/folio-flow; scoop update folio-flow }",
            )
        } else {
            (
                "Homebrew",
                "brew update && if brew list --cask folio-flow >/dev/null 2>&1; then brew upgrade --cask kelsoz/tap/folio-flow; else brew install --cask --force kelsoz/tap/folio-flow; fi",
            )
        };
        let notice = match self.language {
            Language::Zh => {
                format!(
                    "已复制 {channel} 更新命令，请在终端粘贴运行（未安装 {channel} 可在「更新说明」中选择「下载新版」）"
                )
            }
            Language::En => {
                format!(
                    "Copied {channel} update command — paste in Terminal (or choose Download in Release Notes)"
                )
            }
        };
        self.notify(notice, Tone::Info);
        iced::clipboard::write(cmd.to_string())
    }

    pub(super) fn handle_default_pdf_result(&mut self, result: Result<(), String>) {
        match result {
            Ok(()) => self.notify(
                self.language.pick(
                    "请在 Windows 设置中选择 Folio Flow 作为 PDF 默认应用",
                    "Choose Folio Flow as your default PDF app in Windows Settings",
                ),
                Tone::Info,
            ),
            Err(error) => self.notify(self.language.default_pdf_error(&error), Tone::Error),
        }
    }

    pub(super) fn handle_set_theme(&mut self, mode: ThemeMode) -> Task<Message> {
        if self.theme_mode == mode {
            return Task::none();
        }
        self.theme_mode = mode;
        if mode == ThemeMode::System && !cfg!(test) {
            self.system_theme_light =
                crate::preferences::system_is_light().or(self.system_theme_light);
        }
        self.palette = resolve_palette(
            self.theme_mode,
            self.system_theme_light,
            self.chrome_style,
            self.hidden.accent,
        );
        self.sync_page_night_mode();
        if !cfg!(test)
            && let Err(error) = crate::preferences::save_theme(mode)
        {
            self.notify(
                self.language.save_theme_error(&error.to_string()),
                Tone::Error,
            );
        }
        let border = native_window::shape_window_task(
            self.window_rt.id,
            self.window_rt.process_entry,
            native_window::window_border_color(self.palette),
            native_window::window_canvas_color(self.palette),
            self.palette.is_dark,
        );
        let query = if mode == ThemeMode::System && !cfg!(test) {
            iced::system::theme().map(Message::SystemThemeChanged)
        } else {
            Task::none()
        };
        Task::batch([border, query])
    }

    pub(super) fn handle_system_theme_changed(&mut self, mode: iced::theme::Mode) -> Task<Message> {
        match mode {
            iced::theme::Mode::Light => self.system_theme_light = Some(true),
            iced::theme::Mode::Dark => self.system_theme_light = Some(false),
            iced::theme::Mode::None => {}
        }
        if self.theme_mode == ThemeMode::System {
            let next = resolve_palette(
                self.theme_mode,
                self.system_theme_light,
                self.chrome_style,
                self.hidden.accent,
            );
            if next != self.palette {
                self.palette = next;
                self.sync_page_night_mode();
                return native_window::shape_window_task(
                    self.window_rt.id,
                    self.window_rt.process_entry,
                    native_window::window_border_color(self.palette),
                    native_window::window_canvas_color(self.palette),
                    self.palette.is_dark,
                );
            }
        }
        Task::none()
    }

    pub(super) fn handle_set_language(&mut self, language: Language) {
        if self.language != language {
            self.language = language;
            if !cfg!(test) {
                crate::i18n::set_current(language);
                if let Err(error) = crate::preferences::save_language(language) {
                    self.notify(
                        self.language.save_language_error(&error.to_string()),
                        Tone::Error,
                    );
                }
            }
        }
    }
}

fn same_recent(left: &Path, right: &Path) -> bool {
    crate::instance::normalize_document_key(left) == crate::instance::normalize_document_key(right)
}
