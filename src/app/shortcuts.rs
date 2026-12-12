//! Centralised, priority-layered keyboard shortcut resolver.
//!
//! Instead of ad-hoc `match` chains where a key can accidentally fall through
//! from one mode into another (e.g. `Space` in annotation mode leaking into
//! reader page-scroll), every shortcut scope returns an explicit [`KeyOutcome`]:
//! - [`KeyOutcome::Action`] handles the key and halts lower scopes;
//! - [`KeyOutcome::Swallow`] claims/blocks the key so lower scopes never see it;
//! - [`KeyOutcome::Pass`] delegates to the next lower-priority scope.
//!
//! Priority order (highest to lowest):
//! 1. Modal dialog (`dialog_open`)
//! 2. Full-screen presentation (`presenting`)
//! 3. Global document shortcuts (`Cmd/Ctrl` + `F5`)
//! 4. Find bar navigation (`find_open`)
//! 5. Page organizer (`ViewMode::Organizer`)
//! 6. Annotation mode (`annotation_mode && !find_open`) — exclusively owns `Space`,
//!    registered tool keys, and (when an annotation is selected) `Delete`/arrows.
//! 7. Reader navigation & zoom (`ViewMode::Reader`)

use iced::keyboard::{self, Key, key::Named};

use crate::annotation::tool::{ToolId, tool_by_shortcut};
use crate::app::ViewMode;

/// Immutable snapshot of the active UI/interaction scopes when a key is pressed.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct ShortcutContext {
    pub dialog_open: bool,
    pub presenting: bool,
    pub find_open: bool,
    pub view_mode: ViewMode,
    pub annotation_mode: bool,
    pub annotation_selected: bool,
    pub annotation_text_editing: bool,
    /// Number of live tabs, excluding ones that are closing.
    pub tab_count: usize,
}

/// Semantic action produced by resolving a keyboard shortcut.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum ShortcutAction {
    // Modal dialog
    CloseDialog,

    // Presentation mode
    PresentationStep(i32),
    PresentationEdge {
        end: bool,
    },

    // Global document commands
    OpenDialog,
    Print,
    Export,
    ToggleSidebar,
    Find,
    Save,
    SaveAs,
    Undo,
    Redo,
    Rotate(i8),
    StepTab(i8),
    SelectNumberedTab(u8),
    CopyDocumentPath,
    CloseTab,
    ReopenClosedTab,
    NewTab,
    StartPresentation {
        from_current: bool,
    },

    // Find bar
    FindStep {
        step: i8,
        switch_to_reader: bool,
    },

    // Annotation mode (exclusive scope)
    AnnotationSpaceDown,
    AnnotationSelectTool(ToolId),
    AnnotationDeleteSelected,
    AnnotationNudge {
        dx_px: f32,
        dy_px: f32,
    },
    AnnotationPaste,

    // Reader view
    /// Hold Space to pan with the left button. Key repeat must not scroll.
    ReaderHandDown,
    CopySelection,
    CopyPages,
    PastePages,
    ReaderSelectAll,
    ZoomStep(i8),
    ZoomReset,
    NavigateBack,
    NavigateForward,
    StepPage(i32),
    ScrollBy {
        dx: f32,
        dy: f32,
    },
    ScrollViewport(f32),
    JumpEdge {
        end: bool,
    },

    // Organizer view
    OrganizerSelectAll,
    SetView(ViewMode),
    OrganizerGridDelta(f32),
    OrganizerGridReset,
    DeletePages,
    OrganizerMove {
        cols: i32,
        rows: i32,
    },
    OrganizerScrollViewport(f32),
    OrganizerEdge {
        end: bool,
    },
    OrganizerOpenFocused,
}

impl ShortcutAction {
    /// Single source of truth mapping pure command shortcuts directly to `App` messages,
    /// ensuring keyboard shortcuts, toolbar buttons, and macOS menu items share identical guards.
    pub(super) fn into_message(self) -> Option<super::Message> {
        use super::Message;
        match self {
            Self::CloseDialog => Some(Message::Dialog(crate::ui::dialog::Message::Close)),
            Self::NewTab => Some(Message::Tabs(crate::ui::tabs::Message::New)),
            Self::CloseTab => Some(Message::Tabs(crate::ui::tabs::Message::CloseActive)),
            Self::OpenDialog => Some(Message::OpenDialog),
            Self::Print => Some(Message::Print),
            Self::Export => Some(Message::Export),
            Self::ToggleSidebar => Some(Message::ToggleSidebar),
            Self::Find => Some(Message::Find(crate::app::FindMessage::Open)),
            Self::Save => Some(Message::Save),
            Self::SaveAs => Some(Message::SaveAs),
            Self::Undo => Some(Message::Undo),
            Self::Redo => Some(Message::Redo),
            Self::Rotate(turns) => Some(Message::Rotate(turns)),
            Self::StepTab(delta) => Some(Message::Tabs(crate::ui::tabs::Message::Step(delta))),
            Self::SelectNumberedTab(number) => Some(Message::Tabs(
                crate::ui::tabs::Message::SelectNumbered(number),
            )),
            Self::CopyDocumentPath => Some(Message::CopyDocumentPath),
            Self::ZoomStep(step) => Some(Message::ZoomStep(step)),
            Self::ZoomReset => Some(Message::ZoomReset),
            Self::NavigateBack => Some(Message::NavigateBack),
            Self::NavigateForward => Some(Message::NavigateForward),
            Self::SetView(mode) => Some(Message::SetView(mode)),
            Self::DeletePages => Some(Message::DeletePages),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum KeyOutcome {
    Action(ShortcutAction),
    Swallow,
    Pass,
}

/// Resolves a key press through the ordered scope pipeline.
pub(super) fn resolve(
    ctx: ShortcutContext,
    key: &Key,
    modifiers: keyboard::Modifiers,
) -> Option<ShortcutAction> {
    let scopes: [fn(ShortcutContext, &Key, keyboard::Modifiers) -> KeyOutcome; 8] = [
        dialog_scope,
        presentation_scope,
        text_edit_scope,
        global_document_scope,
        find_scope,
        organizer_scope,
        annotation_scope,
        reader_scope,
    ];

    for scope in scopes {
        match scope(ctx, key, modifiers) {
            KeyOutcome::Action(action) => return Some(action),
            KeyOutcome::Swallow => return None,
            KeyOutcome::Pass => continue,
        }
    }
    None
}

/// Test helper exposing the shared document shortcut scope directly.
#[cfg(test)]
pub(super) fn resolve_document_shortcut(
    key: &Key,
    modifiers: keyboard::Modifiers,
) -> Option<ShortcutAction> {
    match global_document_scope(ShortcutContext::default(), key, modifiers) {
        KeyOutcome::Action(action) => Some(action),
        _ => None,
    }
}

fn step_match(modifiers: &keyboard::Modifiers) -> i8 {
    if modifiers.shift() { -1 } else { 1 }
}

/// Scope 1: Modal dialogs block all keyboard shortcuts except Escape.
fn dialog_scope(ctx: ShortcutContext, key: &Key, _modifiers: keyboard::Modifiers) -> KeyOutcome {
    if !ctx.dialog_open {
        return KeyOutcome::Pass;
    }
    if *key == Key::Named(Named::Escape) {
        KeyOutcome::Action(ShortcutAction::CloseDialog)
    } else {
        KeyOutcome::Swallow
    }
}

/// Scope 2: Full-screen presentation owns slide stepping and blocks editing/layout keys.
fn presentation_scope(
    ctx: ShortcutContext,
    key: &Key,
    modifiers: keyboard::Modifiers,
) -> KeyOutcome {
    if !ctx.presenting {
        return KeyOutcome::Pass;
    }
    match key.as_ref() {
        Key::Named(Named::ArrowRight | Named::ArrowDown | Named::PageDown) => {
            KeyOutcome::Action(ShortcutAction::PresentationStep(1))
        }
        Key::Named(Named::ArrowLeft | Named::ArrowUp | Named::PageUp) => {
            KeyOutcome::Action(ShortcutAction::PresentationStep(-1))
        }
        Key::Named(Named::Space) if modifiers.shift() => {
            KeyOutcome::Action(ShortcutAction::PresentationStep(-1))
        }
        Key::Named(Named::Space) => KeyOutcome::Action(ShortcutAction::PresentationStep(1)),
        Key::Named(Named::Home) => {
            KeyOutcome::Action(ShortcutAction::PresentationEdge { end: false })
        }
        Key::Named(Named::End) => {
            KeyOutcome::Action(ShortcutAction::PresentationEdge { end: true })
        }
        _ => KeyOutcome::Swallow,
    }
}

/// Scope 2.5: Inline annotation text editing swallows all app shortcuts so native
/// typing, IME composition, Space, Backspace, Delete, and arrows stay in the input.
fn text_edit_scope(
    ctx: ShortcutContext,
    _key: &Key,
    _modifiers: keyboard::Modifiers,
) -> KeyOutcome {
    if ctx.annotation_text_editing {
        KeyOutcome::Swallow
    } else {
        KeyOutcome::Pass
    }
}

/// Scope 3: Shared document commands (`Cmd/Ctrl` shortcuts and `F5` presentation launch).
fn global_document_scope(
    ctx: ShortcutContext,
    key: &Key,
    modifiers: keyboard::Modifiers,
) -> KeyOutcome {
    if let Key::Named(Named::F5) = key.as_ref() {
        return KeyOutcome::Action(ShortcutAction::StartPresentation {
            from_current: modifiers.shift(),
        });
    }

    // Ctrl+Tab / Ctrl+Shift+Tab switches tabs on both macOS and Windows.
    if modifiers.control() && !modifiers.logo() && matches!(key.as_ref(), Key::Named(Named::Tab)) {
        return KeyOutcome::Action(ShortcutAction::StepTab(if modifiers.shift() {
            -1
        } else {
            1
        }));
    }

    let copy_path = keyboard::Modifiers::COMMAND
        | if cfg!(target_os = "macos") {
            keyboard::Modifiers::ALT
        } else {
            keyboard::Modifiers::SHIFT
        };
    if modifiers == copy_path
        && matches!(key.as_ref(), Key::Character(ch) if ch.eq_ignore_ascii_case("c"))
    {
        return KeyOutcome::Action(ShortcutAction::CopyDocumentPath);
    }

    if ctx.tab_count > 1 {
        match key.as_ref() {
            Key::Named(Named::PageDown) if modifiers == keyboard::Modifiers::CTRL => {
                return KeyOutcome::Action(ShortcutAction::StepTab(1));
            }
            Key::Named(Named::PageUp) if modifiers == keyboard::Modifiers::CTRL => {
                return KeyOutcome::Action(ShortcutAction::StepTab(-1));
            }
            Key::Character(ch)
                if modifiers == keyboard::Modifiers::COMMAND
                    && let [digit @ b'1'..=b'9'] = ch.as_bytes() =>
            {
                return KeyOutcome::Action(ShortcutAction::SelectNumberedTab(digit - b'0'));
            }
            _ => {}
        }
    }

    if !modifiers.command() {
        return KeyOutcome::Pass;
    }

    #[cfg(target_os = "macos")]
    if modifiers.control() {
        // Do not hijack macOS system shortcuts such as Ctrl+Cmd+F (native full screen).
        return KeyOutcome::Pass;
    }

    let action = match key.as_ref() {
        Key::Character("o") => ShortcutAction::OpenDialog,
        Key::Character("p") => ShortcutAction::Print,
        Key::Character("e") => ShortcutAction::Export,
        Key::Character("b") => ShortcutAction::ToggleSidebar,
        Key::Character("f") => ShortcutAction::Find,
        Key::Character(ch) if modifiers.shift() && ch.eq_ignore_ascii_case("s") => {
            ShortcutAction::SaveAs
        }
        Key::Character(ch) if ch.eq_ignore_ascii_case("s") => ShortcutAction::Save,
        Key::Character(ch) if modifiers.shift() && ch.eq_ignore_ascii_case("z") => {
            ShortcutAction::Redo
        }
        Key::Character(ch) if ch.eq_ignore_ascii_case("z") => ShortcutAction::Undo,
        Key::Character(ch) if ch.eq_ignore_ascii_case("y") => ShortcutAction::Redo,
        Key::Character(ch) if modifiers.shift() && ch.eq_ignore_ascii_case("r") => {
            ShortcutAction::Rotate(-1)
        }
        Key::Character(ch) if ch.eq_ignore_ascii_case("r") => ShortcutAction::Rotate(1),
        Key::Character("w") => ShortcutAction::CloseTab,
        Key::Character(ch) if modifiers.shift() && ch.eq_ignore_ascii_case("t") => {
            ShortcutAction::ReopenClosedTab
        }
        Key::Character(ch) if ch.eq_ignore_ascii_case("t") => ShortcutAction::NewTab,
        Key::Character("}" | "]") if modifiers.shift() => ShortcutAction::StepTab(1),
        Key::Character("{" | "[") if modifiers.shift() => ShortcutAction::StepTab(-1),
        _ => return KeyOutcome::Pass,
    };
    KeyOutcome::Action(action)
}

/// Scope 4: Find bar stepping (`Cmd+G`, `F3`, `Enter`).
fn find_scope(ctx: ShortcutContext, key: &Key, modifiers: keyboard::Modifiers) -> KeyOutcome {
    let switch_to_reader = ctx.view_mode == ViewMode::Organizer;
    let step = step_match(&modifiers);
    match key.as_ref() {
        Key::Character(ch)
            if ch.eq_ignore_ascii_case("g") && modifiers.command() && ctx.find_open =>
        {
            KeyOutcome::Action(ShortcutAction::FindStep {
                step,
                switch_to_reader,
            })
        }
        Key::Named(Named::F3) if ctx.find_open => KeyOutcome::Action(ShortcutAction::FindStep {
            step,
            switch_to_reader,
        }),
        Key::Named(Named::F3) => KeyOutcome::Action(ShortcutAction::Find),
        Key::Named(Named::Enter) if ctx.find_open => KeyOutcome::Action(ShortcutAction::FindStep {
            step,
            switch_to_reader,
        }),
        _ => KeyOutcome::Pass,
    }
}

/// Scope 5: Thumbnail Organizer shortcuts (blocks Reader & Annotation scopes completely).
fn organizer_scope(ctx: ShortcutContext, key: &Key, modifiers: keyboard::Modifiers) -> KeyOutcome {
    if ctx.view_mode != ViewMode::Organizer {
        return KeyOutcome::Pass;
    }
    let command = modifiers.command();
    let action = match key.as_ref() {
        Key::Character(ch)
            if command
                && !modifiers.shift()
                && !modifiers.alt()
                && ch.eq_ignore_ascii_case("c") =>
        {
            ShortcutAction::CopyPages
        }
        Key::Character(ch)
            if command
                && !modifiers.shift()
                && !modifiers.alt()
                && ch.eq_ignore_ascii_case("v") =>
        {
            ShortcutAction::PastePages
        }
        Key::Character("a") if command => ShortcutAction::OrganizerSelectAll,
        Key::Character("1") if command => ShortcutAction::SetView(ViewMode::Reader),
        Key::Character("2") if command => ShortcutAction::SetView(ViewMode::Organizer),
        Key::Character("=" | "+") if command => ShortcutAction::OrganizerGridDelta(20.0),
        Key::Character("-") if command => ShortcutAction::OrganizerGridDelta(-20.0),
        Key::Character("0") if command => ShortcutAction::OrganizerGridReset,
        Key::Named(Named::Delete) => ShortcutAction::DeletePages,
        Key::Named(Named::ArrowDown) => ShortcutAction::OrganizerMove { cols: 0, rows: 1 },
        Key::Named(Named::ArrowUp) => ShortcutAction::OrganizerMove { cols: 0, rows: -1 },
        Key::Named(Named::ArrowRight) => ShortcutAction::OrganizerMove { cols: 1, rows: 0 },
        Key::Named(Named::ArrowLeft) => ShortcutAction::OrganizerMove { cols: -1, rows: 0 },
        Key::Named(Named::PageDown) => ShortcutAction::OrganizerScrollViewport(0.9),
        Key::Named(Named::PageUp) => ShortcutAction::OrganizerScrollViewport(-0.9),
        Key::Named(Named::Space) if modifiers.shift() => {
            ShortcutAction::OrganizerScrollViewport(-0.9)
        }
        Key::Named(Named::Space) => ShortcutAction::OrganizerScrollViewport(0.9),
        Key::Named(Named::Home) => ShortcutAction::OrganizerEdge { end: false },
        Key::Named(Named::End) => ShortcutAction::OrganizerEdge { end: true },
        Key::Named(Named::Enter) => ShortcutAction::OrganizerOpenFocused,
        _ => return KeyOutcome::Swallow,
    };
    KeyOutcome::Action(action)
}

/// Scope 6: Annotation mode (Reader view).
///
/// Exclusively owns `Space` (so Illustrator-style Space repositioning never
/// collides with global page scrolling), registered single-key tool shortcuts,
/// and Delete/Arrow nudging while an annotation is selected.
fn annotation_scope(ctx: ShortcutContext, key: &Key, modifiers: keyboard::Modifiers) -> KeyOutcome {
    if !ctx.annotation_mode || ctx.find_open {
        return KeyOutcome::Pass;
    }

    // Space is exclusively reserved for annotation mode (never leaks to Reader page scroll).
    if matches!(key.as_ref(), Key::Named(Named::Space)) && !modifiers.command() && !modifiers.alt()
    {
        return KeyOutcome::Action(ShortcutAction::AnnotationSpaceDown);
    }

    // Cmd/Ctrl+V pastes clipboard images or text directly as annotations.
    if modifiers.command()
        && !modifiers.alt()
        && !modifiers.shift()
        && matches!(key.as_ref(), Key::Character("v" | "V"))
    {
        return KeyOutcome::Action(ShortcutAction::AnnotationPaste);
    }

    if ctx.annotation_selected {
        match key.as_ref() {
            Key::Named(Named::Delete | Named::Backspace) => {
                return KeyOutcome::Action(ShortcutAction::AnnotationDeleteSelected);
            }
            Key::Named(
                arrow @ (Named::ArrowUp | Named::ArrowDown | Named::ArrowLeft | Named::ArrowRight),
            ) if !modifiers.command() && !modifiers.alt() => {
                let delta = if modifiers.shift() { 10.0 } else { 1.0 };
                let (dx_px, dy_px) = match arrow {
                    Named::ArrowUp => (0.0, -delta),
                    Named::ArrowDown => (0.0, delta),
                    Named::ArrowLeft => (-delta, 0.0),
                    Named::ArrowRight => (delta, 0.0),
                    _ => (0.0, 0.0),
                };
                return KeyOutcome::Action(ShortcutAction::AnnotationNudge { dx_px, dy_px });
            }
            _ => {}
        }
    }

    if modifiers.is_empty()
        && let Key::Character(ch) = key.as_ref()
    {
        let mut chars = ch.chars();
        if let (Some(c), None) = (chars.next(), chars.next())
            && let Some(tool) = tool_by_shortcut(c)
        {
            return KeyOutcome::Action(ShortcutAction::AnnotationSelectTool(tool));
        }
    }

    KeyOutcome::Pass
}

/// Scope 7: Standard Reader view shortcuts.
fn reader_scope(_ctx: ShortcutContext, key: &Key, modifiers: keyboard::Modifiers) -> KeyOutcome {
    let command = modifiers.command();
    let action = match key.as_ref() {
        Key::Character(ch) if command && ch.eq_ignore_ascii_case("c") => {
            ShortcutAction::CopySelection
        }
        Key::Character(ch)
            if command
                && !modifiers.shift()
                && !modifiers.alt()
                && ch.eq_ignore_ascii_case("v") =>
        {
            ShortcutAction::PastePages
        }
        Key::Character("a") if command => ShortcutAction::ReaderSelectAll,
        Key::Character("=" | "+") if command => ShortcutAction::ZoomStep(1),
        Key::Character("-") if command => ShortcutAction::ZoomStep(-1),
        Key::Character("0") if command => ShortcutAction::ZoomReset,
        Key::Named(Named::ArrowLeft) if modifiers.alt() && !command && !modifiers.shift() => {
            ShortcutAction::NavigateBack
        }
        Key::Named(Named::ArrowRight) if modifiers.alt() && !command && !modifiers.shift() => {
            ShortcutAction::NavigateForward
        }
        #[cfg(target_os = "macos")]
        Key::Character("[") if command && !modifiers.alt() && !modifiers.shift() => {
            ShortcutAction::NavigateBack
        }
        #[cfg(target_os = "macos")]
        Key::Character("]") if command && !modifiers.alt() && !modifiers.shift() => {
            ShortcutAction::NavigateForward
        }
        Key::Named(Named::ArrowDown) => ShortcutAction::StepPage(1),
        Key::Named(Named::ArrowUp) => ShortcutAction::StepPage(-1),
        Key::Named(Named::ArrowRight) => ShortcutAction::ScrollBy { dx: 56.0, dy: 0.0 },
        Key::Named(Named::ArrowLeft) => ShortcutAction::ScrollBy { dx: -56.0, dy: 0.0 },
        Key::Named(Named::PageDown) => ShortcutAction::ScrollViewport(1.0),
        Key::Named(Named::PageUp) => ShortcutAction::ScrollViewport(-1.0),
        // Shift+Space still pages up. Plain Space is the hand tool, and only
        // when no other modifier is held, so a text field that failed to capture
        // a shortcut chord is not turned into a pan.
        Key::Named(Named::Space)
            if modifiers.shift() && !modifiers.command() && !modifiers.alt() =>
        {
            ShortcutAction::ScrollViewport(-1.0)
        }
        Key::Named(Named::Space) if modifiers.is_empty() => ShortcutAction::ReaderHandDown,
        Key::Named(Named::Home) => ShortcutAction::JumpEdge { end: false },
        Key::Named(Named::End) => ShortcutAction::JumpEdge { end: true },
        _ => return KeyOutcome::Pass,
    };
    KeyOutcome::Action(action)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reader_ctx() -> ShortcutContext {
        ShortcutContext {
            view_mode: ViewMode::Reader,
            ..ShortcutContext::default()
        }
    }

    #[test]
    fn space_is_exclusively_owned_by_annotation_mode_and_never_scrolls() {
        let space = Key::Named(Named::Space);
        let shift = keyboard::Modifiers::SHIFT;

        // Outside annotation mode, Space arms the hand tool and Shift+Space pages up.
        assert_eq!(
            resolve(reader_ctx(), &space, keyboard::Modifiers::default()),
            Some(ShortcutAction::ReaderHandDown)
        );
        assert_eq!(
            resolve(reader_ctx(), &space, shift),
            Some(ShortcutAction::ScrollViewport(-1.0))
        );
        assert_eq!(
            resolve(reader_ctx(), &space, keyboard::Modifiers::COMMAND),
            None
        );
        let typing = ShortcutContext {
            annotation_text_editing: true,
            ..reader_ctx()
        };
        assert_eq!(
            resolve(typing, &space, keyboard::Modifiers::default()),
            None,
            "inline text editing keeps Space for the text field"
        );

        // Inside annotation mode, Space / Shift+Space are claimed by annotation mode
        // even before a shape drag begins (zero accidental page jump).
        let ann_ctx = ShortcutContext {
            annotation_mode: true,
            ..reader_ctx()
        };
        assert_eq!(
            resolve(ann_ctx, &space, keyboard::Modifiers::default()),
            Some(ShortcutAction::AnnotationSpaceDown)
        );
        assert_eq!(
            resolve(ann_ctx, &space, shift),
            Some(ShortcutAction::AnnotationSpaceDown)
        );
    }

    #[test]
    fn annotation_mode_resolves_registered_tool_keys_and_respects_find_bar() {
        let ann_ctx = ShortcutContext {
            annotation_mode: true,
            ..reader_ctx()
        };
        assert_eq!(
            resolve(
                ann_ctx,
                &Key::Character("r".into()),
                keyboard::Modifiers::default()
            ),
            Some(ShortcutAction::AnnotationSelectTool(ToolId::Rect))
        );
        assert_eq!(
            resolve(
                ann_ctx,
                &Key::Character("V".into()),
                keyboard::Modifiers::default()
            ),
            Some(ShortcutAction::AnnotationSelectTool(ToolId::Select))
        );

        // Find bar open suppresses single-letter tool switches so typing works cleanly.
        let find_ctx = ShortcutContext {
            find_open: true,
            ..ann_ctx
        };
        assert_eq!(
            resolve(
                find_ctx,
                &Key::Character("m".into()),
                keyboard::Modifiers::default()
            ),
            None
        );
    }

    #[test]
    fn dialog_and_presentation_scopes_block_lower_scopes() {
        let dialog_ctx = ShortcutContext {
            dialog_open: true,
            annotation_mode: true,
            ..reader_ctx()
        };
        assert_eq!(
            resolve(
                dialog_ctx,
                &Key::Named(Named::Space),
                keyboard::Modifiers::default()
            ),
            None
        );
        assert_eq!(
            resolve(
                dialog_ctx,
                &Key::Named(Named::Escape),
                keyboard::Modifiers::default()
            ),
            Some(ShortcutAction::CloseDialog)
        );

        let present_ctx = ShortcutContext {
            presenting: true,
            annotation_mode: true,
            ..reader_ctx()
        };
        assert_eq!(
            resolve(
                present_ctx,
                &Key::Named(Named::Space),
                keyboard::Modifiers::default()
            ),
            Some(ShortcutAction::PresentationStep(1))
        );
    }

    #[test]
    fn selected_annotation_claims_delete_and_arrows_without_stepping_pages() {
        let ctx = ShortcutContext {
            annotation_mode: true,
            annotation_selected: true,
            ..reader_ctx()
        };
        assert_eq!(
            resolve(
                ctx,
                &Key::Named(Named::Delete),
                keyboard::Modifiers::default()
            ),
            Some(ShortcutAction::AnnotationDeleteSelected)
        );
        assert_eq!(
            resolve(
                ctx,
                &Key::Named(Named::ArrowDown),
                keyboard::Modifiers::default()
            ),
            Some(ShortcutAction::AnnotationNudge {
                dx_px: 0.0,
                dy_px: 1.0
            })
        );
        assert_eq!(
            resolve(
                ctx,
                &Key::Named(Named::ArrowDown),
                keyboard::Modifiers::SHIFT
            ),
            Some(ShortcutAction::AnnotationNudge {
                dx_px: 0.0,
                dy_px: 10.0
            })
        );
    }

    #[test]
    fn ctrl_shift_t_reopens_the_last_closed_tab() {
        let chord = keyboard::Modifiers::COMMAND | keyboard::Modifiers::SHIFT;
        assert_eq!(
            resolve(
                ShortcutContext::default(),
                &Key::Character("t".into()),
                chord
            ),
            Some(ShortcutAction::ReopenClosedTab)
        );
        assert_eq!(
            resolve(
                ShortcutContext::default(),
                &Key::Character("T".into()),
                chord
            ),
            Some(ShortcutAction::ReopenClosedTab)
        );
        assert_eq!(
            resolve(
                ShortcutContext::default(),
                &Key::Character("t".into()),
                keyboard::Modifiers::COMMAND
            ),
            Some(ShortcutAction::NewTab)
        );
        assert_eq!(
            resolve(
                ShortcutContext::default(),
                &Key::Character("T".into()),
                keyboard::Modifiers::COMMAND
            ),
            Some(ShortcutAction::NewTab)
        );
        assert_eq!(
            resolve(
                ShortcutContext {
                    annotation_mode: true,
                    ..ShortcutContext::default()
                },
                &Key::Character("t".into()),
                keyboard::Modifiers::COMMAND
            ),
            Some(ShortcutAction::NewTab)
        );
    }

    #[test]
    fn shifted_letter_shortcuts_match_the_delivered_uppercase() {
        let chord = keyboard::Modifiers::COMMAND | keyboard::Modifiers::SHIFT;
        let plain = keyboard::Modifiers::COMMAND;
        let ctx = reader_ctx();
        // Holding Shift makes the platform deliver the uppercase letter.
        for (key, modifiers, expected) in [
            ("S", chord, ShortcutAction::SaveAs),
            ("s", chord, ShortcutAction::SaveAs),
            ("S", plain, ShortcutAction::Save),
            ("Z", chord, ShortcutAction::Redo),
            ("z", chord, ShortcutAction::Redo),
            ("R", chord, ShortcutAction::Rotate(-1)),
            ("r", chord, ShortcutAction::Rotate(-1)),
            ("R", plain, ShortcutAction::Rotate(1)),
        ] {
            assert_eq!(
                resolve(ctx, &Key::Character(key.into()), modifiers),
                Some(expected),
                "{key} with {modifiers:?}"
            );
        }
        let finding = ShortcutContext {
            find_open: true,
            ..reader_ctx()
        };
        assert_eq!(
            resolve(finding, &Key::Character("G".into()), chord),
            Some(ShortcutAction::FindStep {
                step: -1,
                switch_to_reader: false
            })
        );
        assert_eq!(
            resolve(finding, &Key::Character("g".into()), chord),
            Some(ShortcutAction::FindStep {
                step: -1,
                switch_to_reader: false
            })
        );
    }

    #[test]
    fn copy_path_uses_the_platform_chord_without_stealing_copy() {
        let key = Key::Character("c".into());
        #[cfg(target_os = "macos")]
        let chord = keyboard::Modifiers::COMMAND | keyboard::Modifiers::ALT;
        #[cfg(not(target_os = "macos"))]
        let chord = keyboard::Modifiers::COMMAND | keyboard::Modifiers::SHIFT;
        assert_eq!(
            resolve(ShortcutContext::default(), &key, chord),
            Some(ShortcutAction::CopyDocumentPath)
        );
        assert_eq!(
            resolve(reader_ctx(), &key, keyboard::Modifiers::COMMAND),
            Some(ShortcutAction::CopySelection)
        );
        assert_eq!(
            resolve(
                reader_ctx(),
                &Key::Character("v".into()),
                keyboard::Modifiers::COMMAND
            ),
            Some(ShortcutAction::PastePages)
        );
        assert_eq!(
            resolve(
                reader_ctx(),
                &Key::Character("C".into()),
                keyboard::Modifiers::COMMAND
            ),
            Some(ShortcutAction::CopySelection)
        );
        let organizer = ShortcutContext {
            view_mode: ViewMode::Organizer,
            ..reader_ctx()
        };
        assert_eq!(
            resolve(organizer, &key, keyboard::Modifiers::COMMAND),
            Some(ShortcutAction::CopyPages)
        );
        assert_eq!(
            resolve(
                organizer,
                &Key::Character("v".into()),
                keyboard::Modifiers::COMMAND
            ),
            Some(ShortcutAction::PastePages)
        );
        let annotating = ShortcutContext {
            annotation_mode: true,
            ..reader_ctx()
        };
        assert_eq!(
            resolve(
                annotating,
                &Key::Character("v".into()),
                keyboard::Modifiers::COMMAND
            ),
            Some(ShortcutAction::AnnotationPaste)
        );
    }

    #[test]
    fn numbered_tabs_and_page_keys_switch_only_when_several_tabs_are_open() {
        let one = ShortcutContext {
            tab_count: 1,
            ..reader_ctx()
        };
        let several = ShortcutContext {
            tab_count: 4,
            ..reader_ctx()
        };
        let command = keyboard::Modifiers::COMMAND;
        let ctrl = keyboard::Modifiers::CTRL;
        for digit in ["1", "2"] {
            assert_eq!(resolve(one, &Key::Character(digit.into()), command), None);
        }
        assert_eq!(
            resolve(several, &Key::Character("1".into()), command),
            Some(ShortcutAction::SelectNumberedTab(1))
        );
        assert_eq!(
            resolve(several, &Key::Character("9".into()), command),
            Some(ShortcutAction::SelectNumberedTab(9))
        );
        assert_eq!(
            resolve(several, &Key::Named(Named::PageDown), ctrl),
            Some(ShortcutAction::StepTab(1))
        );
        assert_eq!(
            resolve(several, &Key::Named(Named::PageUp), ctrl),
            Some(ShortcutAction::StepTab(-1))
        );
        assert_eq!(
            resolve(one, &Key::Named(Named::PageDown), ctrl),
            Some(ShortcutAction::ScrollViewport(1.0))
        );
    }
}
