//! Picking a GPU and opening a device.

/// An adapter with its device and queue.
pub struct Gpu {
    pub instance: wgpu::Instance,
    pub adapter: wgpu::Adapter,
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    /// True when no hardware GPU was found and a software rasterizer is in use
    /// (a virtual machine, a remote session). Hosts should render less.
    pub software: bool,
}

impl Gpu {
    /// The instance to create surfaces from before calling `new`.
    ///
    /// Two environment variables exist for troubleshooting:
    /// `METABALLS_BACKEND` = `dx12`, `vulkan` or `gl` forces a graphics API, and
    /// `METABALLS_SWAPCHAIN=visual` makes Direct3D present through a
    /// DirectComposition visual instead of straight to the window.
    pub fn instance() -> wgpu::Instance {
        let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
        // Direct3D 12 on Windows (present everywhere, has a software fallback),
        // Vulkan elsewhere, OpenGL ES as the last resort.
        desc.backends = match std::env::var("METABALLS_BACKEND").as_deref() {
            Ok("dx12") => wgpu::Backends::DX12,
            Ok("vulkan") => wgpu::Backends::VULKAN,
            Ok("gl") => wgpu::Backends::GL,
            _ if cfg!(windows) => wgpu::Backends::DX12 | wgpu::Backends::VULKAN,
            _ => wgpu::Backends::VULKAN | wgpu::Backends::GL,
        };
        if std::env::var("METABALLS_SWAPCHAIN").as_deref() == Ok("visual") {
            desc.backend_options.dx12.presentation_system = wgpu::Dx12SwapchainKind::DxgiFromVisual;
        }
        wgpu::Instance::new(desc)
    }

    /// `low_power` asks for the integrated GPU on machines that have two; a
    /// wallpaper does not need the fast one, and waking it costs battery.
    pub async fn new(instance: wgpu::Instance, surface: Option<&wgpu::Surface<'_>>, low_power: bool) -> Result<Gpu, String> {
        let options = |fallback: bool| wgpu::RequestAdapterOptions {
            power_preference: if low_power { wgpu::PowerPreference::LowPower } else { wgpu::PowerPreference::HighPerformance },
            force_fallback_adapter: fallback,
            compatible_surface: surface,
            ..Default::default()
        };
        let (adapter, software) = match instance.request_adapter(&options(false)).await {
            Ok(a) => {
                let cpu = a.get_info().device_type == wgpu::DeviceType::Cpu;
                (a, cpu)
            }
            Err(first) => match instance.request_adapter(&options(true)).await {
                Ok(a) => (a, true),
                Err(second) => return Err(format!("no usable GPU: {first}; software fallback: {second}")),
            },
        };
        let mut required_features = wgpu::Features::empty();
        if !software && adapter.features().contains(wgpu::Features::TIMESTAMP_QUERY) {
            required_features |= wgpu::Features::TIMESTAMP_QUERY;
        }
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("metaballs"),
                required_features,
                required_limits: adapter.limits(),
                memory_hints: wgpu::MemoryHints::MemoryUsage,
                ..Default::default()
            })
            .await
            .map_err(|e| format!("could not open the GPU device: {e}"))?;
        Ok(Gpu { instance, adapter, device, queue, software })
    }

    /// Short description for logs and the settings window.
    pub fn describe(&self) -> String {
        let i = self.adapter.get_info();
        format!("{} ({:?}, {:?})", i.name, i.backend, i.device_type)
    }
}
