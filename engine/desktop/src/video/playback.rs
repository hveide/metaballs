//! A single Media Foundation reader for all monitors. The bounded queue
//! hides MP4 seeks at the wrap and backpressures the decoder while covered.
//! On the DXGI path pixels stay on the GPU from decoding to presentation.
use super::{mf::Media, Clip};
use std::sync::mpsc::{self, Receiver, SyncSender, TryRecvError};
use std::time::Instant;
use windows::core::{Interface, Result as WinResult, GUID};
use windows::Win32::Foundation::{HMODULE, HWND};
use windows::Win32::Graphics::{
    Direct3D::*,
    Direct3D11::*,
    Dxgi::{Common::*, *},
};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows_sys::Win32::Foundation::HWND as RawWindow;
use windows_sys::Win32::UI::WindowsAndMessaging as wm;

const STREAM: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;

enum Pixels {
    // Hold the originating sample until CopySubresourceRegion is queued.
    // The allocator can then recycle its decoder surface.
    Texture { texture: ID3D11Texture2D, index: u32, _sample: IMFSample },
    Bgra(Vec<u8>),
}
// SAFETY: both the reader and presentation thread enter the same COM MTA.
// Samples are moved, never accessed concurrently. The D3D11 immediate
// context has multithread protection enabled before the decoder is opened.
unsafe impl Send for Pixels {}

unsafe fn unpack(sample: IMFSample, stride: i32, coded_height: u32, c: Clip) -> Result<Pixels, String> {
    let buf = sample.GetBufferByIndex(0).map_err(err)?;
    if let Ok(dx) = buf.cast::<IMFDXGIBuffer>() {
        let mut raw = std::ptr::null_mut();
        dx.GetResource(&ID3D11Texture2D::IID, &mut raw).map_err(err)?;
        let texture = ID3D11Texture2D::from_raw(raw);
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        texture.GetDesc(&mut desc);
        if desc.Width >= c.width && desc.Height >= c.height && matches!(desc.Format, DXGI_FORMAT_B8G8R8A8_UNORM | DXGI_FORMAT_B8G8R8A8_TYPELESS)
        {
            return Ok(Pixels::Texture { texture, index: dx.GetSubresourceIndex().map_err(err)?, _sample: sample });
        }
    }

    // Some codecs only expose system memory. Normalize signed pitch once
    // per frame, even when presenting on more than one monitor.
    let row = c.width as usize * 4;
    let mut dst = vec![0u8; row * c.height as usize];
    let mut ptr = std::ptr::null_mut();
    let mut copy = |ptr: *const u8, pitch: i32| -> Result<(), String> {
        if ptr.is_null() || (pitch.unsigned_abs() as usize) < row {
            return Err("Invalid video stride".into());
        }
        for (i, line) in dst.chunks_exact_mut(row).enumerate() {
            std::ptr::copy_nonoverlapping(ptr.offset(i as isize * pitch as isize), line.as_mut_ptr(), row);
        }
        Ok(())
    };
    if let Ok(flat) = buf.cast::<IMF2DBuffer>() {
        let mut pitch = 0;
        flat.Lock2D(&mut ptr, &mut pitch).map_err(err)?;
        let result = copy(ptr, pitch);
        flat.Unlock2D().map_err(err)?;
        result?;
    } else {
        let buf = sample.ConvertToContiguousBuffer().map_err(err)?;
        let mut len = 0;
        buf.Lock(&mut ptr, None, Some(&mut len)).map_err(err)?;
        let pitch = stride.unsigned_abs() as usize;
        let result = if pitch * c.height as usize <= len as usize && !ptr.is_null() {
            let rows = (len as usize / pitch.max(1)).min(coded_height as usize);
            let start = if stride < 0 { ptr.add(pitch * (rows - 1)) } else { ptr };
            copy(start, stride)
        } else {
            Err("Truncated video sample".into())
        };
        buf.Unlock().map_err(err)?;
        result?;
    }
    Ok(Pixels::Bgra(dst))
}

fn err(e: impl std::fmt::Display) -> String {
    format!("Video playback failed. {e}")
}

unsafe fn read_loop(
    media: &Media,
    clip: Clip,
    device: Option<&ID3D11Device>,
    tx: &SyncSender<Result<Pixels, String>>,
    sent: &mut bool,
) -> Result<(), String> {
    let attrs = media.attributes().map_err(err)?;
    if let Some(device) = device {
        let (mgr, token) = media.manager().map_err(err)?;
        mgr.ResetDevice(device, token).map_err(err)?;
        attrs.SetUnknown(&MF_SOURCE_READER_D3D_MANAGER, &mgr).map_err(err)?;
        attrs.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1).map_err(err)?;
        attrs.SetUINT32(&MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING, 1).map_err(err)?;
    } else {
        attrs.SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1).map_err(err)?;
    }
    let source = media.reader(&clip.path(), &attrs).map_err(err)?;
    let target = media.media_type(if device.is_some() { &MFVideoFormat_ARGB32 } else { &MFVideoFormat_RGB32 }).map_err(err)?;
    source.SetCurrentMediaType(STREAM, None, &target).map_err(err)?;
    let mut stride = 0;
    let mut coded_height = 0;
    let mut count = 0;
    let mut empty = 0;
    loop {
        let mut flags = 0;
        let mut sample = None;
        source.ReadSample(STREAM, 0, None, Some(&mut flags), None, Some(&mut sample)).map_err(err)?;
        if flags & MF_SOURCE_READERF_ERROR.0 as u32 != 0 {
            return Err("The video decoder failed.".into());
        }
        if stride == 0 || flags & MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0 as u32 != 0 {
            let mt = source.GetCurrentMediaType(STREAM).map_err(err)?;
            let frame_size = mt.GetUINT64(&MF_MT_FRAME_SIZE).map_err(err)?;
            let width = (frame_size >> 32) as u32;
            coded_height = frame_size as u32;
            let subtype = mt.GetGUID(&MF_MT_SUBTYPE).map_err(err)?;
            // H.264 decoders may report the padded macroblock surface rather
            // than the aperture. Our own clips always start at the origin.
            if !(clip.width..=clip.width.next_multiple_of(16)).contains(&width)
                || !(clip.height..=clip.height.next_multiple_of(16)).contains(&coded_height)
                || ![MFVideoFormat_ARGB32, MFVideoFormat_RGB32].contains(&subtype)
            {
                return Err(format!("Unexpected {}×{} video surface ({subtype:?}) for {}×{}.", width, coded_height, clip.width, clip.height));
            }
            stride = mt.GetUINT32(&MF_MT_DEFAULT_STRIDE).map(|s| s as i32).unwrap_or(-(width as i32) * 4);
        }
        if let Some(s) = sample {
            let pixels = unpack(s, stride, coded_height, clip)?;
            if tx.send(Ok(pixels)).is_err() {
                return Ok(());
            }
            *sent = true;
            count += 1;
            empty = 0;
        } else {
            empty += 1;
            if empty > 32 {
                return Err("The video has no readable frames.".into());
            }
        }
        if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 || count == clip.frames() {
            if count != clip.frames() {
                return Err(format!("Truncated video. Expected {} frames, found {count}.", clip.frames()));
            }
            source.SetCurrentPosition(&GUID::zeroed(), &PROPVARIANT::from(0i64)).map_err(err)?;
            count = 0;
        }
    }
}

fn decode(clip: Clip, device: Option<ID3D11Device>, tx: &SyncSender<Result<Pixels, String>>) -> Result<(), String> {
    let media = Media::new()?;
    let mut sent = false;
    unsafe {
        if let Some(d) = device.as_ref() {
            match read_loop(&media, clip, Some(d), tx, &mut sent) {
                Err(e) if !sent => crate::info!("DXGI video unavailable, trying system memory: {e}"),
                result => return result,
            }
        }
        read_loop(&media, clip, None, tx, &mut sent)
    }
}

unsafe fn graphics(low_power: bool) -> WinResult<(ID3D11Device, ID3D11DeviceContext, IDXGIFactory2)> {
    let factory: IDXGIFactory2 = CreateDXGIFactory1()?;
    let preference = if low_power { DXGI_GPU_PREFERENCE_MINIMUM_POWER } else { DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE };
    let adapter: IDXGIAdapter =
        factory.cast::<IDXGIFactory6>().and_then(|f| f.EnumAdapterByGpuPreference(0, preference)).or_else(|_| factory.EnumAdapters(0))?;
    let mut device = None;
    D3D11CreateDevice(
        &adapter,
        D3D_DRIVER_TYPE_UNKNOWN,
        HMODULE::default(),
        D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
        None,
        D3D11_SDK_VERSION,
        Some(&mut device),
        None,
        None,
    )?;
    let device = device.unwrap();
    let context = device.GetImmediateContext()?;
    let mt = context.cast::<ID3D11Multithread>().or_else(|_| device.cast::<ID3D11Multithread>())?;
    let _ = mt.SetMultithreadProtected(true);
    Ok((device, context, factory))
}

// The child owns its own flip chain. The parent's wgpu swapchain stays idle
// and can resume directly when the user chooses Live or decoding fails.
pub struct Display {
    chain: Option<IDXGISwapChain1>,
    child: RawWindow,
    size: (u32, u32),
    crop: D3D11_BOX,
    pub frames: u64,
}

impl Drop for Display {
    fn drop(&mut self) {
        self.chain.take();
        unsafe {
            wm::DestroyWindow(self.child);
        }
    }
}

impl Display {
    pub fn size(&self) -> (u32, u32) {
        (self.crop.right - self.crop.left, self.crop.bottom - self.crop.top)
    }
}

type Graphics = (ID3D11Device, ID3D11DeviceContext, IDXGIFactory2);

pub struct Player {
    pub clip: Clip,
    rx: Receiver<Result<Pixels, String>>,
    current: Option<Pixels>,
    graphics: Option<Graphics>,
    _media: Media,
    pub frames: u64,
    pub waits: u64,
    waiting: Option<Instant>,
}

impl Player {
    pub fn new(clip: Clip, low_power: bool, software: bool) -> Result<Self, String> {
        if !clip.valid() || !clip.path().is_file() {
            return Err("Saved video is missing or invalid. Bake it again.".into());
        }
        let media = Media::new()?;
        let graphics = if software { None } else { unsafe { graphics(low_power) }.ok() };
        let device = graphics.as_ref().map(|g| g.0.clone());
        let (tx, rx) = mpsc::sync_channel(4);
        std::thread::Builder::new()
            .name("video-decode".into())
            .spawn(move || {
                if let Err(e) = decode(clip, device, &tx) {
                    let _ = tx.send(Err(e));
                }
            })
            .map_err(err)?;
        Ok(Self { clip, rx, current: None, graphics, _media: media, frames: 0, waits: 0, waiting: None })
    }

    pub fn uses_dxgi(&self) -> bool {
        self.graphics.is_some()
    }

    pub fn path_name(&self) -> &'static str {
        match self.current {
            None => "Opening MP4",
            Some(Pixels::Texture { .. }) => "Media Foundation · DXGI",
            Some(Pixels::Bgra(_)) => "Media Foundation · CPU copy",
        }
    }

    pub fn next(&mut self) -> Result<bool, String> {
        match self.rx.try_recv() {
            Ok(pixels) => {
                self.current = Some(pixels?);
                self.frames += 1;
                self.waiting = None;
                Ok(true)
            }
            Err(TryRecvError::Disconnected) => Err("Video decoder stopped.".into()),
            Err(TryRecvError::Empty) => {
                self.waits += 1;
                if self.waiting.get_or_insert_with(Instant::now).elapsed().as_secs() > 10 {
                    return Err("The decoder did not produce video frames.".into());
                }
                Ok(false)
            }
        }
    }

    pub unsafe fn show(&self, target: &mut Option<Display>, parent: RawWindow, size: (u32, u32)) -> Result<(), String> {
        use windows_sys::Win32::Graphics::Gdi::*;
        let Some(pixels) = &self.current else { return Ok(()) };
        let (w, h) = size;
        if w == 0 || h == 0 {
            return Ok(());
        }
        if target.as_ref().is_none_or(|t| t.size != size) {
            let (x, y, cw, ch) = super::crop(self.clip.size(), size);
            let child = wm::CreateWindowExW(
                wm::WS_EX_NOACTIVATE,
                windows_sys::core::w!("Static"),
                std::ptr::null(),
                wm::WS_CHILD | wm::WS_DISABLED,
                0,
                0,
                w as i32,
                h as i32,
                parent,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null(),
            );
            if child.is_null() {
                return Err("Could not create the video surface.".into());
            }
            let mut display = Display {
                chain: None,
                child,
                size,
                crop: D3D11_BOX { left: x, top: y, right: x + cw, bottom: y + ch, front: 0, back: 1 },
                frames: 0,
            };
            if let Some((device, _, factory)) = &self.graphics {
                let desc = DXGI_SWAP_CHAIN_DESC1 {
                    Width: cw,
                    Height: ch,
                    Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                    BufferCount: 2,
                    Scaling: DXGI_SCALING_STRETCH,
                    SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
                    AlphaMode: DXGI_ALPHA_MODE_IGNORE,
                    ..Default::default()
                };
                display.chain = Some(factory.CreateSwapChainForHwnd(device, HWND(child), &desc, None, None).map_err(err)?);
            }
            wm::ShowWindow(child, wm::SW_SHOWNOACTIVATE);
            *target = Some(display);
        }
        let display = target.as_mut().unwrap();
        let crop = &display.crop;
        if let (Some(chain), Some((_, context, _))) = (&display.chain, &self.graphics) {
            let back: ID3D11Texture2D = chain.GetBuffer(0).map_err(err)?;
            match pixels {
                Pixels::Texture { texture, index, .. } => context.CopySubresourceRegion(&back, 0, 0, 0, 0, texture, *index, Some(crop)),
                Pixels::Bgra(data) => {
                    let offset = 4 * (crop.top * self.clip.width + crop.left) as usize;
                    context.UpdateSubresource(&back, 0, None, data.as_ptr().add(offset).cast(), self.clip.width * 4, 0);
                }
            }
            chain.Present(0, DXGI_PRESENT(0)).ok().map_err(err)?;
        } else if let Pixels::Bgra(data) = pixels {
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: self.clip.width as i32,
                    biHeight: -(self.clip.height as i32),
                    biPlanes: 1,
                    biBitCount: 32,
                    ..Default::default()
                },
                ..Default::default()
            };
            let dc = GetDC(display.child);
            if dc.is_null() {
                return Err("Video window was lost.".into());
            }
            let (cw, ch) = display.size();
            let ok = StretchDIBits(
                dc,
                0,
                0,
                w as i32,
                h as i32,
                crop.left as i32,
                crop.top as i32,
                cw as i32,
                ch as i32,
                data.as_ptr().cast(),
                &info,
                DIB_RGB_COLORS,
                SRCCOPY,
            );
            ReleaseDC(display.child, dc);
            if ok == 0 || ok == -1 {
                return Err("Video display failed.".into());
            }
        }
        display.frames += 1;
        Ok(())
    }
}
