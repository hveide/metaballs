//! Linux development backend. Windows builds require no external encoder.
use super::{Clip, Path, Quality};
use std::io::Write;
use std::process::{Child, Command, Stdio};

pub(super) struct Encoder(Child);
impl Encoder {
    pub fn new(path: &Path, c: Clip) -> Result<Self, String> {
        let crf = match c.options.quality {
            Quality::High => "14",
            Quality::Balanced => "18",
            Quality::Small => "21",
        };
        let child = Command::new("ffmpeg")
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-nostdin",
                "-y",
                "-f",
                "rawvideo",
                "-pix_fmt",
                "rgba",
                "-s",
                &format!("{}x{}", c.width, c.height),
                "-r",
                &c.options.fps.to_string(),
                "-i",
                "pipe:0",
                "-an",
                "-vf",
                "scale=out_color_matrix=bt709",
                "-colorspace",
                "bt709",
                "-color_primaries",
                "bt709",
                "-color_trc",
                "bt709",
                "-c:v",
                "libx264",
                "-pix_fmt",
                "yuv420p",
                "-crf",
                crf,
                "-preset",
                "fast",
                "-movflags",
                "+faststart",
            ])
            .arg(path)
            .stdin(Stdio::piped())
            .spawn()
            .map_err(|e| format!("Cannot run FFmpeg: {e}"))?;
        Ok(Self(child))
    }
    pub fn write(&mut self, pixels: &[u8]) -> Result<(), String> {
        self.0.stdin.as_mut().unwrap().write_all(pixels).map_err(super::io)
    }
    pub fn finish(mut self) -> Result<(), String> {
        drop(self.0.stdin.take());
        let status = self.0.wait().map_err(super::io)?;
        if status.success() {
            Ok(())
        } else {
            Err(format!("Encoder exited with {status}"))
        }
    }
}
impl Drop for Encoder {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
