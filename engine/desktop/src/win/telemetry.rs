//! Read only hardware and timing counters relevant to the wallpaper.
//! No inventory of windows, input coordinates, user names or file paths.
use super::*;
use serde_json::{json, Value};
use windows_sys::Win32::System::ProcessStatus::PROCESS_MEMORY_COUNTERS_EX;
use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};

unsafe fn machine_string(key: &str, name: &str) -> Option<String> {
    let mut buffer = [0u16; 256];
    let mut bytes = std::mem::size_of_val(&buffer) as u32;
    let err = RegGetValueW(
        HKEY_LOCAL_MACHINE,
        wide(key).as_ptr(),
        wide(name).as_ptr(),
        RRF_RT_REG_SZ,
        null_mut(),
        buffer.as_mut_ptr().cast(),
        &mut bytes,
    );
    if err != ERROR_SUCCESS {
        return None;
    }
    Some(
        String::from_utf16_lossy(&buffer[..bytes as usize / 2])
            .trim_end_matches('\0')
            .trim()
            .to_owned(),
    )
}

unsafe fn ram() -> Option<MEMORYSTATUSEX> {
    let mut mem = MEMORYSTATUSEX {
        dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    (GlobalMemoryStatusEx(&mut mem) != 0).then_some(mem)
}

pub(super) unsafe fn hardware(engine: &Engine, simulate_battery: bool, timer: bool, qpc_freq: i64) -> Value {
    let gpu = &engine.gpu;
    let a = gpu.adapter.get_info();
    let version = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";
    json!({
        "osBuild": machine_string(version, "CurrentBuildNumber"),
        "osRelease": machine_string(version, "DisplayVersion"),
        "arch": std::env::consts::ARCH,
        "processor": machine_string(r"HARDWARE\DESCRIPTION\System\CentralProcessor\0", "ProcessorNameString"),
        "logicalCpus": GetActiveProcessorCount(ALL_PROCESSOR_GROUPS),
        "ramBytes": ram().map(|m| m.ullTotalPhys),
        "highResolutionTimer": timer,
        "qpcHz": qpc_freq,
        "simulatedBattery": simulate_battery,
        "gpu": {
            "name": a.name, "vendorId": a.vendor, "deviceId": a.device,
            "backend": format!("{:?}", a.backend), "type": format!("{:?}", a.device_type),
            "driver": a.driver, "driverInfo": a.driver_info,
            "software": gpu.software,
            "gpuTimestampPeriodNs": gpu.device.features().contains(wgpu::Features::TIMESTAMP_QUERY).then(|| gpu.queue.get_timestamp_period()),
            "subgroupRange": [a.subgroup_min_size, a.subgroup_max_size],
            "maxTexture2D": gpu.device.limits().max_texture_dimension_2d
        },
    })
}

unsafe fn cpu_totals() -> Option<(u64, u64)> {
    let mut times: [FILETIME; 3] = std::mem::zeroed();
    let [idle, kernel, user] = &mut times;
    if GetSystemTimes(idle, kernel, user) == 0 {
        return None;
    }
    let ticks = |v: &FILETIME| ((v.dwHighDateTime as u64) << 32) | u64::from(v.dwLowDateTime);
    Some((ticks(idle), ticks(kernel) + ticks(user)))
}

unsafe fn cpu_frequency() -> Option<Value> {
    let count = GetActiveProcessorCount(ALL_PROCESSOR_GROUPS) as usize;
    if count == 0 || count > 4096 {
        return None;
    }
    let mut processors = vec![PROCESSOR_POWER_INFORMATION::default(); count];
    let size = std::mem::size_of_val(&processors[..]) as u32;
    if CallNtPowerInformation(ProcessorInformation, null(), 0, processors.as_mut_ptr().cast(), size) != 0 {
        return None;
    }
    let mhz = processors.iter().map(|p| p.CurrentMhz);
    Some(json!({
        "min": mhz.clone().min(), "max": mhz.clone().max(),
        "mean": mhz.map(u64::from).sum::<u64>() / count as u64,
        "maxLimit": processors.iter().map(|p| p.MhzLimit).max()
    }))
}

pub(super) unsafe fn counters(previous: &mut Option<(u64, u64)>, b: Option<SYSTEM_BATTERY_STATE>) -> Value {
    let mut handles = 0;
    let process = GetCurrentProcess();
    let mut io = IO_COUNTERS::default();
    let mut m = PROCESS_MEMORY_COUNTERS_EX {
        cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
        ..Default::default()
    };
    let memory_ok = K32GetProcessMemoryInfo(process, (&mut m as *mut PROCESS_MEMORY_COUNTERS_EX).cast(), m.cb) != 0;
    let cpu = cpu_totals().and_then(|(idle, total)| {
        let (old_idle, old_total) = previous.replace((idle, total))?;
        let elapsed = total.checked_sub(old_total)?;
        let busy = elapsed.checked_sub(idle.checked_sub(old_idle)?)?;
        (elapsed > 0).then(|| (busy as f64 / elapsed as f64) * 100.0)
    });
    json!({
        "systemCpuPercent": cpu,
        "desktopComposition": composition(),
        "reportedCpuMHz": cpu_frequency(),
        "availableRamBytes": ram().map(|m| m.ullAvailPhys),
        "processHandles": (GetProcessHandleCount(process, &mut handles) != 0).then_some(handles),
        "processMemory": memory_ok.then(|| json!({
            "peakWorkingSetBytes": m.PeakWorkingSetSize, "privateBytes": m.PrivateUsage, "pageFaults": m.PageFaultCount
        })),
        "processIo": (GetProcessIoCounters(process, &mut io) != 0).then(|| json!({
            "reads": io.ReadOperationCount, "writes": io.WriteOperationCount,
            "readBytes": io.ReadTransferCount, "writtenBytes": io.WriteTransferCount
        })),
        "battery": b.filter(|v| v.BatteryPresent).map(|v| json!({
            "acOnline": v.AcOnLine, "charging": v.Charging, "discharging": v.Discharging,
            "capacityRaw": v.RemainingCapacity, "maxCapacityRaw": v.MaxCapacity,
            "rateRaw": v.Rate as i32, "estimatedSeconds": (v.EstimatedTime != u32::MAX).then_some(v.EstimatedTime)
        }))
    })
}

/// Monitor ordering matches the output indices, including a test window.
/// Sample only at start and display changes to avoid querying modes every frame.
pub(super) unsafe fn displays(screens: &[Screen]) -> Vec<Option<Value>> {
    screens
        .iter()
        .map(|screen| {
            let monitor = MonitorFromRect(&screen.rect, MONITOR_DEFAULTTONEAREST);
            let mut info = MONITORINFOEXW::default();
            info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
            let mut mode = DEVMODEW {
                dmSize: std::mem::size_of::<DEVMODEW>() as u16,
                ..Default::default()
            };
            if GetMonitorInfoW(monitor, &mut info.monitorInfo) == 0
                || EnumDisplaySettingsW(info.szDevice.as_ptr(), ENUM_CURRENT_SETTINGS, &mut mode) == 0
            {
                return None;
            }
            Some(json!({
                "primary": info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0,
                "pixels": [mode.dmPelsWidth, mode.dmPelsHeight],
                "bitsPerPixel": mode.dmBitsPerPel,
                "nominalHz": (mode.dmDisplayFrequency > 1).then_some(mode.dmDisplayFrequency),
            }))
        })
        .collect()
}

/// Composition counters are desktop-wide. Drivers may leave them unavailable.
unsafe fn composition() -> Option<Value> {
    let mut t = DWM_TIMING_INFO {
        cbSize: std::mem::size_of::<DWM_TIMING_INFO>() as u32,
        ..Default::default()
    };
    if DwmGetCompositionTimingInfo(null_mut(), &mut t) != 0 || t.qpcRefreshPeriod == 0 {
        return None;
    }
    // Copy fields out of the packed Win32 structure before serialization.
    let (refresh, submitted, confirmed, late, outstanding) = (
        t.cRefresh,
        t.cFrameSubmitted,
        t.cFrameConfirmed,
        t.cFramesLate,
        t.cFramesOutstanding,
    );
    let (displayed, dropped, missed) = (t.cFramesDisplayed, t.cFramesDropped, t.cFramesMissed);
    Some(json!({
        "refresh":refresh, "submitted":submitted, "confirmed":confirmed, "late":late,
        "outstanding":outstanding, "displayed":displayed, "dropped":dropped, "missed":missed
    }))
}
