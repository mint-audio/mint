use crate::host::Public;
use crate::offers::{Answer, Question};
use crate::plugins::Suggested;
use reqwest::blocking::{Body, Client, RequestBuilder, Response};
use serde::{Deserialize, Serialize};
use std::io::Read;
use std::time::Duration;

const JSON_LIMIT: u64 = 1 << 20;
const ERROR_LIMIT: u64 = 64 << 10;
/// What this program speaks. Servers of protocol 2 ask nothing and hand out jobs by polling only.
pub const PROTOCOL: u32 = 3;
pub const RESULT_LIMIT: usize = 1 << 20;

#[derive(Debug, Clone)]
pub struct ApiError {
    pub status: u16,
    pub code: String,
    pub message: String,
}

impl ApiError {
    fn net(message: impl Into<String>) -> Self {
        Self { status: 0, code: "network".into(), message: message.into() }
    }
    pub fn lease_lost(&self) -> bool {
        self.status == 409
    }
    pub fn unauthorized(&self) -> bool {
        self.status == 401
    }
    pub fn disabled(&self) -> bool {
        self.status == 403
    }
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.status == 0 {
            write!(f, "{}", self.message)
        } else {
            write!(f, "server said {} ({}): {}", self.status, self.code, self.message)
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Heartbeat {
    pub version: String,
    pub protocol: u32,
    pub os: String,
    pub arch: String,
    pub hostname: String,
    pub active_jobs: u32,
    pub capabilities: Capabilities,
    pub tools: ToolVersions,
    pub plugins: Vec<Public>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
}

#[derive(Serialize, Clone, Copy)]
pub struct Capabilities {
    pub acquisition: bool,
    pub analysis: bool,
    pub concurrency: u32,
}

#[derive(Serialize, Default, Clone)]
pub struct ToolVersions {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ffmpeg: Option<String>,
}

#[derive(Deserialize, Clone, Copy, Default, Debug)]
pub struct Kinds {
    #[serde(default)]
    pub acquisition: bool,
    #[serde(default)]
    pub analysis: bool,
}

#[derive(Deserialize, Clone, Default, Debug)]
pub struct WorkerInfo {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub kinds: Kinds,
}

#[derive(Deserialize, Clone, Default, Debug)]
#[serde(rename_all = "camelCase")]
pub struct HeartbeatReply {
    #[serde(default)]
    pub worker: WorkerInfo,
    #[serde(default)]
    pub poll_ms: Option<u64>,
    #[serde(default)]
    pub heartbeat_ms: Option<u64>,
    #[serde(default)]
    pub latest_version: Option<String>,
    #[serde(default)]
    pub protocol: u32,
    #[serde(default)]
    pub suggested: Vec<Suggested>,
    /// It sells memberships.
    #[serde(default)]
    pub commercial: bool,
}

#[derive(Deserialize, Clone, Debug)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Job {
    Fetch(FetchJob),
    /// From a server of protocol 2.
    Acquisition(AcquisitionJob),
    Analysis(AnalysisJob),
}

/// A song that this computer offered.
#[derive(Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct FetchJob {
    pub job_id: String,
    pub lease_id: String,
    pub plugin: String,
    pub item: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub artist: String,
    pub max_bytes: u64,
}

#[derive(Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct AcquisitionJob {
    pub job_id: String,
    pub lease_id: String,
    pub video_id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub artist: String,
    pub max_bytes: u64,
}

#[derive(Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct AnalysisJob {
    pub job_id: String,
    pub lease_id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub artist: String,
    pub controls: AnalysisControls,
}

#[derive(Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct AnalysisControls {
    pub max_duration_sec: u64,
    pub timeout_sec: u64,
}

#[derive(Deserialize)]
struct ClaimReply {
    job: Option<Job>,
}

#[derive(Deserialize, Default, Debug)]
#[serde(default)]
pub struct Waited {
    pub questions: Vec<Question>,
    /// There is something to claim now.
    pub job: bool,
}

#[derive(Deserialize, Debug)]
pub struct VersionReply {
    pub version: String,
}

#[derive(Clone)]
pub struct Api {
    http: Client,
    base: String,
    token: String,
}

fn read_limited(response: Response, limit: u64) -> Result<Vec<u8>, ApiError> {
    let mut body = Vec::new();
    response.take(limit + 1).read_to_end(&mut body).map_err(|e| ApiError::net(format!("connection lost: {e}")))?;
    if body.len() as u64 > limit {
        return Err(ApiError::net("server response was unexpectedly large"));
    }
    Ok(body)
}

pub fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 128 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

impl Api {
    pub fn new(server: &str, token: &str) -> Result<Self, String> {
        let http = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(15))
            .user_agent(concat!("mint-worker/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|e| format!("Could not start the HTTP client: {e}"))?;
        Ok(Self { http, base: server.trim_end_matches('/').to_string(), token: token.to_string() })
    }

    fn url(&self, path: &str) -> String {
        format!("{}/api/agent/v1{path}", self.base)
    }

    fn send(&self, request: RequestBuilder) -> Result<Response, ApiError> {
        let response = request.bearer_auth(&self.token).send().map_err(|e| {
            ApiError::net(if e.is_timeout() { "the server took too long to answer".to_string() } else { format!("could not reach the server: {e}") })
        })?;
        if response.status().is_success() {
            return Ok(response);
        }
        let status = response.status().as_u16();
        let body = read_limited(response, ERROR_LIMIT).unwrap_or_default();
        let parsed: serde_json::Value = serde_json::from_slice(&body).unwrap_or_default();
        Err(ApiError {
            status,
            code: parsed["code"].as_str().unwrap_or("error").chars().take(64).collect(),
            message: parsed["error"].as_str().unwrap_or("request failed").chars().take(300).collect(),
        })
    }

    fn json<T: for<'de> Deserialize<'de>>(&self, request: RequestBuilder) -> Result<T, ApiError> {
        let body = read_limited(self.send(request.timeout(Duration::from_secs(30)))?, JSON_LIMIT)?;
        serde_json::from_slice(&body).map_err(|_| ApiError::net("the server sent an unexpected reply"))
    }

    pub fn version(&self) -> Result<VersionReply, ApiError> {
        let response = self
            .http
            .get(self.url("/version"))
            .timeout(Duration::from_secs(15))
            .send()
            .map_err(|e| ApiError::net(format!("could not reach the server: {e}")))?;
        if !response.status().is_success() {
            return Err(ApiError { status: response.status().as_u16(), code: "error".into(), message: "version request failed".into() });
        }
        serde_json::from_slice(&read_limited(response, JSON_LIMIT)?).map_err(|_| ApiError::net("the server sent an unexpected reply"))
    }

    pub fn heartbeat(&self, beat: &Heartbeat) -> Result<HeartbeatReply, ApiError> {
        self.json(self.http.post(self.url("/heartbeat")).json(beat))
    }

    pub fn claim(&self, kinds: &[&str]) -> Result<Option<Job>, ApiError> {
        let reply: ClaimReply = self.json(self.http.post(self.url("/claim")).json(&serde_json::json!({ "kinds": kinds })))?;
        Ok(reply.job)
    }

    /// Waits up to about 25 seconds for a question or a job.
    pub fn wait(&self) -> Result<Waited, ApiError> {
        let request = self.http.post(self.url("/wait")).json(&serde_json::json!({})).timeout(Duration::from_secs(45));
        serde_json::from_slice(&read_limited(self.send(request)?, JSON_LIMIT)?).map_err(|_| ApiError::net("the server sent an unexpected reply"))
    }

    pub fn answer(&self, answer: &Answer) -> Result<(), ApiError> {
        self.send(self.http.post(self.url("/answers")).json(answer).timeout(Duration::from_secs(30))).map(drop)
    }

    pub fn progress(&self, job_id: &str, lease_id: &str, phase: &str, progress: Option<f64>, bytes: u64) -> Result<(), ApiError> {
        let body = serde_json::json!({ "leaseId": lease_id, "phase": phase, "progress": progress, "bytes": bytes });
        self.json::<serde_json::Value>(self.http.post(self.url(&format!("/jobs/{job_id}/progress"))).json(&body)).map(|_| ())
    }

    pub fn upload(&self, job_id: &str, lease_id: &str, meta_b64: &str, body: impl Read + Send + 'static, len: u64) -> Result<(), ApiError> {
        let request = self
            .http
            .put(self.url(&format!("/jobs/{job_id}/audio")))
            .query(&[("leaseId", lease_id)])
            .header("content-type", "application/octet-stream")
            .header("x-mint-meta", meta_b64)
            .timeout(Duration::from_secs(4 * 3600))
            .body(Body::sized(body, len));
        read_limited(self.send(request)?, JSON_LIMIT).map(|_| ())
    }

    pub fn download_audio(&self, job_id: &str, lease_id: &str) -> Result<Response, ApiError> {
        self.send(self.http.get(self.url(&format!("/jobs/{job_id}/audio"))).query(&[("leaseId", lease_id)]).timeout(Duration::from_secs(4 * 3600)))
    }

    pub fn result(&self, job_id: &str, lease_id: &str, duration_ms: u64, engine_version: &str, result: &serde_json::Value) -> Result<(), ApiError> {
        let body = serde_json::json!({ "leaseId": lease_id, "durationMs": duration_ms, "engineVersion": engine_version, "result": result });
        self.json::<serde_json::Value>(self.http.post(self.url(&format!("/jobs/{job_id}/result"))).json(&body)).map(|_| ())
    }

    pub fn fail(&self, job_id: &str, lease_id: &str, error: &str, code: &str, release: bool, retryable: bool) -> Result<(), ApiError> {
        let error: String = error.chars().take(500).collect();
        let body = serde_json::json!({ "leaseId": lease_id, "error": error, "code": code, "release": release, "retryable": retryable });
        self.json::<serde_json::Value>(self.http.post(self.url(&format!("/jobs/{job_id}/fail"))).json(&body)).map(|_| ())
    }
}

pub fn download_client() -> Result<Client, String> {
    Client::builder()
        .redirect(reqwest::redirect::Policy::limited(6))
        .connect_timeout(Duration::from_secs(20))
        .timeout(Duration::from_secs(900))
        .user_agent(concat!("mint-worker/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|e| format!("Could not start the HTTP client: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_claims() {
        let reply: ClaimReply = serde_json::from_str(
            r#"{"job":{"kind":"acquisition","jobId":"j1","leaseId":"l1","leaseExpiresAt":"x","videoId":"dQw4w9WgXcQ","title":"T","artist":"A","album":null,"durationSec":212,"maxBytes":1000}}"#,
        )
        .unwrap();
        assert!(matches!(reply.job, Some(Job::Acquisition(ref j)) if j.video_id == "dQw4w9WgXcQ" && j.max_bytes == 1000));
        let reply: ClaimReply = serde_json::from_str(
            r#"{"job":{"kind":"fetch","jobId":"j1","leaseId":"l1","leaseExpiresAt":"x","plugin":"demo","item":"a/1 ü","title":"T","artist":"A","album":null,"durationSec":212,"maxBytes":1000}}"#,
        )
        .unwrap();
        assert!(matches!(reply.job, Some(Job::Fetch(ref j)) if j.plugin == "demo" && j.item == "a/1 ü"));
        let reply: ClaimReply = serde_json::from_str(
            r#"{"job":{"kind":"analysis","jobId":"t","leaseId":"l","title":"T","artist":"A","controls":{"maxDurationSec":3600,"timeoutSec":300}}}"#,
        )
        .unwrap();
        assert!(matches!(reply.job, Some(Job::Analysis(ref j)) if j.controls.timeout_sec == 300));
        assert!(serde_json::from_str::<ClaimReply>(r#"{"job":null}"#).unwrap().job.is_none());
    }

    #[test]
    fn validates_ids() {
        assert!(valid_id("a1-b_2"));
        assert!(!valid_id("../x"));
        assert!(!valid_id(""));
    }
}
