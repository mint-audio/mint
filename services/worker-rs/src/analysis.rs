use crate::api::AnalysisControls;
use crate::job::{Ctx, JobErr};
use crate::tools::Tools;
use serde_json::Value;
use std::path::Path;

#[cfg(all(feature = "analysis", target_os = "linux"))]
pub const SUPPORTED: bool = true;
#[cfg(not(all(feature = "analysis", target_os = "linux")))]
pub const SUPPORTED: bool = false;

pub const UNSUPPORTED_REASON: &str = "analysis needs a Linux host or VM";

pub struct Analysed {
    pub result: Value,
    pub engine_version: String,
}

#[cfg(all(feature = "analysis", target_os = "linux"))]
pub fn analyse(
    tools: &Tools,
    file: &Path,
    controls: &AnalysisControls,
    ctx: &Ctx,
) -> Result<Analysed, JobErr> {
    use mint_analysis_lease::decoder::{Limits, Tools as DecoderTools};
    use mint_analysis_lease::engine::{analyze_v3, EngineError, SourceFingerprint};
    use std::os::unix::fs::MetadataExt;
    use std::time::Duration;

    let (Some(ffmpeg), Some(ffprobe)) = (&tools.ffmpeg, &tools.ffprobe) else {
        return Err(JobErr::permanent("ffmpeg is unavailable"));
    };
    let absolute = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let decoder_tools = DecoderTools {
        ffmpeg: absolute(ffmpeg),
        ffprobe: absolute(ffprobe),
    };
    let limits = Limits {
        max_input_bytes: 2 << 30,
        max_pcm_bytes: 1 << 30,
        max_probe_bytes: 1 << 20,
        max_stderr_bytes: 1 << 20,
        max_duration: Duration::from_secs(controls.max_duration_sec.clamp(1, 24 * 3600)),
        timeout: Duration::from_secs(controls.timeout_sec.clamp(1, 3600)),
    };
    let handle =
        std::fs::File::open(file).map_err(|e| JobErr::retry(format!("cannot open track: {e}")))?;
    let meta = handle
        .metadata()
        .map_err(|e| JobErr::retry(format!("cannot read track: {e}")))?;
    let source = SourceFingerprint {
        bytes: meta.len(),
        mtime_ms: (meta.mtime() * 1000) as f64,
    };
    match analyze_v3(&handle, &decoder_tools, &limits, source, &ctx.cancel, None) {
        Ok((validated, _)) => {
            let result = validated.as_json().clone();
            let engine_version = result["algorithm"]
                .as_str()
                .unwrap_or("mint-dsp-v3")
                .to_string();
            Ok(Analysed {
                result,
                engine_version,
            })
        }
        Err(EngineError::Cancelled) => Err(JobErr::Cancelled),
        Err(EngineError::Timeout) => Err(JobErr::retry("analysis timed out")),
        Err(EngineError::InputLimit) => Err(JobErr::permanent("track exceeds analysis limits")),
        Err(error) => Err(JobErr::permanent(format!("analysis failed: {error:?}"))),
    }
}

#[cfg(not(all(feature = "analysis", target_os = "linux")))]
pub fn analyse(_: &Tools, _: &Path, _: &AnalysisControls, _: &Ctx) -> Result<Analysed, JobErr> {
    Err(JobErr::permanent(UNSUPPORTED_REASON))
}
