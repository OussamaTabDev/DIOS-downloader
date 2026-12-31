use super::Shared;
use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Redirect, Response};

pub(super) const COOKIE: &str = "batiie";

pub(super) fn cookie_ok(headers: &HeaderMap, token: &str) -> bool {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|kv| kv.trim().strip_prefix(COOKIE).and_then(|r| r.strip_prefix('=')))
        .any(|v| constant_eq(v.as_bytes(), token.as_bytes()))
}

fn constant_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// Every request goes through here first.
pub(super) async fn guard(State(app): State<Shared>, req: Request, next: Next) -> Response {
    let port = app.port.load(std::sync::atomic::Ordering::Relaxed);
    if std::env::var_os("BATIIE_LOG_REQUESTS").is_some() {
        eprintln!("[ui] {} {}", req.method(), req.uri());
    }
    let h = req.headers();
    // Host: only our own address (a web page that moved its domain to 127.0.0.1 is refused)
    let host_ok = h
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .map(|v| v == format!("127.0.0.1:{port}") || v == format!("localhost:{port}"))
        .unwrap_or(false);
    if !host_ok {
        return (StatusCode::FORBIDDEN, "forbidden").into_response();
    }
    // the first visit of a window brings the secret in its address; it becomes a cookie and
    // the address is shown again without it
    if req.method() == Method::GET {
        if let Some(q) = req.uri().query() {
            let pairs: Vec<(String, String)> = url::form_urlencoded::parse(q.as_bytes()).into_owned().collect();
            if let Some((_, k)) = pairs.iter().find(|(n, _)| n == "k") {
                if constant_eq(k.as_bytes(), app.token.as_bytes()) {
                    let rest: Vec<(String, String)> = pairs.into_iter().filter(|(n, _)| n != "k").collect();
                    let mut target = req.uri().path().to_string();
                    if !rest.is_empty() {
                        target.push('?');
                        target.push_str(&url::form_urlencoded::Serializer::new(String::new()).extend_pairs(rest).finish());
                    }
                    let mut resp = Redirect::to(&target).into_response();
                    resp.headers_mut().insert(
                        header::SET_COOKIE,
                        HeaderValue::from_str(&format!("{COOKIE}={}; Path=/; HttpOnly; SameSite=Strict", app.token)).unwrap(),
                    );
                    return resp;
                }
            }
        }
    }
    if !cookie_ok(h, &app.token) {
        return (StatusCode::UNAUTHORIZED, "open Batiie from its own window").into_response();
    }
    // anything that changes something: same origin, and our own header
    if req.method() != Method::GET && req.method() != Method::HEAD {
        let origin_ok = match h.get(header::ORIGIN).and_then(|v| v.to_str().ok()) {
            None => true,
            Some(o) => o == format!("http://127.0.0.1:{port}") || o == format!("http://localhost:{port}"),
        };
        if !origin_ok || !h.contains_key("x-batiie") {
            return (StatusCode::FORBIDDEN, "forbidden").into_response();
        }
    }
    let mut resp = next.run(req).await;
    // a dialog: a window of its own when the native window layer runs
    if resp.headers().contains_key("x-batiie-dialog") {
        let (parts, body) = resp.into_parts();
        let bytes = axum::body::to_bytes(body, 8 * 1024 * 1024).await.unwrap_or_default();
        let html = String::from_utf8_lossy(&bytes).into_owned();
        if super::windows::dialog_to_window(&app, &html) {
            return StatusCode::NO_CONTENT.into_response();
        }
        resp = Response::from_parts(parts, Body::from(bytes));
    }
    let hm = resp.headers_mut();
    hm.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(
            "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; font-src 'self'; img-src 'self' data:; \
             connect-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'self'; object-src 'none'",
        ),
    );
    hm.insert("x-content-type-options", HeaderValue::from_static("nosniff"));
    hm.insert(header::REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    if !hm.contains_key(header::CACHE_CONTROL) {
        hm.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    }
    resp
}
