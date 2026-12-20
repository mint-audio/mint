//! Calls Mint's own HTTP API in-process, acting as one member, so every
//! permission and validation rule of the web app applies unchanged.

use axum::{
    body::{to_bytes, Body},
    extract::ConnectInfo,
    http::{header, Method, Request},
    Router,
};
use percent_encoding::{utf8_percent_encode, NON_ALPHANUMERIC};
use serde_json::{json, Value};
use std::net::SocketAddr;
use tower::ServiceExt;

const RESPONSE_LIMIT: usize = 16 * 1024 * 1024;

#[derive(Debug)]
pub struct ApiError {
    pub status: u16,
    pub message: String,
}

impl ApiError {
    pub fn local(message: impl Into<String>) -> Self {
        Self { status: 400, message: message.into() }
    }
}

#[derive(Clone)]
pub struct Api {
    router: Router,
    origin: String,
    cookie: String,
}

pub fn segment(value: &str) -> String {
    utf8_percent_encode(value, NON_ALPHANUMERIC).to_string()
}

impl Api {
    pub fn new(router: Router, origin: String, session_token: &str) -> Self {
        Self { router, origin, cookie: format!("mint_session={session_token}") }
    }

    pub async fn get(&self, path: &str, query: &[(&str, Value)]) -> Result<Value, ApiError> {
        self.send(Method::GET, path, query, None).await
    }

    pub async fn post(&self, path: &str, body: Value) -> Result<Value, ApiError> {
        self.send(Method::POST, path, &[], Some(body)).await
    }

    pub async fn send(
        &self,
        method: Method,
        path: &str,
        query: &[(&str, Value)],
        body: Option<Value>,
    ) -> Result<Value, ApiError> {
        let mut uri = path.to_owned();
        let mut pairs = Vec::new();
        for (key, value) in query {
            let text = match value {
                Value::Null => continue,
                Value::String(text) => text.clone(),
                other => other.to_string(),
            };
            pairs.push(format!("{}={}", segment(key), segment(&text)));
        }
        if !pairs.is_empty() {
            uri = format!("{uri}?{}", pairs.join("&"));
        }
        let mut request = Request::builder()
            .method(method.clone())
            .uri(&uri)
            .header(header::COOKIE, &self.cookie)
            .header(header::ORIGIN, &self.origin)
            .header(header::ACCEPT, "application/json");
        let body = match (&method, body) {
            (&Method::GET | &Method::HEAD, _) => Body::empty(),
            // Mint's PUT/DELETE toggles (likes, follows, saves) reject any body.
            (&Method::PUT | &Method::DELETE, None) => Body::empty(),
            (_, body) => {
                request = request.header(header::CONTENT_TYPE, "application/json");
                Body::from(body.unwrap_or_else(|| json!({})).to_string())
            }
        };
        let mut request = request.body(body).map_err(|_| ApiError::local("Invalid request."))?;
        request
            .extensions_mut()
            .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 0))));
        let response = self
            .router
            .clone()
            .oneshot(request)
            .await
            .map_err(|_| ApiError { status: 500, message: "Mint could not handle the request.".into() })?;
        let status = response.status().as_u16();
        let bytes = to_bytes(response.into_body(), RESPONSE_LIMIT)
            .await
            .map_err(|_| ApiError { status: 502, message: "Mint response was too large.".into() })?;
        let parsed: Value = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).into_owned()))
        };
        if (200..300).contains(&status) {
            return Ok(if parsed.is_null() { json!({"ok": true}) } else { parsed });
        }
        let message = parsed
            .get("error")
            .or_else(|| parsed.get("message"))
            .and_then(Value::as_str)
            .map(str::to_owned)
            .unwrap_or_else(|| format!("Request failed with status {status}."));
        Err(ApiError { status, message })
    }
}
