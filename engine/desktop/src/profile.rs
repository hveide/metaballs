//! Opt-in performance recordings. The wallpaper owns the session so the
//! settings window can be closed. Samples are independently readable JSON
//! lines. A short writer queue keeps disk I/O off the render thread.
use crate::config::Config;
use metaballs_render::output::{FrameTimings, Shown};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::fs::File;
use std::io::{self, BufWriter, Write};
use std::path::Path;
use std::sync::mpsc::{sync_channel, SyncSender};
use std::thread::JoinHandle;
use std::time::{SystemTime, UNIX_EPOCH};

pub const DURATIONS: [u32; 3] = [30, 120, 300];
pub const DIRECTORY: &str = "Profiles";

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Status {
    pub active: bool,
    pub file: String,
    pub error: Option<String>,
    pub duration: u32,
    pub elapsed: f64,
    pub frames: u64,
    pub probes: u64,
    pub late: u64,
    pub p95_ms: Option<f64>,
}

// Column names live in each log. Compact numeric arrays keep a five-minute
// multi-monitor capture small. All timestamps are relative to recording start.
const TICKS: [&str; 12] = [
    "tUs",
    "intervalUs",
    "targetUs",
    "wakeLateUs",
    "simulationDtUs",
    "hostWorkUs",
    "refreshPeriodUs",
    "presented",
    "interacting",
    "desktopInputChanged",
    "waited",
    "messagePumpUs",
];

#[derive(Default)]
pub struct Wake {
    pub input_changed: bool,
    pub waited: bool,
    pub pump_us: u64,
}

const OUTPUTS: [&str; 15] = [
    "tUs",
    "screen",
    "frame",
    "result",
    "width",
    "height",
    "blobs",
    "farBlobs",
    "configureUs",
    "acquireUs",
    "simulationUs",
    "encodeSubmitUs",
    "fallbackWaitUs",
    "presentUs",
    "scalePpm",
];
const QUERIES: [&str; 7] = [
    "receivedUs",
    "screen",
    "sourceFrame",
    "totalNs",
    "backgroundOrFieldNs",
    "shadeOrComposeNs",
    "upscaleNs",
];

#[derive(Default, Serialize)]
struct Batch {
    ticks: Vec<[u64; TICKS.len()]>,
    outputs: Vec<[u64; OUTPUTS.len()]>,
    queries: Vec<[u64; QUERIES.len()]>,
    polls: Vec<[u64; 2]>,
    events: Vec<Value>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Sample {
    kind: &'static str,
    elapsed_ms: u64,
    telemetry: Value,
    #[serde(flatten)]
    batch: Batch,
    #[serde(skip_serializing_if = "Option::is_none")]
    summary: Option<Value>,
}

struct Writer {
    send: SyncSender<Sample>,
    thread: JoinHandle<io::Result<()>>,
}

impl Writer {
    fn new(file: File, header: &Value) -> io::Result<Self> {
        let mut out = BufWriter::new(file);
        serde_json::to_writer(&mut out, header)?;
        out.write_all(b"\n")?;
        out.flush()?;
        let (send, receive) = sync_channel::<Sample>(4);
        let thread = std::thread::Builder::new().name("profile-writer".into()).spawn(move || {
            for sample in receive {
                serde_json::to_writer(&mut out, &sample)?;
                out.write_all(b"\n")?;
                out.flush()?;
            }
            Ok(())
        })?;
        Ok(Self { send, thread })
    }

    fn finish(self) -> io::Result<()> {
        drop(self.send);
        self.thread.join().map_err(|_| io::Error::other("profile writer stopped"))?
    }
}

struct Recording {
    writer: Writer,
    start: f64,
    config: Config,
    start_with_windows: bool,
    batch: Batch,
    prev_tick: Option<f64>,
    intervals: Vec<u64>,
    gpu_ns: Vec<u64>,
    work_us: Vec<u64>,
    failed: u64,
    hidden: u64,
    samples: u64,
}

fn us(t: f64) -> u64 {
    (t * 1e6).round() as u64
}

fn stats(v: &mut [u64]) -> Value {
    if v.is_empty() {
        return Value::Null;
    }
    v.sort_unstable();
    let pct = |n: usize| v[(v.len() * n).div_ceil(100) - 1];
    json!({
        "n": v.len(), "mean": v.iter().map(|&x| x as f64).sum::<f64>() / v.len() as f64,
        "min": v[0], "p50": pct(50), "p95": pct(95), "p99": pct(99), "max": v[v.len()-1]
    })
}

#[derive(Default)]
pub struct Recorder {
    pub status: Status,
    session: Option<Recording>,
}

impl Recorder {
    pub fn start(&mut self, dir: &Path, now: f64, duration: u32, metadata: Value, cfg: &Config, start_with_windows: bool) {
        if self.session.is_some() || !DURATIONS.contains(&duration) {
            return;
        }
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64;
        let name = format!("metaballs-{stamp}.jsonl");
        self.status = Status {
            duration,
            ..Default::default()
        };
        let open = || -> io::Result<Writer> {
            let folder = dir.join(DIRECTORY);
            std::fs::create_dir_all(&folder)?;
            let file = File::create_new(folder.join(&name))?;
            let header = json!({
                "kind": "header", "schema": "metaballs.profile.v1", "version": crate::VERSION,
                "startedUnixMs": stamp, "durationSeconds": duration, "hardware": metadata,
                "configuration": configuration(cfg, start_with_windows),
                "columns": { "ticks": TICKS, "outputs": OUTPUTS, "queries": QUERIES, "polls": ["tUs", "costUs"] },
                "results": { "1":"presented", "2":"hiddenOrTimeout", "3":"surfaceFailure" },
                "notes": [
                    "CPU timings are wall durations. A zero interval marks a fresh start or resume.",
                    "GPU probes are asynchronous and sampled. Correlate sourceFrame with frame on the same screen.",
                    "Field time includes mip generation. Direct output includes tone mapping in shading and has zero upscale time.",
                    "GPU timestamps exclude the system compositor. Fallback waits are CPU wall time and never GPU samples.",
                    "drawWatts covers the whole computer. CPU percent is relative to one logical core.",
                    "A late tick woke at least half a target interval late. It need not imply a dropped display frame.",
                    "interacting includes an 8 s grace period. desktopInputChanged marks a pointer update or button change on the wallpaper.",
                    "waited indicates an OS wait before this loop. messagePumpUs measures the final message dispatch before a tick.",
                    "refreshPeriodUs is sampled twice a second when the target interval is not a multiple of the refresh period."
                ]
            });
            Writer::new(file, &header)
        };
        match open() {
            Ok(writer) => {
                self.status.file = name;
                self.status.active = true;
                self.session = Some(Recording {
                    writer,
                    start: now,
                    config: cfg.clone(),
                    start_with_windows,
                    batch: Batch::default(),
                    prev_tick: None,
                    intervals: Vec::new(),
                    gpu_ns: Vec::new(),
                    work_us: Vec::new(),
                    failed: 0,
                    hidden: 0,
                    samples: 0,
                });
            }
            Err(e) => self.status.error = Some(format!("Could not start recording. {e}")),
        }
    }

    pub fn expired(&self, now: f64) -> bool {
        self.session
            .as_ref()
            .is_some_and(|s| now - s.start >= f64::from(self.status.duration))
    }

    pub fn event(&mut self, now: f64, event: Value) {
        if let Some(s) = &mut self.session {
            s.batch.events.push(json!({"tUs": us(now-s.start), "change": event}));
            s.prev_tick = None;
        }
    }

    /// Keep a full snapshot on each applied change. Compare against the
    /// recorder's own copy, since tray actions edit the host config in place.
    pub fn settings(&mut self, now: f64, cfg: &Config, start_with_windows: bool) {
        let Some(s) = &mut self.session else { return };
        if s.config == *cfg && s.start_with_windows == start_with_windows {
            return;
        }
        s.config = cfg.clone();
        s.start_with_windows = start_with_windows;
        self.event(now, json!({"configuration": configuration(cfg, start_with_windows)}));
    }

    pub fn poll(&mut self, now: f64, duration_us: u64) {
        if let Some(s) = &mut self.session {
            s.batch.polls.push([us(now - s.start), duration_us]);
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn tick(
        &mut self,
        now: f64,
        target: f64,
        late: f64,
        dt: f32,
        work: f64,
        refresh: Option<f64>,
        presented: bool,
        interacting: bool,
        wake: Wake,
    ) {
        let Some(s) = &mut self.session else { return };
        let interval = s.prev_tick.replace(now).map_or(0, |prev| us(now - prev));
        if interval > 0 {
            s.intervals.push(interval);
        }
        s.work_us.push(us(work));
        self.status.frames += u64::from(presented);
        self.status.late += u64::from(late >= target * 0.5);
        s.batch.ticks.push([
            us(now - s.start),
            interval,
            us(target),
            us(late),
            us(dt.into()),
            us(work),
            us(refresh.unwrap_or_default()),
            presented.into(),
            interacting.into(),
            wake.input_changed.into(),
            wake.waited.into(),
            wake.pump_us,
        ]);
    }

    #[allow(clippy::too_many_arguments)]
    pub fn output(
        &mut self,
        now: f64,
        index: usize,
        frame: u64,
        result: Shown,
        size: (u32, u32),
        counts: (usize, usize),
        scale: f32,
        timing: FrameTimings,
    ) {
        let Some(s) = &mut self.session else { return };
        let t = us(now - s.start);
        let code = match result {
            Shown::Yes => 1,
            Shown::Hidden => {
                s.hidden += 1;
                2
            }
            Shown::Failed => {
                s.failed += 1;
                3
            }
        };
        s.batch.outputs.push([
            t,
            index as u64,
            frame,
            code,
            size.0.into(),
            size.1.into(),
            counts.0 as u64,
            counts.1 as u64,
            timing.configure_us,
            timing.acquire_us,
            timing.simulate_us,
            timing.submit_us,
            timing.fallback_wait_us.unwrap_or_default(),
            timing.present_us,
            (scale * 1e6).round() as u64,
        ]);
        if let Some((source, gpu)) = timing.gpu {
            if let Some([first, shade, upscale]) = gpu.passes_ns {
                s.batch.queries.push([t, index as u64, source, gpu.total_ns, first, shade, upscale]);
                s.gpu_ns.push(gpu.total_ns);
                self.status.probes += 1;
            }
        }
    }

    /// The caller supplies one final sample on stop, shutdown or timeout.
    pub fn sample(&mut self, now: f64, telemetry: Value, finish: Option<&str>) {
        let Some(s) = &mut self.session else { return };
        self.status.elapsed = (now - s.start).max(0.0);
        let batch = std::mem::take(&mut s.batch);
        let mut intervals: Vec<_> = batch.ticks.iter().map(|r| r[1]).filter(|&v| v > 0).collect();
        if !intervals.is_empty() {
            let k = (intervals.len() * 95).div_ceil(100) - 1;
            self.status.p95_ms = Some(*intervals.select_nth_unstable(k).1 as f64 / 1000.0);
        }
        s.samples += 1;
        let summary = finish.map(|reason| {
            json!({
                "finalConfiguration": configuration(&s.config, s.start_with_windows),
                "reason": reason, "samples": s.samples, "presentedTicks": self.status.frames,
                "lateTicks": self.status.late, "surfaceFailures": s.failed, "hiddenOrTimeout": s.hidden,
                "intervalUs": stats(&mut s.intervals), "hostWorkUs": stats(&mut s.work_us),
                "gpuNsPerOutput": stats(&mut s.gpu_ns),
            })
        });
        let record = Sample {
            kind: if finish.is_some() { "end" } else { "sample" },
            elapsed_ms: (self.status.elapsed * 1000.0).round() as u64,
            telemetry,
            batch,
            summary,
        };
        let failed = s.writer.send.try_send(record).is_err();
        if finish.is_some() || failed {
            self.status.active = false;
            let writer = self.session.take().unwrap().writer;
            self.status.error = match writer.finish() {
                Err(e) => Some(format!("Recording incomplete. {e}")),
                Ok(()) if failed => Some("Recording incomplete. Storage could not keep up.".into()),
                Ok(()) => None,
            };
        }
    }
}

fn configuration(cfg: &Config, start_with_windows: bool) -> Value {
    let resolved = cfg.state.params.resolved();
    json!({
        "params": cfg.state.params, "presets": cfg.state.sel, "app": cfg.app,
        "startWithWindows": start_with_windows,
        "wallpaperMode": if cfg.app.video.enabled { "video" } else { "live" },
        "interactionEnabled": !cfg.app.video.enabled && resolved.interaction_enabled(),
        "effectiveEngine": resolved.effective_engine(),
        "effectiveTuning": {
            "size": resolved.size, "count": resolved.count, "particles": resolved.particles, "speed": resolved.speed
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use metaballs_render::GpuTimes;
    use std::path::PathBuf;

    fn scratch(test: &str) -> PathBuf {
        let id = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../target")
            .join(format!("profile-test-{test}-{id}"));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn capture_keeps_raw_samples_and_excludes_pauses_from_percentiles() {
        let dir = scratch("capture");
        let mut r = Recorder::default();
        r.start(&dir, 5.0, 30, json!({"gpu":"test"}), &Config::default(), false);
        assert!(r.status.active);
        assert!(!r.expired(34.99));
        assert!(r.expired(35.0));
        let path = dir.join(DIRECTORY).join(&r.status.file);
        assert!(path.is_file());
        let wake = Wake {
            input_changed: true,
            waited: true,
            pump_us: 72,
        };
        r.tick(5.1, 0.05, 0.0, 0.05, 0.002, Some(1.0 / 60.0), true, true, wake);
        r.tick(5.15, 0.05, 0.03, 0.05, 0.001, None, true, true, Wake::default());
        let sample = FrameTimings {
            gpu: Some((
                7,
                GpuTimes {
                    total_ns: 150_000,
                    passes_ns: Some([20000, 110000, 0]),
                },
            )),
            simulate_us: 34,
            ..Default::default()
        };
        r.output(5.15, 1, 8, Shown::Yes, (800, 450), (13, 2), 1.0, sample);
        r.poll(5.2, 122);
        r.event(5.3, json!({"state":"paused"}));
        r.sample(6.0, json!({"state":"paused"}), None);
        r.tick(20.0, 0.05, 0.0, 0.05, 0.002, None, false, false, Wake::default());
        r.output(20.0, 0, 0, Shown::Hidden, (0, 0), (0, 0), 1.0, FrameTimings::default());
        r.sample(35.0, json!({"state":"covered"}), Some("duration"));
        assert!(!r.status.active);
        assert!(r.status.error.is_none());
        let rows: Vec<Value> = std::fs::read_to_string(path)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0]["schema"], "metaballs.profile.v1");
        assert_eq!(rows[1]["queries"][0], json!([150000, 1, 7, 150000, 20000, 110000, 0]));
        for (name, columns) in rows[0]["columns"].as_object().unwrap() {
            assert_eq!(rows[1][name][0].as_array().unwrap().len(), columns.as_array().unwrap().len());
        }
        assert_eq!(&rows[1]["ticks"][0].as_array().unwrap()[9..], &[json!(1), json!(1), json!(72)]);
        let summary = &rows[2]["summary"];
        assert_eq!(summary["reason"], "duration");
        assert_eq!(summary["lateTicks"], 1);
        assert_eq!(summary["presentedTicks"], 2);
        assert_eq!(summary["hiddenOrTimeout"], 1);
        assert_eq!(summary["intervalUs"]["max"], 50000);
        assert_eq!(summary["gpuNsPerOutput"]["p95"], 150000);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn logs_all_settings_at_start_on_applied_changes_and_at_stop() {
        let dir = scratch("settings");
        let mut cfg = Config::default();
        cfg.state.apply_look("mercury");
        cfg.state.apply_preset("power", "smooth");
        cfg.state.params.count_mul = 0.6;
        cfg.state.params.size_mul = 1.6;
        let mut r = Recorder::default();
        r.start(&dir, 1.0, 30, Value::Null, &cfg, true);
        let initial = cfg.clone();
        r.settings(1.1, &cfg, true); // unchanged, no duplicate
        cfg.app.paused = true;
        r.settings(1.2, &cfg, true);
        r.settings(1.3, &cfg, false); // registry setting only
        cfg.app.windows_upscale_on_ac = true;
        cfg.state.apply_preset("interact", "none");
        cfg.state.params.zoom = 1.5;
        r.settings(1.4, &cfg, false);
        r.sample(1.5, Value::Null, Some("stopped"));
        let text = std::fs::read_to_string(dir.join(DIRECTORY).join(&r.status.file)).unwrap();
        let rows: Vec<Value> = text.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
        let header = &rows[0]["configuration"];
        assert_eq!(header["startWithWindows"], true);
        assert_eq!(header["effectiveTuning"]["count"], 3.0);
        assert_eq!(header["interactionEnabled"], true);
        let events = rows[1]["events"].as_array().unwrap();
        assert_eq!(events.len(), 3);
        assert_eq!(events[0]["change"]["configuration"]["app"]["paused"], true);
        assert_eq!(events[1]["change"]["configuration"]["startWithWindows"], false);
        let end = &rows[1]["summary"]["finalConfiguration"];
        assert_eq!(end, &events[2]["change"]["configuration"]);
        assert_eq!(end["interactionEnabled"], false);
        for (snapshot, expected) in [(header, &initial), (end, &cfg)] {
            let saved = json!({"params":snapshot["params"], "sel":snapshot["presets"], "app":snapshot["app"]});
            assert_eq!(Config::from_json(&saved.to_string()).as_ref(), Some(expected));
            // Include even the options that equal their defaults.
            let params: metaballs_core::Params = serde_json::from_value(snapshot["params"].clone()).unwrap();
            assert_eq!(params, expected.state.params);
            assert_eq!(snapshot["app"], json!(expected.app));
            assert_eq!(snapshot["presets"], json!(expected.state.sel));
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn start_errors_do_not_report_success_or_overwrite_existing_files() {
        let dir = scratch("failure");
        let blocked = dir.join(DIRECTORY);
        std::fs::write(&blocked, b"existing").unwrap();
        let mut r = Recorder::default();
        r.start(&dir, 0.0, 300, Value::Null, &Config::default(), false);
        assert!(r.status.error.is_some());
        assert!(!r.status.active);
        assert!(r.status.file.is_empty());
        assert_eq!(std::fs::read(&blocked).unwrap(), b"existing");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn stopping_while_covered_preserves_the_log_and_clears_the_session() {
        let dir = scratch("manual");
        let mut r = Recorder::default();
        r.start(&dir, 1.0, 120, Value::Null, &Config::default(), false);
        let name = r.status.file.clone();
        r.start(&dir, 2.0, 300, Value::Null, &Config::default(), false);
        assert_eq!(r.status.duration, 120);
        r.sample(3.0, json!({"state":"covered"}), Some("stopped"));
        assert_eq!(r.status.file, name);
        assert_eq!(r.status.elapsed, 2.0);
        let text = std::fs::read_to_string(dir.join(DIRECTORY).join(name)).unwrap();
        let end: Value = serde_json::from_str(text.lines().last().unwrap()).unwrap();
        assert_eq!(end["kind"], "end");
        assert_eq!(end["summary"]["reason"], "stopped");
        assert!(end["summary"]["intervalUs"].is_null());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
