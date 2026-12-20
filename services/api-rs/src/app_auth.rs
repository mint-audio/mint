//! Bearer sessions for Mint's native apps, which have no cookie jar.
//!
//! `POST /api/app-auth/login` signs in exactly as the browser does and returns
//! the session token as `ma_<token>` instead of setting a cookie. On every other
//! `/api/` request, [`bearer`] presents that token to the route as the browser
//! session cookie with an allowed Origin, so each route keeps its own session,
//! expiry and account-status checks. Browsers cannot attach `Authorization` to a
//! cross-origin request without a CORS preflight, which this API grants only to
//! the exact origins in `MINT_API_APP_ORIGINS` (see [`cors`]), such as a local
//! Expo web preview of the app.
use super::*;
use axum::http::Method;
use serde_json::json;
use std::sync::OnceLock;

pub(super) const PREFIX: &str = "ma_";

pub(super) async fn login(AxumState(state): AxumState<State>, request: Request) -> Response {
    let Ok(_slot) = state.login_slots.clone().try_acquire_owned() else {
        return browser_auth::fail(
            StatusCode::SERVICE_UNAVAILABLE,
            "Sign-in is unavailable. Try again later.",
        );
    };
    if request.headers().contains_key(header::ORIGIN)
        && !browser_auth::origin_allowed(&state, request.headers(), true)
    {
        return browser_auth::fail(StatusCode::FORBIDDEN, "Origin not allowed.");
    }
    if request.headers().contains_key(header::AUTHORIZATION)
        || request.headers().contains_key(header::COOKIE)
    {
        return browser_auth::fail(StatusCode::BAD_REQUEST, "Sign in without credentials.");
    }
    match browser_auth::authenticate(&state, request).await {
        Ok(signed_in) => browser_auth::reply(
            StatusCode::OK,
            json!({
                "user": signed_in.user,
                "token": format!("{PREFIX}{}", signed_in.token),
                "expiresAt": signed_in.expires.to_rfc3339(),
            }),
        ),
        Err(response) => response,
    }
}

/// Opens the mix studio, which is a web page, inside the app: the app asks for this address with its bearer
/// token, and gets the page with the same session as a cookie that the page's scripts can't read. Only the
/// app can ask, since nothing else can send the token, and it only leads to a page of a plugin: `to`, or Mix, which
/// was the only one once.
pub(super) const STUDIO: &str = "/api/app-auth/studio";
pub(super) async fn studio(
    AxumState(state): AxumState<State>,
    policy: axum::Extension<browser_auth::BrowserAuthPolicy>,
    axum::extract::RawQuery(query): axum::extract::RawQuery,
    headers: HeaderMap,
) -> Response {
    let Some(to) = plugin_page(query.as_deref()) else {
        return browser_auth::fail(StatusCode::BAD_REQUEST, "This page doesn’t open here.");
    };
    if let Err(response) = browser_session(&state, &headers, "Sign in again.").await {
        return response;
    }
    let Ok(Some(token)) = browser_auth::cookie_token(&headers) else {
        return browser_auth::fail(StatusCode::UNAUTHORIZED, "Sign in again.");
    };
    let mut response = StatusCode::SEE_OTHER.into_response();
    let headers = response.headers_mut();
    headers.insert(header::LOCATION, to);
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    let secure = if policy.secure_cookie { "; Secure" } else { "" };
    // Without an end it is gone with the app; the next opening brings a new one.
    if let Ok(value) = HeaderValue::from_str(&format!(
        "mint_session={token}; Path=/; HttpOnly; SameSite=Lax{secure}"
    )) {
        headers.insert(header::SET_COOKIE, value);
    }
    response
}

fn plugin_page(query: Option<&str>) -> Option<HeaderValue> {
    let mut given = url::form_urlencoded::parse(query.unwrap_or_default().as_bytes());
    let Some((_, to)) = given.find(|(name, _)| name == "to") else {
        return Some(HeaderValue::from_static("/app/mix"));
    };
    let plain = |part: &str| {
        !part.is_empty() && !part.starts_with('.') && part.bytes().all(|b| b.is_ascii_alphanumeric() || b"._~-".contains(&b))
    };
    let parts: Vec<&str> = to.strip_prefix("/app/")?.split('/').collect();
    let fits = match parts[0] {
        "mix" => parts.len() <= 2,
        "plugin" => (3..=4).contains(&parts.len()),
        _ => false,
    };
    let fits = fits && to.len() <= 300 && parts.into_iter().all(plain);
    fits.then(|| HeaderValue::from_str(&to).ok()).flatten()
}

/// The session token inside an app bearer credential, if the request carries one.
fn app_token(headers: &HeaderMap) -> Result<Option<String>, ()> {
    let mut values = headers.get_all(header::AUTHORIZATION).iter();
    let Some(value) = values.next() else {
        return Ok(None);
    };
    let Some(token) = value
        .to_str()
        .ok()
        .and_then(|v| v.strip_prefix("Bearer "))
        .and_then(|v| v.strip_prefix(PREFIX))
    else {
        return Ok(None);
    };
    if values.next().is_some()
        || token.is_empty()
        || token.len() > 256
        || !token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err(());
    }
    Ok(Some(token.to_owned()))
}

/// The session an app's request belongs to, for what runs before [`bearer`].
pub(super) fn session_hash(headers: &HeaderMap) -> Option<String> {
    app_token(headers).ok().flatten().map(|token| hash(&token))
}

pub(super) async fn bearer(
    AxumState(state): AxumState<State>,
    mut request: Request,
    next: Next,
) -> Response {
    if !request.uri().path().starts_with("/api/") {
        return next.run(request).await;
    }
    let token = match app_token(request.headers()) {
        Ok(Some(token)) => token,
        Ok(None) => return next.run(request).await,
        Err(()) => return browser_auth::fail(StatusCode::BAD_REQUEST, "Invalid credentials."),
    };
    // The app's own page keeps the cookie of the last opening and sends it along; the token replaces it below.
    let studio = request.uri().path() == STUDIO;
    if !studio && request.headers().contains_key(header::COOKIE) {
        return browser_auth::fail(StatusCode::BAD_REQUEST, "Send one credential.");
    }
    if !browser_auth::origin_allowed(&state, request.headers(), false)
        || request.uri().path().starts_with("/api/admin/")
    {
        return browser_auth::fail(StatusCode::FORBIDDEN, "Request not allowed.");
    }
    if let Some(uri) = without_stamp(request.uri()) {
        *request.uri_mut() = uri;
    }
    let headers = request.headers_mut();
    headers.remove(header::AUTHORIZATION);
    headers.remove(header::ORIGIN);
    let Ok(cookie) = HeaderValue::from_str(&format!("mint_session={token}")) else {
        return browser_auth::fail(StatusCode::BAD_REQUEST, "Invalid credentials.");
    };
    headers.insert(header::COOKIE, cookie);
    if let Some(origin) = state
        .browser_origins
        .first()
        .and_then(|o| HeaderValue::from_str(o).ok())
    {
        headers.insert(header::ORIGIN, origin);
    }
    let mut response = next.run(request).await;
    // The app keeps its token; a cookie a route sets or clears is the browser's.
    if !studio {
        response.headers_mut().remove(header::SET_COOKIE);
    }
    response
}

/// React Native gets around its cache by adding `_=<time>` to the address, which routes that take no
/// query would refuse.
fn without_stamp(uri: &axum::http::Uri) -> Option<axum::http::Uri> {
    let query = uri.query()?;
    let stamp = |part: &&str| {
        part.strip_prefix("_=")
            .is_some_and(|time| !time.is_empty() && time.bytes().all(|byte| byte.is_ascii_digit()))
    };
    if !query.split('&').any(|part| stamp(&part)) {
        return None;
    }
    let kept: Vec<&str> = query.split('&').filter(|part| !stamp(part)).collect();
    let path = if kept.is_empty() {
        uri.path().to_owned()
    } else {
        format!("{}?{}", uri.path(), kept.join("&"))
    };
    let mut parts = uri.clone().into_parts();
    parts.path_and_query = Some(path.parse().ok()?);
    axum::http::Uri::from_parts(parts).ok()
}

/// Exact origins allowed to call the API cross-origin as an app: comma-separated
/// `MINT_API_APP_ORIGINS`, empty by default.
fn app_origins() -> &'static [String] {
    static ORIGINS: OnceLock<Vec<String>> = OnceLock::new();
    ORIGINS
        .get_or_init(|| parse_origins(&std::env::var("MINT_API_APP_ORIGINS").unwrap_or_default()))
}

fn parse_origins(value: &str) -> Vec<String> {
    value
        .split(',')
        .filter_map(|v| url::Url::parse(v.trim()).ok())
        .filter(|v| matches!(v.scheme(), "http" | "https") && v.host_str().is_some())
        .map(|v| v.origin().ascii_serialization())
        .collect()
}

/// The request's single Origin when it is one of `allowed`.
fn listed_origin(headers: &HeaderMap, allowed: &[String]) -> Option<HeaderValue> {
    let mut values = headers.get_all(header::ORIGIN).iter();
    let origin = values.next()?;
    (values.next().is_none() && allowed.iter().any(|o| o.as_bytes() == origin.as_bytes()))
        .then(|| origin.clone())
}

/// CORS for app clients served from a listed origin. Preflights are answered;
/// otherwise only app sign-in and `ma_` bearer requests without cookies are
/// let through, with the Origin dropped so they are checked exactly as a native
/// app's. Credentials are never allowed, so a cookie session cannot be used.
pub(super) async fn cors(mut request: Request, next: Next) -> Response {
    match cors_with(app_origins(), &mut request) {
        Cors::Pass => next.run(request).await,
        Cors::App(origin) => {
            let mut response = next.run(request).await;
            allow(response.headers_mut(), origin);
            response
        }
        Cors::Preflight(origin) => {
            let mut response = StatusCode::NO_CONTENT.into_response();
            let headers = response.headers_mut();
            allow(headers, origin);
            headers.insert(
                header::ACCESS_CONTROL_ALLOW_METHODS,
                HeaderValue::from_static("GET, POST, PUT, PATCH, DELETE"),
            );
            headers.insert(
                header::ACCESS_CONTROL_ALLOW_HEADERS,
                HeaderValue::from_static("authorization, content-type, range"),
            );
            headers.insert(
                header::ACCESS_CONTROL_MAX_AGE,
                HeaderValue::from_static("600"),
            );
            response
        }
    }
}

#[derive(Debug)]
enum Cors {
    Pass,
    App(HeaderValue),
    Preflight(HeaderValue),
}

fn allow(headers: &mut HeaderMap, origin: HeaderValue) {
    headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, origin);
    headers.insert(header::VARY, HeaderValue::from_static("Origin"));
    headers.insert(
        header::ACCESS_CONTROL_EXPOSE_HEADERS,
        HeaderValue::from_static("content-range, content-length"),
    );
}

fn cors_with(allowed: &[String], request: &mut Request) -> Cors {
    let path = request.uri().path();
    if !path.starts_with("/api/") || path.starts_with("/api/admin/") {
        return Cors::Pass;
    }
    let Some(origin) = listed_origin(request.headers(), allowed) else {
        return Cors::Pass;
    };
    if request.method() == Method::OPTIONS
        && request
            .headers()
            .contains_key(header::ACCESS_CONTROL_REQUEST_METHOD)
    {
        return Cors::Preflight(origin);
    }
    let headers = request.headers();
    let app = !headers.contains_key(header::COOKIE)
        && (path == "/api/app-auth/login" || matches!(app_token(headers), Ok(Some(_))));
    if !app {
        return Cors::Pass;
    }
    // The bearer token is the credential; the browser's cross-site markers would
    // make routes that guard cookie sessions refuse what a native app may do.
    let headers = request.headers_mut();
    headers.remove(header::ORIGIN);
    headers.remove("sec-fetch-site");
    Cors::App(origin)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;

    fn request(method: Method, path: &str, pairs: &[(header::HeaderName, &str)]) -> Request {
        let mut request = Request::builder()
            .method(method)
            .uri(path)
            .body(Body::empty())
            .unwrap();
        for (name, value) in pairs {
            request
                .headers_mut()
                .append(name.clone(), HeaderValue::from_str(value).unwrap());
        }
        request
    }

    #[test]
    fn the_app_s_page_only_leads_to_pages_of_plugins() {
        let to = |query: Option<&str>| plugin_page(query).map(|to| to.to_str().unwrap().to_owned());
        assert_eq!(to(None).as_deref(), Some("/app/mix"), "what an app from before asks");
        for good in ["/app/mix", "/app/mix/1", "/app/plugin/karaoke/page", "/app/plugin/a/b/c-1"] {
            assert_eq!(to(Some(&format!("to={good}"))).as_deref(), Some(good));
        }
        for bad in ["/app/admin", "/app", "/app/mixed", "/app/mix/", "/app/mix/1/2", "/app/mix/../admin", "/app/plugin", "/app/plugin/a", "//evil.test", "https://evil.test/app/mix", "/app/mix/%250d", "/app/mix/a%0d%0ab", "/app/mix/1%3Fx"] {
            assert_eq!(to(Some(&format!("to={bad}"))), None, "{bad}");
        }
    }

    #[test]
    fn a_time_the_phone_adds_is_not_a_query() {
        let cleaned = |path: &str| without_stamp(&path.parse().unwrap()).map(|uri| uri.to_string());
        assert_eq!(cleaned("/api/a/b?_=1797405372009").as_deref(), Some("/api/a/b"));
        assert_eq!(cleaned("/api/a?q=x&_=17&limit=2").as_deref(), Some("/api/a?q=x&limit=2"));
        assert_eq!(cleaned("/api/a?q=x"), None);
        assert_eq!(cleaned("/api/a?_=text"), None);
    }

    #[test]
    fn cors_is_granted_only_to_listed_app_requests() {
        let allowed = parse_origins(" http://localhost:8081/x, ftp://nope, https://app.example ");
        assert_eq!(allowed, ["http://localhost:8081", "https://app.example"]);
        let origin = (header::ORIGIN, "http://localhost:8081");
        let preflight = (header::ACCESS_CONTROL_REQUEST_METHOD, "POST");
        let bearer = (header::AUTHORIZATION, "Bearer ma_abc");
        let cookie = (header::COOKIE, "mint_session=abc");

        let mut r = request(
            Method::OPTIONS,
            "/api/app-auth/login",
            &[origin.clone(), preflight.clone()],
        );
        assert!(matches!(cors_with(&allowed, &mut r), Cors::Preflight(_)));
        let mut r = request(
            Method::OPTIONS,
            "/api/admin/users",
            &[origin.clone(), preflight.clone()],
        );
        assert!(matches!(cors_with(&allowed, &mut r), Cors::Pass));
        let mut r = request(
            Method::OPTIONS,
            "/api/x",
            &[(header::ORIGIN, "http://evil.example"), preflight],
        );
        assert!(matches!(cors_with(&allowed, &mut r), Cors::Pass));

        let mut r = request(Method::POST, "/api/app-auth/login", std::slice::from_ref(&origin));
        assert!(matches!(cors_with(&allowed, &mut r), Cors::App(_)));
        assert!(!r.headers().contains_key(header::ORIGIN));
        let mut r = request(
            Method::GET,
            "/api/music/likes",
            &[origin.clone(), bearer.clone()],
        );
        assert!(matches!(cors_with(&allowed, &mut r), Cors::App(_)));

        for pairs in [vec![origin.clone(), bearer, cookie], vec![origin.clone()]] {
            let mut r = request(Method::POST, "/api/music/likes", &pairs);
            assert!(matches!(cors_with(&allowed, &mut r), Cors::Pass));
            assert!(r.headers().contains_key(header::ORIGIN));
        }
    }

    fn headers(values: &[&str]) -> HeaderMap {
        let mut map = HeaderMap::new();
        for value in values {
            map.append(header::AUTHORIZATION, HeaderValue::from_str(value).unwrap());
        }
        map
    }

    #[test]
    fn only_app_bearer_tokens_are_taken() {
        assert_eq!(app_token(&headers(&[])), Ok(None));
        assert_eq!(app_token(&headers(&["Bearer mw_worker"])), Ok(None));
        assert_eq!(app_token(&headers(&["Basic abc"])), Ok(None));
        assert_eq!(
            app_token(&headers(&["Bearer ma_abc-_9"])),
            Ok(Some("abc-_9".into()))
        );
        assert_eq!(app_token(&headers(&["Bearer ma_"])), Err(()));
        assert_eq!(app_token(&headers(&["Bearer ma_a;b"])), Err(()));
        assert_eq!(
            app_token(&headers(&["Bearer ma_a", "Bearer ma_b"])),
            Err(())
        );
    }
}
