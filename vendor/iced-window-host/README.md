# Iced window-host patches

These are the published sources for iced_graphics, iced_renderer, iced_runtime and iced_wgpu 0.14.0, and iced_tiny_skia and iced_winit 0.14.1. The Cargo patch table uses these local sources, keeping the upstream versions and allowing locked offline builds.

`iced_winit` reads its channels with `try_recv`. `try_next` is deprecated and warned on every build.

The runtime adds a recoverable open reply alongside the original opening API. Winit sends errors before publishing the requested window and delegates surface creation to the compositor. The wgpu and tiny-skia implementations return creation errors through the renderer. Legacy opening continues to yield a window ID and retains its original failure behavior. The shipped sources contain no failure-injection hooks.

See ../../docs/architecture/multi-document-refactor/cross-window-feasibility.md for the prototype, tests and platform limits.
