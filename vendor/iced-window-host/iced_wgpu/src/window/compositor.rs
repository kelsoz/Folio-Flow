//! Connect a window with a renderer.
use crate::core::Color;
use crate::graphics::color;
use crate::graphics::compositor;
use crate::graphics::error;
use crate::graphics::{self, Shell, Viewport};
use crate::settings::{self, Settings};
use crate::{Engine, Renderer};

/// A window graphics backend for iced powered by `wgpu`.
pub struct Compositor {
    instance: wgpu::Instance,
    adapter: wgpu::Adapter,
    format: wgpu::TextureFormat,
    alpha_mode: wgpu::CompositeAlphaMode,
    engine: Engine,
    settings: Settings,
    #[cfg(windows)]
    lost: std::sync::Arc<std::sync::atomic::AtomicBool>,
    #[cfg(windows)]
    direct_composition: bool,
}

/// A compositor error.
#[derive(Debug, Clone, thiserror::Error)]
pub enum Error {
    /// The surface creation failed.
    #[error("the surface creation failed: {0}")]
    SurfaceCreationFailed(#[from] wgpu::CreateSurfaceError),
    /// The surface is not compatible.
    #[error("the surface is not compatible")]
    IncompatibleSurface,
    /// No adapter was found for the options requested.
    #[error("no adapter was found for the options requested: {0:?}")]
    NoAdapterFound(String),
    /// No device request succeeded.
    #[error("no device request succeeded: {0:?}")]
    RequestDeviceFailed(Vec<(wgpu::Limits, wgpu::RequestDeviceError)>),
}

impl From<Error> for graphics::Error {
    fn from(error: Error) -> Self {
        Self::GraphicsAdapterNotFound {
            backend: "wgpu",
            reason: error::Reason::RequestFailed(error.to_string()),
        }
    }
}

impl Compositor {
    /// Requests a new [`Compositor`] with the given [`Settings`].
    ///
    /// Returns `None` if no compatible graphics adapter could be found.
    pub async fn request<W: compositor::Window>(
        settings: Settings,
        compatible_window: Option<W>,
        shell: Shell,
    ) -> Result<Self, Error> {
        Self::request_with_fallback(
            settings,
            compatible_window,
            shell,
            wgpu::BackendOptions::from_env_or_default(),
        ).await
    }

    async fn request_with_fallback<W: compositor::Window>(
        settings: Settings,
        compatible_window: Option<W>,
        shell: Shell,
        backend_options: wgpu::BackendOptions,
    ) -> Result<Self, Error> {
        #[cfg(windows)]
        let retry_hwnd = backend_options.dx12.presentation_system
            == wgpu::wgt::Dx12SwapchainKind::DxgiFromVisual;
        match Self::request_with_options(
            settings,
            compatible_window.as_ref(),
            shell.clone(),
            backend_options.clone(),
        )
        .await
        {
            Ok(compositor) => Ok(compositor),
            Err(error) => {
                #[cfg(windows)]
                if retry_hwnd {
                    log::warn!(
                        "DirectComposition swapchain failed ({error}); falling back to DxgiFromHwnd"
                    );
                    let mut fallback = backend_options;
                    fallback.dx12.presentation_system =
                        wgpu::wgt::Dx12SwapchainKind::DxgiFromHwnd;
                    return Self::request_with_options(
                        settings,
                        compatible_window.as_ref(),
                        shell,
                        fallback,
                    )
                    .await;
                }
                Err(error)
            }
        }
    }

    async fn request_with_options<W: compositor::Window>(
        settings: Settings,
        compatible_window: Option<&W>,
        shell: Shell,
        backend_options: wgpu::BackendOptions,
    ) -> Result<Self, Error> {
        #[cfg(windows)]
        let visual_requested = backend_options.dx12.presentation_system
            == wgpu::wgt::Dx12SwapchainKind::DxgiFromVisual;
        let instance = wgpu::util::new_instance_with_webgpu_detection(
            &wgpu::InstanceDescriptor {
                backends: settings.backends,
                flags: if cfg!(feature = "strict-assertions") {
                    wgpu::InstanceFlags::debugging()
                } else {
                    wgpu::InstanceFlags::empty()
                },
                backend_options,
                ..Default::default()
            },
        )
        .await;
        folio_startup_mark("wgpu instance ready");

        log::info!("{settings:#?}");

        #[cfg(not(target_arch = "wasm32"))]
        if log::max_level() >= log::LevelFilter::Info {
            let available_adapters: Vec<_> = instance
                .enumerate_adapters(settings.backends)
                .iter()
                .map(wgpu::Adapter::get_info)
                .collect();
            log::info!("Available adapters: {available_adapters:#?}");
        }

        // A worker may compile the DX12 pipelines, but the event thread alone creates HWND surfaces.
        let deferred_surface = cfg!(windows) && compatible_window.is_none() && settings.backends == wgpu::Backends::DX12;
        #[allow(unsafe_code)]
        let compatible_surface = compatible_window
            .and_then(|window| instance.create_surface(window).ok());
        if !deferred_surface { folio_startup_mark("wgpu probe surface"); }

        let adapter_options = wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::from_env()
                .unwrap_or(wgpu::PowerPreference::HighPerformance),
            compatible_surface: compatible_surface.as_ref(),
            force_fallback_adapter: false,
        };

        let adapter =
            instance.request_adapter(&adapter_options).await.map_err(
                |_error| Error::NoAdapterFound(format!("{adapter_options:?}")),
            )?;
        folio_startup_mark("wgpu adapter ready");

        #[cfg(windows)]
        if let Some(path) = std::env::var_os("FOLIO_TRACE")
            && std::env::var_os("FOLIO_SUPPORT").is_some()
            && let Ok(mut file) = std::fs::OpenOptions::new().append(true).open(path)
        {
            use std::io::Write;
            let info = adapter.get_info();
            let _ = writeln!(
                file,
                "{:9.1} gpu backend={:?} type={:?} vendor={:04x} device={:04x}",
                ms_since_process_creation(),
                info.backend,
                info.device_type,
                info.vendor,
                info.device,
            );
        }
        log::info!("Selected: {:#?}", adapter.get_info());

        #[cfg(windows)]
        let direct_composition = visual_requested && adapter.get_info().backend == wgpu::Backend::Dx12;
        #[cfg(not(windows))]
        let direct_composition = false;

        let (format, alpha_mode) = compatible_surface
            .as_ref()
            .and_then(|surface| {
                let capabilities = surface.get_capabilities(&adapter);

                let formats = capabilities.formats.iter().copied();

                log::info!("Available formats: {formats:#?}");

                let mut formats = formats.filter(|format| {
                    format.required_features() == wgpu::Features::empty()
                });

                let format = if color::GAMMA_CORRECTION {
                    formats.find(wgpu::TextureFormat::is_srgb)
                } else {
                    formats.find(|format| !wgpu::TextureFormat::is_srgb(format))
                };

                let format = format.or_else(|| {
                    log::warn!("No format found!");

                    capabilities.formats.first().copied()
                });

                let alpha_modes = capabilities.alpha_modes;

                log::info!("Available alpha modes: {alpha_modes:#?}");

                let preferred_alpha = if direct_composition
                    && alpha_modes.contains(&wgpu::CompositeAlphaMode::PreMultiplied)
                {
                    // DXGI composition swap chains require a concrete alpha
                    // mode. Use premultiplied alpha (UI background stays opaque).
                    wgpu::CompositeAlphaMode::PreMultiplied
                } else if alpha_modes
                    .contains(&wgpu::CompositeAlphaMode::PostMultiplied)
                {
                    wgpu::CompositeAlphaMode::PostMultiplied
                } else if alpha_modes
                    .contains(&wgpu::CompositeAlphaMode::PreMultiplied)
                {
                    wgpu::CompositeAlphaMode::PreMultiplied
                } else {
                    wgpu::CompositeAlphaMode::Auto
                };

                format.zip(Some(preferred_alpha))
            })
            .or_else(|| deferred_surface.then_some((
                if color::GAMMA_CORRECTION { wgpu::TextureFormat::Bgra8UnormSrgb } else { wgpu::TextureFormat::Bgra8Unorm },
                if direct_composition {
                    wgpu::CompositeAlphaMode::PreMultiplied
                } else {
                    wgpu::CompositeAlphaMode::Auto
                },
            )))
            .ok_or(Error::IncompatibleSurface)?;

        log::info!(
            "Selected format: {format:?} with alpha mode: {alpha_mode:?}"
        );

        #[cfg(target_arch = "wasm32")]
        let limits = [wgpu::Limits::downlevel_webgl2_defaults()
            .using_resolution(adapter.limits())];

        #[cfg(not(target_arch = "wasm32"))]
        let limits =
            [wgpu::Limits::default(), wgpu::Limits::downlevel_defaults()];

        let limits = limits.into_iter().map(|limits| wgpu::Limits {
            max_bind_groups: 2,
            max_non_sampler_bindings: 2048,
            ..limits
        });

        let mut errors = Vec::new();

        for required_limits in limits {
            let result = adapter
                .request_device(&wgpu::DeviceDescriptor {
                    label: Some(
                        "iced_wgpu::window::compositor device descriptor",
                    ),
                    required_features: wgpu::Features::empty(),
                    required_limits: required_limits.clone(),
                    memory_hints: wgpu::MemoryHints::MemoryUsage,
                    trace: wgpu::Trace::Off,
                    experimental_features: wgpu::ExperimentalFeatures::disabled(
                    ),
                })
                .await;

            match result {
                Ok((device, queue)) => {
                    folio_startup_mark("wgpu device ready");
                    #[cfg(windows)]
                    let lost = {
                        use std::sync::{Arc, atomic::{AtomicBool, Ordering}};
                        let lost = Arc::new(AtomicBool::new(false));
                        let signal = Arc::clone(&lost);
                        let trace_path = std::env::var_os("FOLIO_TRACE");
                        device.set_device_lost_callback(move |reason, message| {
                            use std::io::Write;
                            signal.store(true, Ordering::Release);
                            log::error!("wgpu device lost ({reason:?}): {message}");
                            if let Some(path) = &trace_path
                                && let Ok(mut file) =
                                    std::fs::OpenOptions::new().append(true).open(path)
                            {
                                let _ = writeln!(file, "wgpu device lost ({reason:?}): {message}");
                            }
                        });
                        lost
                    };
                    let engine = Engine::new(
                        &adapter,
                        device,
                        queue,
                        format,
                        settings.antialiasing,
                        shell,
                    );
                    folio_startup_mark("wgpu engine ready");

                    return Ok(Compositor {
                        instance,
                        adapter,
                        format,
                        alpha_mode,
                        engine,
                        settings,
                        #[cfg(windows)]
                        lost,
                        #[cfg(windows)]
                        direct_composition,
                    });
                }
                Err(error) => {
                    errors.push((required_limits, error));
                }
            }
        }

        Err(Error::RequestDeviceFailed(errors))
    }
}

/// Creates a [`Compositor`] with the given [`Settings`] and window.
pub async fn new<W: compositor::Window>(
    settings: Settings,
    compatible_window: W,
    shell: Shell,
) -> Result<Compositor, Error> {
    Compositor::request(settings, Some(compatible_window), shell).await
}

/// Presents the given primitives with the given [`Compositor`].
pub fn present(
    renderer: &mut Renderer,
    surface: &mut wgpu::Surface<'static>,
    viewport: &Viewport,
    background_color: Color,
    on_pre_present: impl FnOnce(),
    #[cfg(windows)] lost: &std::sync::atomic::AtomicBool,
) -> Result<(), compositor::SurfaceError> {
    #[cfg(windows)]
    let check_device = || {
        if lost.load(std::sync::atomic::Ordering::Acquire) {
            Err(compositor::SurfaceError::DeviceLost)
        } else {
            Ok(())
        }
    };
    #[cfg(windows)]
    check_device()?;
    let frame = surface.get_current_texture();
    #[cfg(windows)]
    check_device()?;
    match frame {
        Ok(frame) => {
            let view = &frame
                .texture
                .create_view(&wgpu::TextureViewDescriptor::default());

            let _submission = renderer.present(
                Some(background_color),
                frame.texture.format(),
                view,
                viewport,
            );

            #[cfg(windows)]
            check_device()?;
            // Present the frame
            on_pre_present();
            frame.present();
            #[cfg(windows)]
            {
                static FIRST: std::sync::Once = std::sync::Once::new();
                FIRST.call_once(|| folio_startup_mark("first present submitted"));
            }

            Ok(())
        }
        Err(error) => match error {
            wgpu::SurfaceError::Timeout => {
                Err(compositor::SurfaceError::Timeout)
            }
            wgpu::SurfaceError::Outdated => {
                Err(compositor::SurfaceError::Outdated)
            }
            wgpu::SurfaceError::Lost => Err(compositor::SurfaceError::Lost),
            wgpu::SurfaceError::OutOfMemory => {
                Err(compositor::SurfaceError::OutOfMemory)
            }
            wgpu::SurfaceError::Other => Err(compositor::SurfaceError::Other),
        },
    }
}

impl graphics::Compositor for Compositor {
    type Renderer = Renderer;
    type Surface = wgpu::Surface<'static>;

    async fn with_backend(
        settings: graphics::Settings,
        _display: impl compositor::Display,
        compatible_window: impl compositor::Window,
        shell: Shell,
        backend: Option<&str>,
    ) -> Result<Self, graphics::Error> {
        match backend {
            None | Some("wgpu") | Some("dx12-deferred") | Some("dx12-deferred-hwnd") | Some("dx12-hwnd") => {
                let mut settings = Settings::from(settings);

                if let Some(backends) = wgpu::Backends::from_env() {
                    settings.backends = backends;
                }

                if let Some(present_mode) = settings::present_mode_from_env() {
                    settings.present_mode = present_mode;
                }

                let deferred = cfg!(windows)
                    && matches!(backend, Some("dx12-deferred" | "dx12-deferred-hwnd"));
                let force_hwnd = cfg!(windows)
                    && matches!(backend, Some("dx12-deferred-hwnd" | "dx12-hwnd"));
                if deferred || force_hwnd { settings.backends = wgpu::Backends::DX12; }
                let mut options = wgpu::BackendOptions::from_env_or_default();
                if force_hwnd {
                    options.dx12.presentation_system = wgpu::wgt::Dx12SwapchainKind::DxgiFromHwnd;
                }
                Ok(Compositor::request_with_fallback(
                    settings, (!deferred).then_some(compatible_window), shell, options,
                ).await?)
            }
            Some(backend) => Err(graphics::Error::GraphicsAdapterNotFound {
                backend: "wgpu",
                reason: error::Reason::DidNotMatch {
                    preferred_backend: backend.to_owned(),
                },
            }),
        }
    }

    fn create_renderer(&self) -> Self::Renderer {
        Renderer::new(
            self.engine.clone(),
            self.settings.default_font,
            self.settings.default_text_size,
        )
    }

    fn create_surface<W: compositor::Window + Clone>(
        &mut self,
        window: W,
        width: u32,
        height: u32,
    ) -> Self::Surface {
        self.try_create_surface(window, width, height).expect("Create surface")
    }

    fn try_create_surface<W: compositor::Window + Clone>(
        &mut self,
        window: W,
        width: u32,
        height: u32,
    ) -> Result<Self::Surface, String> {
        let mut surface = self
            .instance
            .create_surface(window)
            .map_err(|error| error.to_string())?;
        folio_startup_mark("wgpu surface created");

        if width > 0 && height > 0 {
            let capabilities = surface.get_capabilities(&self.adapter);
            if !capabilities.formats.contains(&self.format)
                || (self.alpha_mode != wgpu::CompositeAlphaMode::Auto && !capabilities.alpha_modes.contains(&self.alpha_mode))
                || (!matches!(self.settings.present_mode, wgpu::PresentMode::AutoVsync | wgpu::PresentMode::AutoNoVsync)
                    && !capabilities.present_modes.contains(&self.settings.present_mode))
            {
                return Err("The current GPU configuration cannot present to this window".into());
            }
            let limit = self.engine.device.limits().max_texture_dimension_2d;
            if width > limit || height > limit {
                return Err("Window surface exceeds the GPU size limit".into());
            }
            #[cfg(windows)]
            {
                // Surface::configure reports creation errors through wgpu's
                // device error sink, whose default handler panics (release
                // builds abort). Capture synchronous errors in native DX12
                // creation instead, so the host can fall back safely.
                use futures::FutureExt;
                let device = self.engine.device.clone();
                device.push_error_scope(wgpu::ErrorFilter::Validation);
                device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
                device.push_error_scope(wgpu::ErrorFilter::Internal);
                self.configure_surface(&mut surface, width, height);
                let errors = [
                    device.pop_error_scope().now_or_never(),
                    device.pop_error_scope().now_or_never(),
                    device.pop_error_scope().now_or_never(),
                ];
                for error in errors {
                    // The native wgpu-core backend resolves pop_error_scope
                    // immediately; no GPU work is submitted by configure.
                    match error {
                        Some(Some(error)) => return Err(error.to_string()),
                        Some(None) => {}
                        None => return Err("GPU surface error scope did not resolve".into()),
                    }
                }
                if self.device_lost() {
                    return Err("GPU device lost while configuring window".into());
                }
            }
            #[cfg(not(windows))]
            self.configure_surface(&mut surface, width, height);
            folio_startup_mark("wgpu surface configured");
        }

        Ok(surface)
    }

    fn configure_surface(
        &mut self,
        surface: &mut Self::Surface,
        width: u32,
        height: u32,
    ) {
        surface.configure(
            &self.engine.device,
            &wgpu::SurfaceConfiguration {
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                format: self.format,
                present_mode: self.settings.present_mode,
                width,
                height,
                alpha_mode: self.alpha_mode,
                view_formats: vec![],
                desired_maximum_frame_latency: 1,
            },
        );
    }

    #[cfg(windows)]
    fn uses_direct_composition(&self) -> bool {
        self.direct_composition
    }

    #[cfg(windows)]
    fn device_lost(&self) -> bool {
        self.lost.load(std::sync::atomic::Ordering::Acquire)
    }

    fn information(&self) -> compositor::Information {
        let information = self.adapter.get_info();

        compositor::Information {
            adapter: information.name,
            backend: format!("{:?}", information.backend),
        }
    }

    fn present(
        &mut self,
        renderer: &mut Self::Renderer,
        surface: &mut Self::Surface,
        viewport: &Viewport,
        background_color: Color,
        on_pre_present: impl FnOnce(),
    ) -> Result<(), compositor::SurfaceError> {
        present(
            renderer,
            surface,
            viewport,
            background_color,
            on_pre_present,
            #[cfg(windows)]
            &self.lost,
        )?;
        #[cfg(all(windows, debug_assertions))]
        if std::env::var_os("FOLIO_TEST_GPU_LOSS").as_deref()
            == Some(std::ffi::OsStr::new("1"))
        {
            // Test the real callback without touching hardware or other apps.
            self.engine.device.destroy();
            let _ = self.engine.device.poll(wgpu::PollType::Wait {
                submission_index: None,
                timeout: Some(std::time::Duration::from_secs(2)),
            });
        }

        #[cfg(windows)]
        if self.device_lost() {
            return Err(compositor::SurfaceError::DeviceLost);
        }
        Ok(())
    }

    fn screenshot(
        &mut self,
        renderer: &mut Self::Renderer,
        viewport: &Viewport,
        background_color: Color,
    ) -> Vec<u8> {
        renderer.screenshot(viewport, background_color)
    }
}

fn folio_startup_mark(label: &'static str) {
    let Some(path) = std::env::var_os("FOLIO_TRACE") else {
        return;
    };

    use std::collections::HashSet;
    use std::sync::Mutex;
    static SEEN: Mutex<Option<HashSet<&'static str>>> = Mutex::new(None);
    let Ok(mut seen) = SEEN.lock() else {
        return;
    };
    if !seen.get_or_insert_with(HashSet::new).insert(label) {
        return;
    }
    drop(seen);

    let Ok(mut file) = std::fs::File::options()
        .create(true)
        .append(true)
        .open(path)
    else {
        return;
    };
    use std::io::Write;
    let _ = writeln!(file, "{:9.1} {label}", ms_since_process_creation());
}

#[allow(unsafe_code)]
fn ms_since_process_creation() -> f64 {
    #[cfg(windows)]
    unsafe {
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetCurrentProcess() -> *mut std::ffi::c_void;
            fn GetProcessTimes(
                process: *mut std::ffi::c_void,
                created: *mut u64,
                exited: *mut u64,
                kernel: *mut u64,
                user: *mut u64,
            ) -> i32;
            fn GetSystemTimeAsFileTime(now: *mut u64);
        }

        let mut created = 0u64;
        let mut exited = 0u64;
        let mut kernel = 0u64;
        let mut user = 0u64;
        if GetProcessTimes(
            GetCurrentProcess(),
            &mut created,
            &mut exited,
            &mut kernel,
            &mut user,
        ) == 0
        {
            return 0.0;
        }
        let mut now = 0u64;
        GetSystemTimeAsFileTime(&mut now);
        now.saturating_sub(created) as f64 / 10_000.0
    }
    #[cfg(not(windows))]
    {
        use std::sync::OnceLock;
        use std::time::Instant;
        static START: OnceLock<Instant> = OnceLock::new();
        START.get_or_init(Instant::now).elapsed().as_secs_f64() * 1000.0
    }
}
