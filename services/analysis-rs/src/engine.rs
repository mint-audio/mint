//! Synchronous measurement engine for an already-open cache file.
//!
//! The caller must verify that the source fingerprint corresponds to the
//! transferred bytes, and must verify the source again before publishing.
//! Stability of this local file alone does not establish source stability.
//! Decoder subprocess isolation and its exclusive child-wait requirements
//! still apply. The timeout is checked between bounded reads and PCM callbacks
//! and around finalization; it cannot preempt a kernel read or a DSP call.
//! DSP accepts at most eight channels; an unsupported stream can instead
//! report a decoder error if FFmpeg exits before delivering its first PCM.
//!
//! FFmpeg diagnostics are reduced to a UTF-8-safe 16,384-byte tail for
//! assembly. Node retains 16,384 UTF-16 code units, so non-ASCII diagnostics
//! can retain less text here. The decoder's configured stderr cap still applies.

use crate::assembly::{
    assemble_analysis, assemble_analysis_v3, AssemblyError, AssemblyInput, V3AssemblyInput,
    VerifiedFingerprint,
};
use crate::decoder::{self, Limits, Tools};
use crate::dsp::{DspError, MultichannelDescriptors, SAMPLE_RATE};
use crate::v3::{self, ModelTier, V3Measurements};
use crate::ValidatedAnalysis;
use chrono::{SecondsFormat, Utc};
use sha2::{Digest, Sha256};
use std::fmt;
use std::fs::{File, Metadata};
use std::io;
use std::os::unix::fs::{FileExt, MetadataExt};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

const HASH_CHUNK_BYTES: usize = 64 * 1024;
const MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;
const MAX_DSP_CHANNELS: u32 = 8;

/// Caller-verified metadata of the original source, not the temporary copy.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SourceFingerprint {
    pub bytes: u64,
    pub mtime_ms: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EngineError {
    InvalidLimits,
    InvalidFingerprint,
    InvalidInput,
    InputLimit,
    SourceSizeMismatch,
    InputChanged,
    Io,
    Cancelled,
    Timeout,
    UnsupportedChannels,
    Decoder(decoder::Error),
    Dsp(DspError),
    Assembly(AssemblyError),
}

impl fmt::Display for EngineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidLimits => "Invalid audio analysis limits",
            Self::InvalidFingerprint => "Invalid source fingerprint",
            Self::InvalidInput => "Analysis requires a nonempty regular audio file",
            Self::InputLimit => "Audio input exceeds the byte limit",
            Self::SourceSizeMismatch => "Audio input does not match the source size",
            Self::InputChanged => "Audio input changed during analysis",
            Self::Io => "Audio input I/O failed",
            Self::Cancelled => "Audio analysis cancelled",
            Self::Timeout => "Audio analysis timed out",
            Self::UnsupportedChannels => "Audio channel count is unsupported",
            Self::Decoder(_) => "Audio decoding failed",
            Self::Dsp(_) => "Audio measurement failed",
            Self::Assembly(_) => "Audio result could not be validated",
        })
    }
}

impl std::error::Error for EngineError {}

impl From<decoder::Error> for EngineError {
    fn from(error: decoder::Error) -> Self {
        match error {
            decoder::Error::InvalidLimits => Self::InvalidLimits,
            decoder::Error::InvalidInput => Self::InvalidInput,
            decoder::Error::InputLimit => Self::InputLimit,
            decoder::Error::InputChanged => Self::InputChanged,
            decoder::Error::Cancelled => Self::Cancelled,
            decoder::Error::Timeout => Self::Timeout,
            other => Self::Decoder(other),
        }
    }
}

fn check(cancel: &AtomicBool, deadline: Instant) -> Result<(), EngineError> {
    if cancel.load(Ordering::Acquire) {
        Err(EngineError::Cancelled)
    } else if Instant::now() >= deadline {
        Err(EngineError::Timeout)
    } else {
        Ok(())
    }
}

fn same_file(a: &Metadata, b: &Metadata) -> bool {
    a.dev() == b.dev()
        && a.ino() == b.ino()
        && a.len() == b.len()
        && a.mtime() == b.mtime()
        && a.mtime_nsec() == b.mtime_nsec()
        && a.ctime() == b.ctime()
        && a.ctime_nsec() == b.ctime_nsec()
}

fn check_unchanged(file: &File, original: &Metadata) -> Result<(), EngineError> {
    let after = file.metadata().map_err(|_| EngineError::Io)?;
    if same_file(original, &after) {
        Ok(())
    } else {
        Err(EngineError::InputChanged)
    }
}

fn diagnostic_tail(log: &str) -> &str {
    let mut start = log
        .len()
        .saturating_sub(crate::assembly::MAX_EBUR128_LOG_BYTES);
    while !log.is_char_boundary(start) {
        start += 1;
    }
    &log[start..]
}

/// Hash, decode, measure and validate the first audio stream without buffering
/// PCM. `source` must have been verified against the original media by the
/// caller; only its byte count can be checked against this opened cache file.
/// The returned analysis is publishable only after the caller re-verifies that
/// original source. Neither hashing nor decoding changes the file's seek offset.
pub fn analyze(
    file: &File,
    tools: &Tools,
    limits: &Limits,
    source: SourceFingerprint,
    cancel: &AtomicBool,
) -> Result<ValidatedAnalysis, EngineError> {
    let mut measured = measure(file, tools, limits, source, cancel, false)?;
    let result =
        assemble_analysis(measured.assembly_input(source)).map_err(EngineError::Assembly)?;
    measured.finish(file, cancel)?;
    Ok(result)
}

/// Like [`analyze`], but produces a `mint-dsp-v3` result from the same single
/// decode pass. `models` is the optional learned tier; when absent or when it
/// fails, the tier-0 result is still published with learned fields omitted.
pub fn analyze_v3(
    file: &File,
    tools: &Tools,
    limits: &Limits,
    source: SourceFingerprint,
    cancel: &AtomicBool,
    models: Option<&dyn ModelTier>,
) -> Result<(ValidatedAnalysis, Option<String>), EngineError> {
    let mut measured = measure(file, tools, limits, source, cancel, true)?;
    let v3 = measured
        .v3
        .take()
        .ok_or(EngineError::Dsp(DspError::InvalidConfig))?;
    let mut model_error = None;
    let model = match models {
        Some(tier) if !v3.excerpts.is_empty() => match tier.infer(&v3.excerpts, cancel) {
            Ok(output) => Some(output),
            Err(error) => {
                check(cancel, measured.deadline)?;
                model_error = Some(error);
                None
            }
        },
        _ => None,
    };
    check(cancel, measured.deadline)?;
    let result = assemble_analysis_v3(V3AssemblyInput {
        base: measured.assembly_input(source),
        measurements: &v3,
        model: model.as_ref(),
    })
    .map_err(EngineError::Assembly)?;
    measured.finish(file, cancel)?;
    Ok((result, model_error))
}

struct Measured {
    descriptors: Option<crate::dsp::TemporalDescriptors>,
    v3: Option<V3Measurements>,
    ebur128_log: String,
    sha256: String,
    measured_at: String,
    original: Metadata,
    deadline: Instant,
}

impl Measured {
    fn assembly_input(&mut self, source: SourceFingerprint) -> AssemblyInput<'_> {
        AssemblyInput {
            descriptors: self
                .descriptors
                .take()
                .expect("descriptors are assembled once"),
            ebur128_log: diagnostic_tail(&self.ebur128_log),
            fingerprint: VerifiedFingerprint {
                sha256: &self.sha256,
                bytes: source.bytes,
                mtime_ms: source.mtime_ms,
            },
            measured_at: &self.measured_at,
            dsp_sample_rate: SAMPLE_RATE,
        }
    }

    fn finish(&self, file: &File, cancel: &AtomicBool) -> Result<(), EngineError> {
        check_unchanged(file, &self.original)?;
        check(cancel, self.deadline)
    }
}

fn measure(
    file: &File,
    tools: &Tools,
    limits: &Limits,
    source: SourceFingerprint,
    cancel: &AtomicBool,
    with_v3: bool,
) -> Result<Measured, EngineError> {
    if limits.max_input_bytes == 0
        || limits.max_pcm_bytes == 0
        || limits.max_probe_bytes == 0
        || limits.max_stderr_bytes == 0
        || limits.max_duration.is_zero()
        || limits.timeout.is_zero()
        || limits.max_duration.as_secs_f64() * f64::from(SAMPLE_RATE) >= usize::MAX as f64
    {
        return Err(EngineError::InvalidLimits);
    }
    let deadline = Instant::now()
        .checked_add(limits.timeout)
        .ok_or(EngineError::InvalidLimits)?;
    check(cancel, deadline)?;
    if !(1..=MAX_SAFE_INTEGER).contains(&source.bytes)
        || !source.mtime_ms.is_finite()
        || source.mtime_ms < 0.0
    {
        return Err(EngineError::InvalidFingerprint);
    }

    let original = file.metadata().map_err(|_| EngineError::InvalidInput)?;
    if !original.is_file() || original.len() == 0 {
        return Err(EngineError::InvalidInput);
    }
    if original.len() > limits.max_input_bytes {
        return Err(EngineError::InputLimit);
    }
    if original.len() != source.bytes {
        return Err(EngineError::SourceSizeMismatch);
    }

    let mut hasher = Sha256::new();
    let mut buffer = [0_u8; HASH_CHUNK_BYTES];
    let mut offset = 0_u64;
    while offset < original.len() {
        check(cancel, deadline)?;
        let wanted = (original.len() - offset).min(HASH_CHUNK_BYTES as u64) as usize;
        match file.read_at(&mut buffer[..wanted], offset) {
            Ok(0) => return Err(EngineError::InputChanged),
            Ok(n) => {
                hasher.update(&buffer[..n]);
                offset += n as u64;
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => return Err(EngineError::Io),
        }
    }
    check(cancel, deadline)?;
    check_unchanged(file, &original)?;
    let sha256 = format!("{:x}", hasher.finalize());

    let mut decoder_limits = limits.clone();
    decoder_limits.timeout = deadline.saturating_duration_since(Instant::now());
    if decoder_limits.timeout.is_zero() {
        return Err(EngineError::Timeout);
    }
    let mut descriptors = None;
    let mut analyzer: Option<v3::Analyzer> = None;
    let mut callback_error = None;
    let decoded = decoder::decode_with_probe(file, tools, &decoder_limits, cancel, |probe, pcm| {
        let result = (|| {
            check(cancel, deadline)?;
            if descriptors.is_none() {
                if probe.channels > MAX_DSP_CHANNELS {
                    return Err(EngineError::UnsupportedChannels);
                }
                descriptors = Some(
                    MultichannelDescriptors::new(
                        probe.channels as usize,
                        probe.duration_seconds,
                        limits.max_duration.as_secs_f64(),
                        SAMPLE_RATE,
                    )
                    .map_err(EngineError::Dsp)?,
                );
                if with_v3 {
                    analyzer = Some(
                        v3::Analyzer::new(
                            probe.channels as usize,
                            probe.duration_seconds,
                            limits.max_duration.as_secs_f64(),
                        )
                        .map_err(EngineError::Dsp)?,
                    );
                }
            }
            descriptors
                .as_mut()
                .ok_or(EngineError::Dsp(DspError::InvalidConfig))?
                .push(pcm)
                .map_err(EngineError::Dsp)?;
            if let Some(analyzer) = analyzer.as_mut() {
                analyzer.push(pcm).map_err(EngineError::Dsp)?;
            }
            check(cancel, deadline)
        })();
        if let Err(error) = result {
            callback_error = Some(error);
            return Err(());
        }
        Ok(())
    });
    let decoded = match decoded {
        Err(decoder::Error::Callback) if callback_error.is_some() => {
            return Err(callback_error.expect("checked above"));
        }
        Err(error) => return Err(error.into()),
        Ok(decoded) => decoded,
    };
    check(cancel, deadline)?;
    let descriptors = descriptors
        .ok_or(EngineError::Dsp(DspError::EmptyOrIncompleteAudio))?
        .finish()
        .map_err(EngineError::Dsp)?;
    check(cancel, deadline)?;
    let v3 = analyzer
        .map(|a| a.finish().map_err(EngineError::Dsp))
        .transpose()?;
    check(cancel, deadline)?;
    Ok(Measured {
        descriptors: Some(descriptors),
        v3,
        ebur128_log: decoded.ebur128_log,
        sha256,
        measured_at: Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true),
        original,
        deadline,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diagnostic_tail_is_bounded_and_utf8_safe() {
        let log = format!(
            "{}🦀{}",
            "a".repeat(10),
            "b".repeat(crate::assembly::MAX_EBUR128_LOG_BYTES - 2)
        );
        let tail = diagnostic_tail(&log);
        assert_eq!(
            tail,
            &"b".repeat(crate::assembly::MAX_EBUR128_LOG_BYTES - 2)
        );
        assert!(tail.len() <= crate::assembly::MAX_EBUR128_LOG_BYTES);
        assert_eq!(diagnostic_tail("Summary: 🦀"), "Summary: 🦀");
    }
}
