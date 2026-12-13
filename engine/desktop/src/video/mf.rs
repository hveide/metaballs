//! The native Windows codec backend. Resolve Media Foundation lazily so
//! Windows N without the media pack can still start and run Live mode.
use super::{Clip, Path};
use libloading::os::windows::{Library, LOAD_LIBRARY_SEARCH_SYSTEM32};
use std::os::windows::ffi::OsStrExt;
use windows::core::{Interface, Result as WinResult, GUID, HRESULT};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};

type Create<T> = unsafe extern "system" fn(*mut Option<T>) -> HRESULT;
type Reader = unsafe extern "system" fn(*const u16, *mut std::ffi::c_void, *mut Option<IMFSourceReader>) -> HRESULT;
type Writer = unsafe extern "system" fn(*const u16, *mut std::ffi::c_void, *mut std::ffi::c_void, *mut Option<IMFSinkWriter>) -> HRESULT;

pub(super) struct Media {
    plat: Library,
    rw: Library,
    shutdown: unsafe extern "system" fn() -> HRESULT,
    sample: Create<IMFSample>,
    buffer: unsafe extern "system" fn(u32, *mut Option<IMFMediaBuffer>) -> HRESULT,
}

fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain([0]).collect()
}
fn missing(e: impl std::fmt::Display) -> String {
    format!("Windows Media Foundation is unavailable. Check the Media Feature Pack. {e}")
}

impl Media {
    // COM interfaces from this module are released before the Media owner.
    pub fn new() -> Result<Self, String> {
        unsafe {
            let load = |dll| Library::load_with_flags(dll, LOAD_LIBRARY_SEARCH_SYSTEM32).map_err(missing);
            let plat = load("mfplat.dll")?;
            let rw = load("mfreadwrite.dll")?;
            let startup = *plat.get::<unsafe extern "system" fn(u32, u32) -> HRESULT>(b"MFStartup").map_err(missing)?;
            let shutdown = *plat.get(b"MFShutdown").map_err(missing)?;
            let sample = *plat.get(b"MFCreateSample").map_err(missing)?;
            let buffer = *plat.get(b"MFCreateMemoryBuffer").map_err(missing)?;
            CoInitializeEx(None, COINIT_MULTITHREADED).ok().map_err(missing)?;
            if let Err(e) = startup(MF_VERSION, MFSTARTUP_FULL).ok() {
                CoUninitialize();
                return Err(missing(e));
            }
            Ok(Self { plat, rw, shutdown, sample, buffer })
        }
    }

    pub unsafe fn attributes(&self) -> WinResult<IMFAttributes> {
        let create = self
            .plat
            .get::<unsafe extern "system" fn(*mut Option<IMFAttributes>, u32) -> HRESULT>(b"MFCreateAttributes")
            .map_err(|_| windows::core::Error::from(windows::Win32::Foundation::E_NOTIMPL))?;
        let mut attrs = None;
        create(&mut attrs, 4).ok()?;
        Ok(attrs.unwrap())
    }

    pub unsafe fn media_type(&self, format: &GUID) -> WinResult<IMFMediaType> {
        let create = self
            .plat
            .get::<Create<IMFMediaType>>(b"MFCreateMediaType")
            .map_err(|_| windows::core::Error::from(windows::Win32::Foundation::E_NOTIMPL))?;
        let mut mt = None;
        create(&mut mt).ok()?;
        let mt = mt.unwrap();
        mt.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        mt.SetGUID(&MF_MT_SUBTYPE, format)?;
        Ok(mt)
    }

    pub unsafe fn manager(&self) -> WinResult<(IMFDXGIDeviceManager, u32)> {
        let create = self
            .plat
            .get::<unsafe extern "system" fn(*mut u32, *mut Option<IMFDXGIDeviceManager>) -> HRESULT>(b"MFCreateDXGIDeviceManager")
            .map_err(|_| windows::core::Error::from(windows::Win32::Foundation::E_NOTIMPL))?;
        let (mut token, mut mgr) = (0, None);
        create(&mut token, &mut mgr).ok()?;
        Ok((mgr.unwrap(), token))
    }

    pub unsafe fn reader(&self, path: &Path, attrs: &IMFAttributes) -> WinResult<IMFSourceReader> {
        let create = self
            .rw
            .get::<Reader>(b"MFCreateSourceReaderFromURL")
            .map_err(|_| windows::core::Error::from(windows::Win32::Foundation::E_NOTIMPL))?;
        let mut reader = None;
        create(wide(path).as_ptr(), attrs.as_raw(), &mut reader).ok()?;
        Ok(reader.unwrap())
    }

    unsafe fn writer(&self, path: &Path, c: Clip, hardware: bool) -> WinResult<(IMFSinkWriter, u32)> {
        let attrs = self.attributes()?;
        attrs.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, hardware as u32)?;
        let create = self
            .rw
            .get::<Writer>(b"MFCreateSinkWriterFromURL")
            .map_err(|_| windows::core::Error::from(windows::Win32::Foundation::E_NOTIMPL))?;
        let mut sink = None;
        create(wide(path).as_ptr(), std::ptr::null_mut(), attrs.as_raw(), &mut sink).ok()?;
        let sink = sink.unwrap();
        let format = |subtype| -> WinResult<IMFMediaType> {
            let mt = self.media_type(subtype)?;
            mt.SetUINT64(&MF_MT_FRAME_SIZE, pair(c.width, c.height))?;
            mt.SetUINT64(&MF_MT_FRAME_RATE, pair(c.options.fps, 1))?;
            mt.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pair(1, 1))?;
            mt.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
            mt.SetUINT32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32)?;
            mt.SetUINT32(&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0 as u32)?;
            mt.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32)?;
            mt.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32)?;
            Ok(mt)
        };
        let ty = format(&MFVideoFormat_H264)?;
        ty.SetUINT32(&MF_MT_AVG_BITRATE, c.bitrate())?;
        ty.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_High.0 as u32)?;
        let stream = sink.AddStream(&ty)?;
        let input = format(&MFVideoFormat_NV12)?;
        input.SetUINT32(&MF_MT_DEFAULT_STRIDE, c.width)?;
        sink.SetInputMediaType(stream, &input, None)?;
        sink.BeginWriting()?;
        Ok((sink, stream))
    }
}

pub(super) fn pair(a: u32, b: u32) -> u64 {
    ((a as u64) << 32) | b as u64
}

impl Drop for Media {
    fn drop(&mut self) {
        unsafe {
            let _ = (self.shutdown)();
            CoUninitialize();
        }
    }
}

pub(super) struct Encoder {
    writer: IMFSinkWriter,
    media: Media,
    stream: u32,
    clip: Clip,
    frame: i64,
}

impl Encoder {
    pub fn new(path: &Path, c: Clip) -> Result<Self, String> {
        let media = Media::new()?;
        let (writer, stream) = unsafe {
            media.writer(path, c, true).or_else(|_| {
                let _ = std::fs::remove_file(path);
                media.writer(path, c, false)
            })
        }
        .map_err(|e| format!("Cannot start the H.264 encoder ({}×{}, {} fps). Try Balanced or 30 fps. {e}", c.width, c.height, c.options.fps))?;
        Ok(Self { writer, stream, clip: c, frame: 0, media })
    }

    pub fn write(&mut self, pixels: &[u8]) -> Result<(), String> {
        unsafe { self.add(pixels) }.map_err(|e| format!("Encoding frame {} failed. {e}", self.frame))
    }

    unsafe fn add(&mut self, pixels: &[u8]) -> WinResult<()> {
        let (w, h) = self.clip.size();
        let len = w * h * 3 / 2;
        let mut buf = None;
        (self.media.buffer)(len, &mut buf).ok()?;
        let buf = buf.unwrap();
        let mut ptr = std::ptr::null_mut();
        buf.Lock(&mut ptr, None, None)?;
        super::nv12(pixels, std::slice::from_raw_parts_mut(ptr, len as usize), w as usize);
        buf.Unlock()?;
        buf.SetCurrentLength(len)?;
        let mut sample = None;
        (self.media.sample)(&mut sample).ok()?;
        let sample = sample.unwrap();
        sample.AddBuffer(&buf)?;
        let time = |i: i64| i * 10_000_000 / i64::from(self.clip.options.fps);
        sample.SetSampleTime(time(self.frame))?;
        sample.SetSampleDuration(time(self.frame + 1) - time(self.frame))?;
        self.writer.WriteSample(self.stream, &sample)?;
        self.frame += 1;
        Ok(())
    }

    pub fn finish(self) -> Result<(), String> {
        unsafe { self.writer.Finalize() }.map_err(|e| format!("Could not finish the MP4. {e}"))
    }
}
