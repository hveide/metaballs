//! Windows host: draws the wallpaper in windows placed between the desktop
//! background and the desktop icons, one per monitor.
//!
//! Power rules, in order of how much they save:
//!  - nothing is rendered while the session is locked or disconnected, the
//!    display is off, the user paused it, or battery saver is on
//!  - skip monitors hidden by one or more windows
//!  - frames are timed with a high-resolution waitable timer, so the process
//!    sleeps between frames without raising the system timer rate
//!  - on battery the frame rate is capped (see `runner::PowerPlan`)

use crate::config::{self, Config};
use crate::coverage::{Coverage, Rect};
mod telemetry;

use crate::info;
use crate::video::{Clip, playback::{Display,Player}};
use crate::pacing::Pacer;
use crate::profile::{self, Recorder};
use metaballs_render::output::FrameTimings;
use serde_json::json;
use crate::runner::{stabilize_dt, Engine, Output, PowerPlan, Shown};
use metaballs_render::Gpu;
use std::ffi::c_void;
use std::num::NonZeroIsize;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU32, Ordering};
use std::sync::OnceLock;
use std::time::Instant;
use windows_sys::core::{BOOL, GUID};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Dwm::{DwmGetCompositionTimingInfo, DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DWM_TIMING_INFO};
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows_sys::Win32::System::Power::*;
use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows_sys::Win32::System::Registry::*;
use windows_sys::Win32::System::RemoteDesktop::WTSRegisterSessionNotification;
use windows_sys::Win32::System::Threading::*;
use windows_sys::Win32::UI::HiDpi::*;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON};
use windows_sys::Win32::UI::Shell::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const WALLPAPER_CLASS: &str = "MetaballsWallpaper";
const CONTROL_CLASS: &str = "MetaballsControl";
const MUTEX_NAME: &str = "Local\\MetaballsWallpaper";
const SETTINGS_MUTEX: &str = "Local\\MetaballsSettings";
const WM_TRAY: u32 = WM_APP + 1;
const WM_PROFILE: u32 = WM_APP + 2;
const NO_REQUEST: u32 = u32::MAX;
static PROFILE_REQUEST: AtomicU32 = AtomicU32::new(NO_REQUEST);
const MENU_SETTINGS: usize = 1;
const MENU_PAUSE: usize = 2;
const MENU_QUIT: usize = 3;

// Set by the window procedures, read by the main loop.
static LOCKED: AtomicBool = AtomicBool::new(false);
static DISPLAY_OFF: AtomicBool = AtomicBool::new(false);
static SUSPENDED: AtomicBool = AtomicBool::new(false);
static REATTACH: AtomicBool = AtomicBool::new(false);
static OPEN_SETTINGS: AtomicBool = AtomicBool::new(false);
static TOGGLE_PAUSE: AtomicBool = AtomicBool::new(false);
static PAUSED_NOW: AtomicBool = AtomicBool::new(false);
static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);
static DEVICE_LOST: AtomicBool = AtomicBool::new(false);
// For restarting after a failure: what to release first, and how long this run has lasted.
static IS_WALLPAPER: AtomicBool = AtomicBool::new(false);
static MUTEX: AtomicPtr<c_void> = AtomicPtr::new(null_mut());
static CONTROL: AtomicPtr<c_void> = AtomicPtr::new(null_mut());
static STARTED: OnceLock<Instant> = OnceLock::new();

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

unsafe fn class_name(hwnd: HWND) -> String {
    let mut buf = [0u16; 64];
    let n = GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32).max(0) as usize;
    String::from_utf16_lossy(&buf[..n])
}

// ---------------------------------------------------------------- desktop attachment

#[derive(Clone, Copy, Debug, PartialEq)]
enum Layout {
    /// Windows 10 and Windows 11 up to 23H2: a WorkerW window behind the icons.
    Classic,
    /// Windows 11 24H2 and later: icons and wallpaper are both children of Progman.
    Raised,
    /// Neither was found; draw directly inside Progman.
    Fallback,
    /// An ordinary window, for testing.
    Window,
}

#[derive(Clone, Copy)]
struct Host {
    layout: Layout,
    parent: HWND,
    /// Raised layout: the icon view our windows must stay below, and the
    /// static wallpaper they must stay above.
    def_view: HWND,
    static_wallpaper: HWND,
}

unsafe extern "system" fn find_def_view_owner(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let view = FindWindowExW(hwnd, null_mut(), wide("SHELLDLL_DefView").as_ptr(), null());
    if !view.is_null() {
        *(lparam as *mut HWND) = hwnd;
        return 0;
    }
    1
}

/// Ask Explorer to split the desktop into layers and find where to draw.
unsafe fn find_host() -> Option<Host> {
    let progman = FindWindowW(wide("Progman").as_ptr(), null());
    if progman.is_null() {
        return None;
    }
    // Undocumented but long-lived: this message makes Explorer create the
    // WorkerW layer that sits behind the icons.
    let mut result = 0usize;
    SendMessageTimeoutW(progman, 0x052C, 0xD, 0x1, SMTO_NORMAL, 1000, &mut result);
    SendMessageTimeoutW(progman, 0x052C, 0, 0, SMTO_NORMAL, 1000, &mut result);

    let worker = wide("WorkerW");
    for _ in 0..20 {
        let view_in_progman = FindWindowExW(progman, null_mut(), wide("SHELLDLL_DefView").as_ptr(), null());
        let worker_in_progman = FindWindowExW(progman, null_mut(), worker.as_ptr(), null());
        if !view_in_progman.is_null() && !worker_in_progman.is_null() {
            return Some(Host { layout: Layout::Raised, parent: progman, def_view: view_in_progman, static_wallpaper: worker_in_progman });
        }
        let mut owner: HWND = null_mut();
        EnumWindows(Some(find_def_view_owner), &mut owner as *mut HWND as LPARAM);
        if !owner.is_null() && owner != progman {
            let behind = FindWindowExW(null_mut(), owner, worker.as_ptr(), null());
            if !behind.is_null() {
                return Some(Host { layout: Layout::Classic, parent: behind, def_view: null_mut(), static_wallpaper: null_mut() });
            }
        }
        Sleep(100);
    }
    let view = FindWindowExW(progman, null_mut(), wide("SHELLDLL_DefView").as_ptr(), null());
    Some(Host { layout: Layout::Fallback, parent: progman, def_view: view, static_wallpaper: null_mut() })
}

#[derive(Clone, Copy)]
struct Monitor {
    rect: RECT,
    scale: f32,
    primary: bool,
}

unsafe extern "system" fn collect_monitor(mon: HMONITOR, _dc: HDC, rect: *mut RECT, lparam: LPARAM) -> BOOL {
    let list = &mut *(lparam as *mut Vec<Monitor>);
    let (mut dx, mut dy) = (96u32, 96u32);
    GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
    let mut info: MONITORINFO = std::mem::zeroed();
    info.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
    let (r, primary) = if GetMonitorInfoW(mon, &mut info) != 0 {
        (info.rcMonitor, info.dwFlags & MONITORINFOF_PRIMARY != 0)
    } else {
        (*rect, (*rect).left == 0 && (*rect).top == 0)
    };
    list.push(Monitor { rect: r, scale: dx as f32 / 96.0, primary });
    1
}

unsafe fn monitors() -> Vec<Monitor> {
    let mut list: Vec<Monitor> = Vec::new();
    EnumDisplayMonitors(null_mut(), null(), Some(collect_monitor), &mut list as *mut _ as LPARAM);
    list
}

// ---------------------------------------------------------------- window procedures

unsafe extern "system" fn wallpaper_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_ERASEBKGND => 1,
        WM_PAINT => {
            ValidateRect(hwnd, null());
            0
        }
        WM_CLOSE => {
            // Only the test window has a close button.
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

// From winuser.h / wtsapi32.h; spelled out here to keep the feature list short.
const WM_WTSSESSION_CHANGE: u32 = 0x02B1;
const WTS_CONSOLE_CONNECT: usize = 1;
const WTS_CONSOLE_DISCONNECT: usize = 2;
const WTS_REMOTE_CONNECT: usize = 3;
const WTS_REMOTE_DISCONNECT: usize = 4;
const WTS_SESSION_LOCK: usize = 7;
const WTS_SESSION_UNLOCK: usize = 8;
const GUID_CONSOLE_DISPLAY_STATE: GUID = GUID { data1: 0x6fe69556, data2: 0x704a, data3: 0x47a0, data4: [0x8f, 0x24, 0xc2, 0x8d, 0x93, 0x6f, 0xda, 0x47] };

unsafe extern "system" fn control_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_WTSSESSION_CHANGE => {
            match wparam {
                WTS_SESSION_LOCK | WTS_CONSOLE_DISCONNECT | WTS_REMOTE_DISCONNECT => LOCKED.store(true, Ordering::Relaxed),
                WTS_SESSION_UNLOCK | WTS_CONSOLE_CONNECT | WTS_REMOTE_CONNECT => LOCKED.store(false, Ordering::Relaxed),
                _ => {}
            }
            0
        }
        WM_POWERBROADCAST => {
            match wparam as u32 {
                PBT_APMSUSPEND => SUSPENDED.store(true, Ordering::Relaxed),
                PBT_APMRESUMEAUTOMATIC | PBT_APMRESUMESUSPEND => SUSPENDED.store(false, Ordering::Relaxed),
                PBT_POWERSETTINGCHANGE => {
                    let setting = &*(lparam as *const POWERBROADCAST_SETTING);
                    let g = &setting.PowerSetting;
                    let d = &GUID_CONSOLE_DISPLAY_STATE;
                    if g.data1 == d.data1 && g.data2 == d.data2 && g.data3 == d.data3 && g.data4 == d.data4 && setting.DataLength >= 1 {
                        // 0 off, 1 on, 2 dimmed
                        DISPLAY_OFF.store(setting.Data[0] == 0, Ordering::Relaxed);
                    }
                }
                _ => {}
            }
            1
        }
        WM_DISPLAYCHANGE => {
            REATTACH.store(true, Ordering::Relaxed);
            0
        }
        WM_PROFILE => {
            let seconds = wparam as u32;
            if seconds == 0 || profile::DURATIONS.contains(&seconds) {
                PROFILE_REQUEST.store(seconds, Ordering::Relaxed);
            }
            0
        }
        WM_TRAY => {
            match lparam as u32 & 0xFFFF {
                WM_RBUTTONUP | WM_CONTEXTMENU => tray_menu(hwnd),
                WM_LBUTTONDBLCLK => OPEN_SETTINGS.store(true, Ordering::Relaxed),
                _ => {}
            }
            0
        }
        WM_CLOSE => {
            PostQuitMessage(0);
            0
        }
        _ => {
            // Explorer restarted: its desktop windows, and ours inside them, are gone.
            if msg != 0 && msg == TASKBAR_CREATED.load(Ordering::Relaxed) {
                REATTACH.store(true, Ordering::Relaxed);
                add_tray_icon(hwnd);
                return 0;
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
    }
}

// ---------------------------------------------------------------- tray icon

/// The program's own icon (resource 1, see build.rs) at the tray's size.
unsafe fn app_icon() -> HICON {
    let size = GetSystemMetrics(SM_CXSMICON);
    let icon = LoadImageW(GetModuleHandleW(null()), 1 as *const u16, IMAGE_ICON, size, size, 0) as HICON;
    if icon.is_null() {
        LoadIconW(null_mut(), IDI_APPLICATION)
    } else {
        icon
    }
}

unsafe fn tray_data(hwnd: HWND) -> NOTIFYICONDATAW {
    let mut data: NOTIFYICONDATAW = std::mem::zeroed();
    data.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    data.hWnd = hwnd;
    data.uID = 1;
    data
}

unsafe fn add_tray_icon(hwnd: HWND) {
    let mut data = tray_data(hwnd);
    data.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
    data.uCallbackMessage = WM_TRAY;
    data.hIcon = app_icon();
    for (i, c) in "Metaballs".encode_utf16().enumerate() {
        data.szTip[i] = c;
    }
    Shell_NotifyIconW(NIM_ADD, &data);
}

unsafe fn remove_tray_icon(hwnd: HWND) {
    Shell_NotifyIconW(NIM_DELETE, &tray_data(hwnd));
}

unsafe fn tray_menu(hwnd: HWND) {
    let menu = CreatePopupMenu();
    AppendMenuW(menu, MF_STRING, MENU_SETTINGS, wide("Settings").as_ptr());
    let pause = if PAUSED_NOW.load(Ordering::Relaxed) { "Resume" } else { "Pause" };
    AppendMenuW(menu, MF_STRING, MENU_PAUSE, wide(pause).as_ptr());
    AppendMenuW(menu, MF_SEPARATOR, 0, null());
    AppendMenuW(menu, MF_STRING, MENU_QUIT, wide("Quit").as_ptr());
    let mut pt = POINT { x: 0, y: 0 };
    GetCursorPos(&mut pt);
    // Without this the menu does not close when the user clicks elsewhere.
    SetForegroundWindow(hwnd);
    let choice = TrackPopupMenu(menu, TPM_RIGHTBUTTON | TPM_RETURNCMD | TPM_NONOTIFY, pt.x, pt.y, 0, hwnd, null());
    DestroyMenu(menu);
    match choice as usize {
        MENU_SETTINGS => OPEN_SETTINGS.store(true, Ordering::Relaxed),
        MENU_PAUSE => TOGGLE_PAUSE.store(true, Ordering::Relaxed),
        MENU_QUIT => PostQuitMessage(0),
        _ => {}
    }
}

// ---------------------------------------------------------------- what is on screen

fn bounds(r: RECT) -> Rect {
    Rect { left: r.left, right: r.right, top: r.top, bottom: r.bottom }
}

/// Use the actual work area, including taskbars at the top or side.
unsafe fn work_area(rect: &RECT) -> Rect {
    let mut info: MONITORINFO = std::mem::zeroed();
    info.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
    let monitor = MonitorFromRect(rect, MONITOR_DEFAULTTONULL);
    if !monitor.is_null() && GetMonitorInfoW(monitor, &mut info) != 0 {
        bounds(info.rcWork)
    } else {
        bounds(*rect)
    }
}

unsafe extern "system" fn check_cover(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let screens = &mut *(lparam as *mut Vec<Coverage>);
    if IsWindowVisible(hwnd) == 0 || IsIconic(hwnd) != 0 {
        return 1;
    }
    let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
    if ex & WS_EX_TRANSPARENT != 0 || ex & WS_EX_TOOLWINDOW != 0 {
        return 1; // click-through overlays and tool windows do not count
    }
    if ex & WS_EX_LAYERED != 0 {
        let (mut alpha, mut flags) = (255u8, 0u32);
        if GetLayeredWindowAttributes(hwnd, null_mut(), &mut alpha, &mut flags) == 0
            || flags & LWA_COLORKEY != 0 || (flags & LWA_ALPHA != 0 && alpha < 255)
        {
            return 1; // do not count translucent overlays as opaque coverage
        }
    }
    // Store apps keep hidden "cloaked" windows around.
    let mut cloaked = 0u32;
    DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED as u32, &mut cloaked as *mut u32 as *mut c_void, 4);
    if cloaked != 0 {
        return 1;
    }
    let class = class_name(hwnd);
    if matches!(class.as_str(), "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd" | WALLPAPER_CLASS | CONTROL_CLASS) {
        return 1;
    }
    let mut r: RECT = std::mem::zeroed();
    // GetWindowRect includes invisible resize borders, which would hide
    // real gaps between two windows. Prefer the visible frame when available.
    if DwmGetWindowAttribute(hwnd, DWMWA_EXTENDED_FRAME_BOUNDS as u32, (&mut r as *mut RECT).cast(), std::mem::size_of::<RECT>() as u32) != 0 {
        GetWindowRect(hwnd, &mut r);
    }
    if r.left < r.right && r.top < r.bottom {
        for screen in screens.iter_mut() {
            screen.subtract(bounds(r));
        }
    }
    (!screens.iter().all(Coverage::covered)) as BOOL
}

unsafe fn update_coverage(screens: &mut [Screen]) {
    let mut areas: Vec<_> = screens.iter().map(|s| Coverage::new(work_area(&s.rect))).collect();
    EnumWindows(Some(check_cover), &mut areas as *mut _ as LPARAM);
    for (s, area) in screens.iter_mut().zip(areas) {
        s.covered = area.covered();
    }
}

/// Is the point over the bare desktop (icons or wallpaper), or over `own`?
unsafe fn over_desktop(pt: POINT, own: HWND) -> bool {
    let hit = WindowFromPoint(pt);
    if hit.is_null() {
        return false;
    }
    let root = GetAncestor(hit, GA_ROOT);
    if !own.is_null() && (root == own || hit == own) {
        return true;
    }
    let mut name = [0u16; 16];
    let len = GetClassNameW(root, name.as_mut_ptr(), name.len() as i32).max(0) as usize;
    let class = &name[..len];
    class.iter().copied().eq("Progman".encode_utf16()) || class.iter().copied().eq("WorkerW".encode_utf16())
}

struct Power {
    on_battery: bool,
    saver: bool,
    /// Charge in percent, if there is a battery.
    percent: Option<u8>,
}

fn pause_reason(cfg: &Config, power: &Power) -> Option<&'static str> {
    if cfg.app.paused {
        Some("paused")
    } else if LOCKED.load(Ordering::Relaxed) {
        Some("locked")
    } else if DISPLAY_OFF.load(Ordering::Relaxed) || SUSPENDED.load(Ordering::Relaxed) {
        Some("display off")
    } else if cfg.app.pause_on_battery_saver && power.saver {
        Some("battery saver")
    } else if cfg.app.pause_on_battery && power.on_battery {
        Some("on battery")
    } else {
        None
    }
}

pub fn on_battery() -> bool {
    unsafe { power_status().on_battery }
}

unsafe fn power_status() -> Power {
    let mut s: SYSTEM_POWER_STATUS = std::mem::zeroed();
    if GetSystemPowerStatus(&mut s) == 0 {
        return Power { on_battery: false, saver: false, percent: None };
    }
    let has_battery = s.BatteryFlag != 255 && s.BatteryFlag & 128 == 0 && s.BatteryLifePercent <= 100;
    Power { on_battery: s.ACLineStatus == 0, saver: s.SystemStatusFlag & 1 != 0, percent: has_battery.then_some(s.BatteryLifePercent) }
}

unsafe fn battery_state() -> Option<SYSTEM_BATTERY_STATE> {
    let mut b: SYSTEM_BATTERY_STATE = std::mem::zeroed();
    let size = std::mem::size_of::<SYSTEM_BATTERY_STATE>() as u32;
    if CallNtPowerInformation(SystemBatteryState, null(), 0, &mut b as *mut _ as *mut c_void, size) != 0 {
        return None;
    }
    Some(b)
}

/// Whole computer discharge, when reported by the battery.
fn battery_draw_watts(b: SYSTEM_BATTERY_STATE) -> Option<f32> {
    // The rate is signed milliwatts, negative while discharging.
    let rate = b.Rate as i32;
    if !b.BatteryPresent || !b.Discharging || rate == 0 || rate == i32::MIN {
        return None;
    }
    Some(rate.unsigned_abs() as f32 / 1000.0)
}

/// CPU time this process has used so far, in seconds.
unsafe fn cpu_seconds() -> f64 {
    let mut times: [FILETIME; 4] = std::mem::zeroed();
    let [created, exited, kernel, user] = &mut times;
    if GetProcessTimes(GetCurrentProcess(), created, exited, kernel, user) == 0 {
        return 0.0;
    }
    let ticks = |t: &FILETIME| ((t.dwHighDateTime as u64) << 32) | t.dwLowDateTime as u64;
    (ticks(kernel) + ticks(user)) as f64 / 1e7
}

unsafe fn memory_mb() -> f32 {
    let mut m: PROCESS_MEMORY_COUNTERS = std::mem::zeroed();
    m.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
    if K32GetProcessMemoryInfo(GetCurrentProcess(), &mut m, m.cb) == 0 {
        return 0.0;
    }
    m.WorkingSetSize as f32 / (1024.0 * 1024.0)
}

/// The decoder is shared by all visible screens.
#[derive(Default)]
struct Video {
    requested: Option<Clip>,
    player: Option<Player>,
    error: Option<String>,
}

impl Video {
    fn reset(&mut self, screens: &mut [Screen]) {
        for s in screens {
            s.video = None;
            s.was_down = false;
            s.output.scene.pointer.clear();
            s.output.reset_upscaling();
            s.hidden_until = 0.0;
        }
        self.player = None;
    }

    fn fail(&mut self, screens: &mut [Screen], error: String) {
        info!("Video unavailable, resuming live wallpaper: {error}");
        self.reset(screens);
        self.error = Some(error);
    }

    fn update(&mut self, screens: &mut [Screen], cfg: &Config, software: bool) {
        let v = &cfg.app.video;
        let selection = if v.enabled { v.clip } else { None };
        if self.requested == selection { return; }
        self.reset(screens);
        self.requested = selection;
        self.error = None;
        if let Some(clip) = selection {
            match Player::new(clip,cfg.app.low_power_gpu,software) {
                Ok(player) => self.player = Some(player),
                Err(e) => self.fail(screens,e),
            }
        }
    }
}

struct Meter {
    video: Video,
    at: Instant,
    cpu: f64,
    frames: u64,
    system_times: Option<(u64, u64)>,
    last_publish: f64,
    settings_minimized: bool,
}

// ---------------------------------------------------------------- windows and outputs

struct Screen {
    hwnd: HWND,
    /// Position on the virtual desktop, in physical pixels.
    rect: RECT,
    dpi_scale: f32,
    output: Output,
    video: Option<Display>,
    /// Since when every frame has failed, if they have.
    failing_since: Option<f64>,
    covered: bool,
    hidden_until: f64,
    was_down: bool,
}

unsafe fn register_classes(instance: HINSTANCE) {
    let name = wide(WALLPAPER_CLASS);
    let class = WNDCLASSW {
        style: 0,
        lpfnWndProc: Some(wallpaper_proc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: instance,
        hIcon: null_mut(),
        hCursor: LoadCursorW(null_mut(), IDC_ARROW),
        hbrBackground: null_mut(),
        lpszMenuName: null(),
        lpszClassName: name.as_ptr(),
    };
    RegisterClassW(&class);
    let name = wide(CONTROL_CLASS);
    let class = WNDCLASSW { lpfnWndProc: Some(control_proc), lpszClassName: name.as_ptr(), hCursor: null_mut(), ..class };
    RegisterClassW(&class);
}

unsafe fn create_surface(instance: &wgpu::Instance, hwnd: HWND, hinstance: HINSTANCE) -> Result<wgpu::Surface<'static>, String> {
    use raw_window_handle::{RawDisplayHandle, RawWindowHandle, Win32WindowHandle, WindowsDisplayHandle};
    let mut handle = Win32WindowHandle::new(NonZeroIsize::new(hwnd as isize).ok_or("null window")?);
    handle.hinstance = NonZeroIsize::new(hinstance as isize);
    instance
        .create_surface_unsafe(wgpu::SurfaceTargetUnsafe::RawHandle {
            raw_display_handle: Some(RawDisplayHandle::Windows(WindowsDisplayHandle::new())),
            raw_window_handle: RawWindowHandle::Win32(handle),
        })
        .map_err(|e| format!("could not create a surface: {e}"))
}

/// Create one window per monitor inside the desktop (or one ordinary window).
unsafe fn create_windows(host: &Host, hinstance: HINSTANCE, primary_only: bool) -> Vec<(HWND, RECT, f32)> {
    let class = wide(WALLPAPER_CLASS);
    let title = wide("Metaballs");
    let mut out = Vec::new();
    if host.layout == Layout::Window {
        let hwnd = CreateWindowExW(0, class.as_ptr(), title.as_ptr(), WS_OVERLAPPEDWINDOW | WS_VISIBLE, CW_USEDEFAULT, CW_USEDEFAULT, 960, 600, null_mut(), null_mut(), hinstance, null());
        let mut r: RECT = std::mem::zeroed();
        GetClientRect(hwnd, &mut r);
        out.push((hwnd, r, GetDpiForWindow(hwnd) as f32 / 96.0));
        return out;
    }
    let layered = std::env::var("METABALLS_ATTACH").as_deref() == Ok("layered");
    // Chain windows behind SHELLDLL_DefView so every monitor's wallpaper sits
    // below the desktop icons; then place Windows' static wallpaper WorkerW
    // behind the last wallpaper window once, after the loop. (Placing
    // static_wallpaper inside the loop moved it in front of earlier monitors
    // on Windows 11 24H2+, leaving only the last monitor visible.)
    let mut after = if host.def_view.is_null() { HWND_TOP } else { host.def_view };
    for m in monitors() {
        if primary_only && !m.primary {
            continue;
        }
        let (w, h) = (m.rect.right - m.rect.left, m.rect.bottom - m.rect.top);
        let ex = WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | if layered { WS_EX_LAYERED } else { 0 };
        let hwnd = CreateWindowExW(ex, class.as_ptr(), title.as_ptr(), WS_POPUP, m.rect.left, m.rect.top, w, h, null_mut(), null_mut(), hinstance, null());
        if hwnd.is_null() {
            continue;
        }
        if layered {
            SetLayeredWindowAttributes(hwnd, 0, 255, LWA_ALPHA);
        }
        SetParent(hwnd, host.parent);
        // Monitor coordinates are relative to the primary monitor; the parent's
        // origin is the top-left of the whole desktop.
        let mut pts = [POINT { x: m.rect.left, y: m.rect.top }];
        MapWindowPoints(null_mut(), host.parent, pts.as_mut_ptr(), 1);
        SetWindowPos(hwnd, after, pts[0].x, pts[0].y, w, h, SWP_NOACTIVATE | SWP_SHOWWINDOW);
        info!(
            "attached monitor {}x{} screen ({},{}) -> parent ({},{}){}",
            w,
            h,
            m.rect.left,
            m.rect.top,
            pts[0].x,
            pts[0].y,
            if m.primary { " [primary]" } else { "" }
        );
        after = hwnd;
        out.push((hwnd, m.rect, m.scale));
    }
    if !host.static_wallpaper.is_null() && !out.is_empty() {
        SetWindowPos(host.static_wallpaper, after, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
    }
    out
}

/// Write `status.json`: what the wallpaper is doing and what it costs. The
/// settings window's Performance tab reads it.
#[allow(clippy::too_many_arguments)]
unsafe fn write_status(
    cfg_dir: &std::path::Path, engine: &Engine, screens: &[Screen], fps: f32, state: &str, host: &Host,
    power: &Power, meter: &mut Meter, recorder: &mut Recorder, now: f64, settings_open: bool, finish: Option<&str>,
) {
    let list: Vec<serde_json::Value> = screens
        .iter()
        .map(|s| {
            let (w, h) = s.output.size();
            if let Some(player) = &meter.video.player {
                return json!({
                    "surface": s.video.as_ref().map(Display::size).unwrap_or_default(),
                    "internal": player.clip.size(), "size": [w,h], "dpiScale":s.dpi_scale,
                    "frames":s.output.frames, "covered":s.covered, "scale":1.0,
                    "compositorScales":player.uses_dxgi(), "hardwareTimer":false,"format":"BGRA8",
                    "presentMode": if player.uses_dxgi() { "Video DXGI" } else { "Video GDI" },
                    "videoFrames": s.video.as_ref().map_or(0, |v| v.frames),
                });
            }
            let (iw, ih) = s.output.internal();
            let surface = s.output.presentation();
            json!({
                "surface": [surface.width, surface.height], "format": format!("{:?}", surface.format),
                "presentMode": format!("{:?}", surface.present_mode), "hardwareTimer": s.output.has_gpu_timer(),
                "size": [w, h], "internal": [iw, ih], "scale": s.output.scale(),
                "compositorScales": s.output.compositor_scales(), "dpiScale": s.dpi_scale,
                "adaptiveUpscalingActive": s.output.adaptive_upscaling_active(),
                "gpuMs": s.output.gpu_ms, "covered": s.covered || s.hidden_until > 0.0, "frames": s.output.frames
            })
        })
        .collect();
    let elapsed = meter.at.elapsed().as_secs_f64().max(1e-3);
    let cpu = cpu_seconds();
    let cpu_percent = ((cpu - meter.cpu) / elapsed * 100.0).max(0.0);
    let actual_fps = if state == "running" { meter.frames as f64 / elapsed } else { 0.0 };
    meter.at = Instant::now();
    meter.cpu = cpu;
    meter.frames = 0;
    let battery = battery_state();
    let mut v = json!({
        "sampleSeconds": elapsed,
        "processCpuSeconds": cpu,
        "settingsOpen": settings_open,
        "settingsMinimized": meter.settings_minimized,
        "batterySaver": power.saver,
        "version": crate::VERSION,
        "state": state,
        "fps": fps,
        "actualFps": actual_fps,
        "cpuPercent": cpu_percent,
        "memMb": memory_mb(),
        "uptime": STARTED.get().map(|t| t.elapsed().as_secs_f64()).unwrap_or(0.0),
        "gpu": engine.gpu.describe(),
        "software": engine.gpu.software,
        "layout": format!("{:?}", host.layout),
        "onBattery": power.on_battery,
        "batteryPercent": power.percent,
        "drawWatts": battery.and_then(battery_draw_watts),
        "videoError": meter.video.error,
        "video": meter.video.player.as_ref().map(|p|json!({
            "path":p.path_name(), "frames":p.frames, "waits":p.waits,
            "loops":p.frames/p.clip.frames() as u64, "clip":p.clip,
        })),
        "pointer": screens.iter().any(|s| s.output.scene.pointer.inside),
        "screens": list,
    });
    if recorder.status.active {
        let mut sample = v.clone();
        sample["counters"] = telemetry::counters(&mut meter.system_times, battery);
        recorder.sample(now, sample, finish);
        if !recorder.status.active {
            info!("profile ended: {} {:?}", recorder.status.file, recorder.status.error);
        }
    }
    // Continue profiling every second even when Settings is minimized.
    // Only the live UI needs status.json at that cadence.
    if recorder.status.active && (!settings_open || meter.settings_minimized)
        && recorder.status.elapsed > 0.0 && now - meter.last_publish < 5.0
    {
        return;
    }
    meter.last_publish = now;
    v["pid"] = json!(std::process::id());
    v["profile"] = json!(recorder.status);
    // Written whole and then renamed, so a reader never sees half a file.
    let tmp = cfg_dir.join("status.json.tmp");
    if std::fs::write(&tmp, v.to_string()).is_ok() {
        let _ = std::fs::rename(&tmp, cfg_dir.join("status.json"));
    }
}

/// DWM composition VBlank timing in our `start`-relative clock: returns
/// `(vblank_seconds, refresh_period_seconds)` when available.
unsafe fn dwm_vblank(start: Instant, qpc_freq: f64) -> Option<(f64, f64)> {
    if qpc_freq <= 0.0 {
        return None;
    }
    let mut info: DWM_TIMING_INFO = std::mem::zeroed();
    info.cbSize = std::mem::size_of::<DWM_TIMING_INFO>() as u32;
    if DwmGetCompositionTimingInfo(null_mut(), &mut info) != 0 || info.qpcRefreshPeriod == 0 {
        return None;
    }
    let mut cur_qpc = 0i64;
    QueryPerformanceCounter(&mut cur_qpc);
    let now = start.elapsed().as_secs_f64();
    let refresh = info.qpcRefreshPeriod as f64 / qpc_freq;
    if !(0.001..=0.05).contains(&refresh) {
        return None;
    }
    let offset = (info.qpcVBlank as i64 - cur_qpc) as f64 / qpc_freq;
    Some((now + offset, refresh))
}

/// Run as the wallpaper (`window` false) or in an ordinary window.
pub fn run(window: bool, simulate_battery: bool) -> Result<(), String> {
    unsafe { run_inner(window, window && simulate_battery) }
}

unsafe fn run_inner(window: bool, simulate_battery: bool) -> Result<(), String> {
    if !window {
        let mutex = CreateMutexW(null(), 0, wide(MUTEX_NAME).as_ptr());
        if !mutex.is_null() && GetLastError() == ERROR_ALREADY_EXISTS {
            info!("already running");
            return Ok(());
        }
        MUTEX.store(mutex, Ordering::Relaxed);
        IS_WALLPAPER.store(true, Ordering::Relaxed);
        // A crash anywhere below restarts the wallpaper instead of leaving the
        // desktop without one until the next sign-in.
        std::panic::set_hook(Box::new(|info| restart(&format!("panic: {info}"))));
    }
    let _ = STARTED.set(Instant::now());
    SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    let hinstance = GetModuleHandleW(null());
    register_classes(hinstance);

    // A hidden top-level window for the tray icon and system notifications.
    let control = CreateWindowExW(0, wide(CONTROL_CLASS).as_ptr(), wide("Metaballs").as_ptr(), WS_POPUP, 0, 0, 0, 0, null_mut(), null_mut(), hinstance, null());
    TASKBAR_CREATED.store(RegisterWindowMessageW(wide("TaskbarCreated").as_ptr()), Ordering::Relaxed);
    if !window {
        CONTROL.store(control, Ordering::Relaxed);
        add_tray_icon(control);
        WTSRegisterSessionNotification(control, 0 /* this session only */);
        RegisterPowerSettingNotification(control as HANDLE, &GUID_CONSOLE_DISPLAY_STATE, 0 /* window handle */);
    }

    let find = |window: bool| -> Result<Host, String> {
        if window {
            Ok(Host { layout: Layout::Window, parent: null_mut(), def_view: null_mut(), static_wallpaper: null_mut() })
        } else {
            find_host().ok_or("the desktop window (Progman) was not found".to_string())
        }
    };
    let mut host = find(window)?;
    info!("desktop layout: {:?}, parent class {}", host.layout, if host.parent.is_null() { "-".into() } else { class_name(host.parent) });

    let mut cfg = Config::load();
    let cfg_dir = config::dir();
    let mut watcher = config::Watcher::new();

    let instance = Gpu::instance();
    let windows = create_windows(&host, hinstance, cfg.app.primary_only);
    if windows.is_empty() {
        return Err("no monitor to draw on".into());
    }
    let mut surfaces = Vec::new();
    for (hwnd, _, _) in &windows {
        surfaces.push(create_surface(&instance, *hwnd, hinstance)?);
    }
    let gpu = pollster::block_on(Gpu::new(instance, surfaces.first(), cfg.app.low_power_gpu))?;
    info!("gpu: {}{}", gpu.describe(), if gpu.software { " (software)" } else { "" });
    // A driver update or a GPU reset takes the device away; the main loop
    // then starts the wallpaper afresh.
    gpu.device.set_device_lost_callback(|reason, message| {
        info!("graphics device lost ({reason:?}): {message}");
        DEVICE_LOST.store(true, Ordering::Relaxed);
    });
    let mut engine = Engine::new(gpu);
    // For testing the recovery paths: METABALLS_TEST_CRASH=panic:5 or lost:5
    // fails that many seconds after starting.
    let test_crash = std::env::var("METABALLS_TEST_CRASH").ok().and_then(|v| {
        let (kind, secs) = v.split_once(':')?;
        Some((kind.to_string(), secs.parse::<f64>().ok()?))
    });

    // wgpu uses DXGI_SCALING_STRETCH for the ordinary HWND swapchain.
    // Vulkan and the optional DirectComposition visual keep native dimensions.
    let adapter = engine.gpu.adapter.get_info();
    let integrated = adapter.device_type == wgpu::DeviceType::IntegratedGpu;
    let can_stretch = adapter.backend == wgpu::Backend::Dx12
        && std::env::var("METABALLS_SWAPCHAIN").as_deref() != Ok("visual");
    if simulate_battery {
        info!("simulating battery power in window mode");
    }
    let read_power = || {
        let mut power = power_status();
        power.on_battery |= simulate_battery;
        power
    };
    let mut power = read_power();
    let mut plan = PowerPlan::new(&cfg.state.params, power.on_battery, cfg.app.battery_economy);
    let make_screens = |engine: &Engine, windows: Vec<(HWND, RECT, f32)>, surfaces: Vec<wgpu::Surface<'static>>, cfg: &Config| -> Vec<Screen> {
        windows
            .into_iter()
            .zip(surfaces)
            .map(|((hwnd, rect, scale), surface)| {
                let (w, h) = ((rect.right - rect.left) as u32, (rect.bottom - rect.top) as u32);
                info!("screen {}x{} at {},{} scale {scale}", w, h, rect.left, rect.top);
                let output = Output::new(engine, surface, w, h, scale, &cfg.state.params);
                Screen { hwnd, rect, dpi_scale: scale, output, video: None, failing_since: None, covered: false, hidden_until: 0.0, was_down: false }
            })
            .collect()
    };
    let mut screens = make_screens(&engine, windows, surfaces, &cfg);

    // Sleeps to the exact frame time without raising the system timer rate.
    let timer = CreateWaitableTimerExW(null(), null(), 0x2 /* high resolution */, 0x1F0003 /* all access */);
    let mut qpc_freq_raw = 0i64;
    QueryPerformanceFrequency(&mut qpc_freq_raw);
    let qpc_freq = qpc_freq_raw as f64;

    let start = Instant::now();
    let mut pacer = Pacer::default();
    let mut next_frame = 0.0f64;
    let mut last_frame = 0.0f64;
    let mut last_poll = -10.0f64;
    let mut last_status = -10.0f64;
    let mut settings_open = false;
    let mut last_recovery = -1e9f64;
    let mut meter = Meter {
        video: Video::default(),
        at: Instant::now(), cpu: cpu_seconds(), frames: 0, system_times: None,
        last_publish: -10.0, settings_minimized: false,
    };
    let mut recorder = Recorder::default();
    let mut fps = plan.fps(&cfg.state.params, f64::MAX, engine.gpu.software);
    // Evaluate pause and coverage before submitting even the first frame.
    let mut state = "starting";
    let mut cursor_hit = None;
    let mut msg: MSG = std::mem::zeroed();

    let mut waited = false;
    'main: loop {
        let pump_start = recorder.status.active.then(|| start.elapsed().as_secs_f64());
        while PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 {
            if msg.message == WM_QUIT {
                break 'main;
            }
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        let now = start.elapsed().as_secs_f64();

        if DEVICE_LOST.load(Ordering::Relaxed) {
            restart("the graphics device was lost");
        }
        if let Some((kind, after)) = &test_crash {
            if now > *after {
                match kind.as_str() {
                    "lost" => {
                        // wgpu reports a destroyed device the next time it is polled.
                        engine.gpu.device.destroy();
                        let _ = engine.gpu.device.poll(wgpu::PollType::Poll);
                    }
                    _ => panic!("test crash"),
                }
            }
        }

        let request = PROFILE_REQUEST.swap(NO_REQUEST, Ordering::Relaxed);
        let starting = request != NO_REQUEST && request != 0 && !recorder.status.active;
        let finish = if request == 0 { Some("stopped") } else if recorder.expired(now) { Some("duration") } else { None };

        if OPEN_SETTINGS.swap(false, Ordering::Relaxed) {
            if let Ok(exe) = std::env::current_exe() {
                let _ = std::process::Command::new(exe).arg("settings").spawn();
            }
        }
        let tray_changed = TOGGLE_PAUSE.swap(false, Ordering::Relaxed);
        if tray_changed {
            cfg.app.paused = !cfg.app.paused;
            let _ = cfg.save();
        }
        if REATTACH.swap(false, Ordering::Relaxed) && !window {
            // Monitors changed or Explorer restarted: start over with fresh windows.
            info!("re-attaching to the desktop");
            for s in screens.drain(..) {
                let hwnd = s.hwnd;
                drop(s);
                DestroyWindow(hwnd);
            }
            Sleep(500);
            host = find(false)?;
            let windows = create_windows(&host, hinstance, cfg.app.primary_only);
            let mut surfaces = Vec::new();
            for (hwnd, _, _) in &windows {
                surfaces.push(create_surface(&engine.gpu.instance, *hwnd, hinstance)?);
            }
            screens = make_screens(&engine, windows, surfaces, &cfg);
            if recorder.status.active {
                recorder.event(now, json!({"displayReattach":telemetry::displays(&screens)}));
            }
            state = "starting";
            last_poll = -10.0;
        }

        // Render due frames BEFORE slow polling / disk I/O so EnumWindows or
        // status writes never delay a frame past its VBlank window.
        let mut rendered = false;
        if state == "running" && pause_reason(&cfg, &power).is_none() {
            if now >= next_frame {
                let raw_dt = now - last_frame;
                last_frame = now;

                let mut idle = f64::MAX;
                let mut input_changed = false;
                if !cfg.app.video.enabled && cfg.state.params.interaction_enabled() {
                    // The desktop gets no mouse messages of its own (the icon view
                    // takes them), so ask where the cursor is.
                    let mut pt = POINT { x: 0, y: 0 };
                    GetCursorPos(&mut pt);
                    let own = if window { screens[0].hwnd } else { null_mut() };
                    // Recheck stationary cursors on the next window scan.
                    let down = GetAsyncKeyState(VK_LBUTTON as i32) as u16 & 0x8000 != 0;
                    let on_desktop = match cursor_hit {
                        Some((x, y, was_down, hit)) if (pt.x, pt.y, down) == (x, y, was_down) => hit,
                        _ => {
                            let hit = over_desktop(pt, own);
                            cursor_hit = Some((pt.x, pt.y, down, hit));
                            hit
                        }
                    };
                    for s in &mut screens {
                        let r = &s.rect;
                        let inside = !s.covered && on_desktop && pt.x >= r.left && pt.x < r.right && pt.y >= r.top && pt.y < r.bottom;
                        let pointer = &mut s.output.scene.pointer;
                        if inside {
                            let nx = (pt.x - r.left) as f32 / (r.right - r.left).max(1) as f32 * 2.0 - 1.0;
                            let ny = 1.0 - (pt.y - r.top) as f32 / (r.bottom - r.top).max(1) as f32 * 2.0;
                            if down && !s.was_down {
                                pointer.press(nx, ny, now);
                                input_changed = true;
                            } else {
                                input_changed |= pointer.moved(nx, ny, now);
                            }
                        } else {
                            pointer.leave();
                        }
                        if !down && s.was_down {
                            pointer.release(now, false);
                            input_changed = true;
                        }
                        s.was_down = down && (inside || s.was_down);
                        if !s.covered {
                            idle = idle.min(if pointer.down { 0.0 } else { pointer.idle(now) });
                        }
                    }
                }

                let mut video_ready = false;
                if let Some(player) = &mut meter.video.player {
                    match player.next() {
                        Ok(ready) => video_ready = ready,
                        Err(e) => meter.video.fail(&mut screens, e),
                    }
                }
                let video = meter.video.player.as_ref();
                fps = if let Some(player) = video {
                    let rate = player.clip.options.fps as f32;
                    if plan.economy { rate.min(15.0) }
                    else if power.on_battery && cfg.state.params.auto_saver { rate.min(20.0) }
                    else { rate }
                } else {
                    plan.fps(&cfg.state.params, idle, engine.gpu.software)
                };
                let dt = if video.is_some() { 0.0 } else { stabilize_dt(raw_dt, fps) };
                let mut video_error = None;
                let mut presented = false;
                let lateness = now - next_frame;
                for (index, s) in screens.iter_mut().enumerate() {
                    if s.covered || now < s.hidden_until {
                        s.failing_since = None;
                        continue;
                    }
                    let mut timing = FrameTimings::default();
                    let active = recorder.status.active;
                    if let Some(player) = video {
                        if !video_ready { continue; }
                        let start_present = active.then(Instant::now);
                        if let Err(e) = player.show(&mut s.video, s.hwnd, s.output.size()) {
                            video_error = Some(e);
                            break;
                        }
                        presented = true;
                        s.output.frames += 1;
                        if let Some(mark) = start_present {
                            timing.present_us = mark.elapsed().as_micros() as u64;
                            recorder.output(now, index, s.output.frames, Shown::Yes, player.clip.size(), (0,0), 1.0, timing);
                        }
                        continue;
                    }
                    let scale = s.output.scale();
                    let shown = s.output.frame_timed(&mut engine, &cfg.state.params, dt, now, fps, active.then_some(&mut timing));
                    if active {
                        let frame = &s.output.scene.frame;
                        recorder.output(now, index, s.output.frames, shown, s.output.internal(), (frame.n, frame.back_n), scale, timing);
                    }
                    match shown {
                        Shown::Failed => {
                            // Frames that keep failing mean the window or its swapchain
                            // is broken: build them again, at most once a minute.
                            let since = *s.failing_since.get_or_insert(now);
                            if now - since > 10.0 && now - last_recovery > 60.0 {
                                info!("no frame shown for {:.0} s", now - since);
                                last_recovery = now;
                                REATTACH.store(true, Ordering::Relaxed);
                            }
                        }
                        Shown::Hidden => {
                            // A minimized/occluded surface or acquire timeout
                            // shouldn't keep waking a GPU at the render rate.
                            s.hidden_until = now + 0.25;
                            s.failing_since = None;
                        }
                        Shown::Yes => {
                            s.hidden_until = 0.0;
                            s.failing_since = None;
                            presented = true;
                        }
                    }
                }
                if let Some(e) = video_error {
                    meter.video.fail(&mut screens,e);
                }
                // Count one tick across all screens. A hidden monitor may
                // have a higher lifetime frame count than a visible one.
                meter.frames += u64::from(presented);
                rendered = true;

                let interval = 1.0 / fps as f64;
                // Keep the file's fixed timebase, without querying DWM or
                // trying to catch up with a burst of frames after a stall.
                next_frame = if meter.video.player.is_some() {
                    if now - next_frame > interval * 0.5 { now + interval } else { next_frame + interval }
                } else {
                    pacer.next(now, next_frame, interval, || dwm_vblank(start, qpc_freq))
                };
                if recorder.status.active {
                    let wake = profile::Wake {
                        input_changed,
                        waited,
                        pump_us: ((now - pump_start.unwrap_or(now)) * 1e6).round() as u64,
                    };
                    recorder.tick(now, interval, lateness, dt, start.elapsed().as_secs_f64() - now, pacer.refresh(), presented, idle < 8.0, wake);
                }
            }
        } else {
            last_frame = now;
            next_frame = now;
        }

        // Slow checks, twice a second (runs in the slack after presenting a frame,
        // or immediately when paused/idle).
        // The settings process flushes pending edits before posting a
        // profile request. Apply them before writing either snapshot.
        if starting || finish.is_some() || tray_changed || ((rendered || state != "running") && now - last_poll >= 0.5) {
            last_poll = now;
            let poll_start = recorder.status.active.then(Instant::now);
            if let Some(new) = watcher.poll() {
                let old = std::mem::replace(&mut cfg, new);
                let (a, b) = (old.state.params.resolved(), cfg.state.params.resolved());
                let workload_changed = a.needs_reset(&b) || a.effective_engine() != b.effective_engine()
                    || a.steps != b.steps || a.zoom != b.zoom || a.gpu_budget != b.gpu_budget
                    || a.fps != b.fps || a.res_scale != b.res_scale || a.max_dpr != b.max_dpr;
                for s in &mut screens {
                    if workload_changed {
                        s.output.reset_upscaling();
                    }
                    if !cfg.state.params.interaction_enabled() {
                        s.was_down = false;
                    }
                    s.output.scene.params_changed(&old.state.params, &cfg.state.params);
                }
                if old.app.primary_only != cfg.app.primary_only {
                    REATTACH.store(true, Ordering::Relaxed);
                }
                if old.app.low_power_gpu != cfg.app.low_power_gpu && !window {
                    // The GPU is chosen at startup.
                    info!("GPU preference changed, starting again");
                    if recorder.status.active {
                        recorder.settings(now, &cfg, autostart_enabled());
                        write_status(&cfg_dir, &engine, &screens, fps, state, &host, &power, &mut meter, &mut recorder, now, settings_open, Some("gpuChanged"));
                    }
                    relaunch(None);
                }
            }
            if recorder.status.active {
                recorder.settings(now, &cfg, autostart_enabled());
            }
            let previous = meter.video.requested;
            meter.video.update(&mut screens, &cfg, engine.gpu.software);
            if previous != meter.video.requested {
                last_status = -10.0;
                pacer = Pacer::default();
            }
            let updated = read_power();
            if recorder.status.active && (updated.on_battery != power.on_battery || updated.saver != power.saver) {
                recorder.event(now, json!({"onBattery":updated.on_battery, "batterySaver":updated.saver}));
            }
            power = updated;
            plan = PowerPlan::new(&cfg.state.params, power.on_battery, cfg.app.battery_economy);
            let was_visible = settings_open && !meter.settings_minimized;
            settings_open = settings_running();
            meter.settings_minimized = settings_open && IsIconic(FindWindowW(null(), wide(crate::settings::TITLE).as_ptr())) != 0;
            if settings_open && !meter.settings_minimized && !was_visible {
                last_status = -10.0;
            }
            cursor_hit = None;
            if !window && cfg.app.pause_when_covered && pause_reason(&cfg, &power).is_none() {
                update_coverage(&mut screens);
            }
            for s in &mut screens {
                if window {
                    let mut r: RECT = std::mem::zeroed();
                    GetClientRect(s.hwnd, &mut r);
                    let mut origin = POINT { x: 0, y: 0 };
                    ClientToScreen(s.hwnd, &mut origin);
                    s.rect = RECT { left: origin.x, top: origin.y, right: origin.x + r.right, bottom: origin.y + r.bottom };
                    s.dpi_scale = GetDpiForWindow(s.hwnd) as f32 / 96.0;
                    s.output.resize(&engine, r.right.max(1) as u32, r.bottom.max(1) as u32, s.dpi_scale);
                    s.covered = IsIconic(s.hwnd) != 0;
                } else {
                    s.covered &= cfg.app.pause_when_covered;
                    if IsWindow(s.hwnd) == 0 {
                        REATTACH.store(true, Ordering::Relaxed);
                    }
                }
                let scale = plan.scale(&cfg.state.params, s.output.size(), s.dpi_scale);
                let mode = plan.upscaling(can_stretch, integrated, cfg.state.params.adaptive, cfg.app.ac_upscaling());
                s.output.set_presentation(mode, scale);
            }
            PAUSED_NOW.store(cfg.app.paused, Ordering::Relaxed);
            if let Some(poll) = poll_start {
                recorder.poll(now, poll.elapsed().as_micros() as u64);
            }
        }

        if starting {
            let mut meta = telemetry::hardware(&engine, simulate_battery, !timer.is_null(), qpc_freq_raw);
            meta["displays"] = json!(telemetry::displays(&screens));
            recorder.start(&cfg_dir, now, request, meta, &cfg, autostart_enabled());
            meter.system_times = None;
            info!("profile requested: {request}s, {} {:?}", recorder.status.file, recorder.status.error);
        }

        let new_state = pause_reason(&cfg, &power).unwrap_or_else(|| {
            if screens.iter().all(|s| s.covered || now < s.hidden_until) { "covered" } else { "running" }
        });
        if new_state != state {
            state = new_state;
            info!("state: {state}");
            if recorder.status.active {
                recorder.event(now, json!({"state":state}));
            }
            last_status = -10.0;
            if state == "running" {
                let t = start.elapsed().as_secs_f64();
                last_frame = t;
                next_frame = t;
                pacer = Pacer::default();
            }
        }

        // A recording continues even when settings is closed. Acknowledge
        // start and stop promptly, including when no monitor is visible.
        let cadence = if (settings_open && !meter.settings_minimized) || recorder.status.active { 1.0 } else { 5.0 };
        if request != NO_REQUEST || finish.is_some() || ((rendered || state != "running") && now - last_status >= cadence) {
            last_status = now;
            write_status(&cfg_dir, &engine, &screens, fps, state, &host, &power, &mut meter, &mut recorder, now, settings_open, finish);
        }

        let wait = if state == "running" {
            (next_frame - start.elapsed().as_secs_f64()).clamp(0.0, 0.5)
        } else if !recorder.status.active && matches!(state, "locked" | "display off") {
            // Unlock and display wake arrive as window messages. A periodic
            // fallback still handles missed notifications and status updates.
            30.0
        } else {
            0.5
        };

        waited = wait > 0.0;
        if waited {
            if state == "running" && !timer.is_null() {
                let due = -((wait * 1e7) as i64).max(1); // relative, in 100 ns units
                if SetWaitableTimer(timer, &due, 0, None, null(), 0) != 0 {
                    MsgWaitForMultipleObjectsEx(1, &timer, INFINITE, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
                    continue;
                }
            }
            MsgWaitForMultipleObjectsEx(0, null(), (wait * 1000.0).ceil() as u32, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
        }
    }

    if !timer.is_null() {
        CloseHandle(timer);
    }
    info!("quitting");
    if recorder.status.active {
        recorder.settings(start.elapsed().as_secs_f64(), &cfg, autostart_enabled());
        write_status(&cfg_dir, &engine, &screens, fps, state, &host, &power, &mut meter, &mut recorder, start.elapsed().as_secs_f64(), settings_open, Some("quit"));
    }
    remove_tray_icon(control);
    for s in screens.drain(..) {
        let hwnd = s.hwnd;
        drop(s);
        DestroyWindow(hwnd);
    }
    if !window {
        // Ask Explorer to repaint the normal wallpaper where ours was.
        SystemParametersInfoW(SPI_SETDESKWALLPAPER, 0, null_mut(), SPIF_UPDATEINIFILE);
        write_status(&cfg_dir, &engine, &[], 0.0, "stopped", &host, &power, &mut meter, &mut recorder, start.elapsed().as_secs_f64(), settings_open, None);
    }
    Ok(())
}

// ---------------------------------------------------------------- recovery

/// Start a fresh copy of the wallpaper and end this one. `failures` is how
/// many times in a row it has had to do that, or None for a planned restart.
fn relaunch(failures: Option<u32>) -> ! {
    unsafe {
        let control = CONTROL.swap(null_mut(), Ordering::Relaxed);
        if !control.is_null() {
            remove_tray_icon(control);
        }
        // The new copy must not find this one still holding the "already running" mark.
        let mutex = MUTEX.swap(null_mut(), Ordering::Relaxed);
        if !mutex.is_null() {
            CloseHandle(mutex);
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        let mut command = std::process::Command::new(exe);
        match failures {
            Some(n) => command.env("METABALLS_RESTARTS", n.to_string()),
            None => command.env_remove("METABALLS_RESTARTS"),
        };
        let _ = command.spawn();
    }
    std::process::exit(if failures.is_some() { 1 } else { 0 });
}

/// Something went wrong: start again, unless that keeps happening, in which
/// case say so and stop.
fn restart(reason: &str) -> ! {
    info!("{reason}");
    if !IS_WALLPAPER.load(Ordering::Relaxed) {
        std::process::exit(1);
    }
    let before: u32 = std::env::var("METABALLS_RESTARTS").ok().and_then(|v| v.parse().ok()).unwrap_or(0);
    // A run that lasted a while was a working one; start counting again.
    let lasted = STARTED.get().map(|t| t.elapsed().as_secs()).unwrap_or(0);
    let failures = if lasted > 120 { 1 } else { before + 1 };
    if failures > 3 {
        info!("giving up after {before} restarts");
        unsafe {
            let control = CONTROL.swap(null_mut(), Ordering::Relaxed);
            if !control.is_null() {
                remove_tray_icon(control);
            }
        }
        error_box(&format!("Metaballs stopped because it kept failing.\n\n{reason}\n\nDetails are in {}", config::dir().join("metaballs.log").display()));
        std::process::exit(1);
    }
    info!("restarting (attempt {failures} of 3)");
    relaunch(Some(failures))
}

/// The wallpaper could not start (no desktop yet, no GPU yet). Right after
/// sign-in that can be temporary, so wait a little and try again.
pub fn restart_after_failure(reason: &str) -> ! {
    IS_WALLPAPER.store(true, Ordering::Relaxed);
    std::thread::sleep(std::time::Duration::from_secs(3));
    restart(reason)
}

pub fn error_box(text: &str) {
    unsafe {
        MessageBoxW(null_mut(), wide(text).as_ptr(), wide("Metaballs").as_ptr(), MB_OK | MB_ICONERROR);
    }
}

// ---------------------------------------------------------------- used by the settings window

/// Address the process that supplied status.json, including the test window.
unsafe fn profile_host(pid: u32) -> HWND {
    let class = wide(CONTROL_CLASS);
    let mut hwnd = null_mut();
    loop {
        hwnd = FindWindowExW(null_mut(), hwnd, class.as_ptr(), null());
        if hwnd.is_null() {
            return null_mut();
        }
        let mut owner = 0;
        GetWindowThreadProcessId(hwnd, &mut owner);
        if owner == pid {
            return hwnd;
        }
    }
}

pub fn has_profile_host(pid: u32) -> bool {
    unsafe { !profile_host(pid).is_null() }
}

pub fn request_profile(pid: u32, seconds: u32) -> bool {
    unsafe {
        let hwnd = profile_host(pid);
        !hwnd.is_null() && PostMessageW(hwnd, WM_PROFILE, seconds as usize, 0) != 0
    }
}

/// Is the wallpaper process running?
pub fn wallpaper_running() -> bool {
    unsafe {
        let h = OpenMutexW(0x00100000 /* SYNCHRONIZE */, 0, wide(MUTEX_NAME).as_ptr());
        if h.is_null() {
            return false;
        }
        CloseHandle(h);
        true
    }
}

/// Start the wallpaper unless it is already running.
pub fn start_wallpaper() {
    if !wallpaper_running() {
        if let Ok(exe) = std::env::current_exe() {
            let _ = std::process::Command::new(exe).env_remove("METABALLS_RESTARTS").spawn();
        }
    }
}

fn settings_running() -> bool {
    unsafe {
        let h = OpenMutexW(0x00100000 /* SYNCHRONIZE */, 0, wide(SETTINGS_MUTEX).as_ptr());
        if h.is_null() {
            return false;
        }
        CloseHandle(h);
        true
    }
}

/// Called by the settings window when it starts. Returns false if one is
/// already open, after bringing that one to the front.
pub fn claim_settings_window() -> bool {
    unsafe {
        let mutex = CreateMutexW(null(), 0, wide(SETTINGS_MUTEX).as_ptr());
        if !mutex.is_null() && GetLastError() == ERROR_ALREADY_EXISTS {
            let hwnd = FindWindowW(null(), wide(crate::settings::TITLE).as_ptr());
            if !hwnd.is_null() {
                if IsIconic(hwnd) != 0 {
                    ShowWindow(hwnd, SW_RESTORE);
                }
                SetForegroundWindow(hwnd);
            }
            return false;
        }
        true // the handle is kept for the life of the process
    }
}

/// Open a folder in Explorer.
pub fn open_folder(path: &std::path::Path) {
    let _ = std::process::Command::new("explorer").arg(path).spawn();
}

/// Ask the running wallpaper to quit.
pub fn stop_wallpaper() {
    unsafe {
        let hwnd = FindWindowW(wide(CONTROL_CLASS).as_ptr(), null());
        if !hwnd.is_null() {
            PostMessageW(hwnd, WM_CLOSE, 0, 0);
        }
    }
}

const RUN_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";

/// Does the wallpaper start when the user signs in?
pub fn autostart_enabled() -> bool {
    unsafe {
        let mut key: HKEY = null_mut();
        if RegOpenKeyExW(HKEY_CURRENT_USER, wide(RUN_KEY).as_ptr(), 0, KEY_QUERY_VALUE, &mut key) != 0 {
            return false;
        }
        let found = RegQueryValueExW(key, wide("Metaballs").as_ptr(), null(), null_mut(), null_mut(), null_mut()) == 0;
        RegCloseKey(key);
        found
    }
}

pub fn set_autostart(on: bool) -> bool {
    unsafe {
        let mut key: HKEY = null_mut();
        if RegOpenKeyExW(HKEY_CURRENT_USER, wide(RUN_KEY).as_ptr(), 0, KEY_SET_VALUE, &mut key) != 0 {
            return false;
        }
        let name = wide("Metaballs");
        let ok = if on {
            let exe = std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_default();
            let value = wide(&format!("\"{exe}\""));
            RegSetValueExW(key, name.as_ptr(), 0, REG_SZ, value.as_ptr() as *const u8, (value.len() * 2) as u32) == 0
        } else {
            RegDeleteValueW(key, name.as_ptr()) == 0
        };
        RegCloseKey(key);
        ok
    }
}
