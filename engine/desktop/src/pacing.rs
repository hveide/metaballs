//! Windows frame deadlines, expressed in seconds on the host's monotonic clock.
//! Query the compositor for phase only if the requested cadence can track it.
#[derive(Default)]
pub struct Pacer {
    next_probe: f64,
    interval: f64,
    refresh: Option<f64>,
}

impl Pacer {
    /// Keep a fixed deadline for non-integer ratios such as 60 fps on 144 Hz.
    /// In that case the VBlank phase is unused. Recheck twice a second and
    /// immediately on rate changes. Integer ratios still track every VBlank.
    pub fn next(&mut self, now: f64, due: f64, interval: f64, probe: impl FnOnce() -> Option<(f64, f64)>) -> f64 {
        // After a stall, give the next frame a full interval instead of
        // submitting two frames almost together.
        let base = if now - due >= interval * 0.5 { now } else { due };
        if now >= self.next_probe || self.interval != interval {
            self.interval = interval;
            let sample = probe();
            self.refresh = sample.map(|(_, refresh)| refresh);
            if let Some((vblank, refresh)) = sample {
                let cadence = (interval / refresh).round().max(1.0) * refresh;
                if (cadence - interval).abs() <= interval * 0.035 {
                    self.next_probe = now;
                    let lead = (refresh * 0.25).clamp(0.002, 0.004);
                    let anchor = vblank - lead;
                    let phase = ((base + cadence - anchor) / refresh).round();
                    let snapped = anchor + phase * refresh;
                    return if snapped <= now + cadence * 0.4 {
                        snapped + cadence
                    } else {
                        snapped
                    };
                }
            }
            self.next_probe = now + 0.5;
        }
        base + interval
    }

    pub fn refresh(&self) -> Option<f64> {
        self.refresh
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn incommensurate_rates_keep_sixty_fps_with_rare_queries() {
        let mut clock = Pacer::default();
        let mut due = 0.0;
        let mut probes = 0;
        for _ in 0..600 {
            due = clock.next(due + 0.0003, due, 1.0 / 60.0, || {
                probes += 1;
                Some((0.0, 1.0 / 144.0))
            });
        }
        assert!((due - 10.0).abs() < 1e-8);
        assert!((19..=20).contains(&probes));
        assert_eq!(clock.refresh(), Some(1.0 / 144.0));
    }

    #[test]
    fn rate_changes_restore_vblank_lock_and_stalls_do_not_cause_bursts() {
        let mut clock = Pacer::default();
        let first = clock.next(0.0, 0.0, 1.0 / 60.0, || Some((0.0, 1.0 / 144.0)));
        let due = clock.next(first, first, 1.0 / 30.0, || Some((0.0, 1.0 / 120.0)));
        assert_eq!(clock.refresh(), Some(1.0 / 120.0));
        assert!(((due + 0.25 / 120.0) * 120.0 - 6.0).abs() < 1e-8);
        let next = clock.next(due, due, 1.0 / 30.0, || Some((0.0, 1.0 / 120.0)));
        assert!((next - due - 1.0 / 30.0).abs() < 1e-8);
        for delay in [0.015, 0.024, 0.04, 0.046] {
            let at = next + delay;
            let after = clock.next(at, next, 1.0 / 60.0, || None);
            assert!((after - at - 1.0 / 60.0).abs() < 1e-8);
        }
    }
}
