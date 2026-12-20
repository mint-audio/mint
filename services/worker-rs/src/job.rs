use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;

pub struct Ctx {
    pub phase: Mutex<&'static str>,
    pub bytes: AtomicU64,
    pub total: AtomicU64,
    pub cancel: AtomicBool,
    pub lost: AtomicBool,
    pub done: AtomicBool,
}

impl Ctx {
    pub fn new() -> Self {
        Self {
            phase: Mutex::new("downloading"),
            bytes: AtomicU64::new(0),
            total: AtomicU64::new(0),
            cancel: AtomicBool::new(false),
            lost: AtomicBool::new(false),
            done: AtomicBool::new(false),
        }
    }

    pub fn set_phase(&self, phase: &'static str) {
        self.bytes.store(0, Ordering::Relaxed);
        self.total.store(0, Ordering::Relaxed);
        *self.phase.lock().unwrap() = phase;
    }

    pub fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    pub fn progress(&self) -> Option<f64> {
        let total = self.total.load(Ordering::Relaxed);
        (total > 0).then(|| (self.bytes.load(Ordering::Relaxed) as f64 / total as f64).clamp(0.0, 1.0))
    }
}

#[derive(Debug)]
pub enum JobErr {
    Cancelled,
    /// `code` tells a server of protocol 3 what to make of it: `missing`, `later` or `failed`.
    Failed { message: String, retryable: bool, code: &'static str },
}

impl JobErr {
    pub fn retry(message: impl Into<String>) -> Self {
        Self::Failed { message: message.into(), retryable: true, code: "failed" }
    }
    pub fn permanent(message: impl Into<String>) -> Self {
        Self::Failed { message: message.into(), retryable: false, code: "failed" }
    }
    pub fn coded(self, code: &'static str) -> Self {
        match self {
            Self::Failed { message, retryable, .. } => Self::Failed { message, retryable, code },
            other => other,
        }
    }
}

pub fn human_bytes(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 { format!("{bytes} B") } else { format!("{value:.1} {}", UNITS[unit]) }
}
