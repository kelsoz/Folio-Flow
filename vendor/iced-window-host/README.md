# Iced window-host patches

These are the published sources for iced_graphics, iced_renderer, iced_runtime and iced_wgpu 0.14.0, and iced_tiny_skia and iced_winit 0.14.1. The Cargo patch table uses these local sources, keeping the upstream versions and allowing locked offline builds.

`iced_winit` reads its channels with `try_recv`. `try_next` is deprecated and warned on every build.

On Windows, `iced_wgpu` allows two frames in flight for DX12 with AutoVsync or Fifo. A single frame in flight can make a scrolling window miss alternate refreshes while waiting for the compositor. Other backends and presentation modes keep the upstream setting. When updating Iced, compare several release `--scroll-test` runs on the same display with the same PDF and window size. Check the median and p95 frame intervals alongside missing visible tiles.

The runtime adds a recoverable open reply alongside the original opening API. Winit sends errors before publishing the requested window and delegates surface creation to the compositor. The wgpu and tiny-skia implementations return creation errors through the renderer. Legacy opening continues to yield a window ID and retains its original failure behavior. The shipped sources contain no failure-injection hooks.

See ../../docs/architecture/multi-document-refactor/cross-window-feasibility.md for the prototype, tests and platform limits.
