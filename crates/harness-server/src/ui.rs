//! The browser interface, built into the binary. The files are public; everything they show comes
//! from the API, which needs a sign-in.

use axum::http::header;
use axum::response::IntoResponse;
use axum::routing::get;
use axum::Router;

/// The page shows text from models, files, and websites, and it can approve commands. It inserts
/// that text without parsing it as HTML; this makes the browser refuse if it ever slips.
const POLICY: &str = "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self'; \
    connect-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'; \
    require-trusted-types-for 'script'; trusted-types 'none'";

pub fn routes<S: Clone + Send + Sync + 'static>() -> Router<S> {
    let html = include_str!("../ui/index.html");
    let script = include_str!("../ui/app.js");
    let style = include_str!("../ui/style.css");
    let icon = include_str!("../ui/icon.svg");
    Router::new()
        .route("/", get(|| file("text/html; charset=utf-8", html)))
        .route(
            "/app.js",
            get(|| file("text/javascript; charset=utf-8", script)),
        )
        .route("/style.css", get(|| file("text/css; charset=utf-8", style)))
        .route("/icon.svg", get(|| file("image/svg+xml", icon)))
}

async fn file(kind: &'static str, body: &'static str) -> impl IntoResponse {
    let headers = [
        (header::CONTENT_TYPE, kind),
        (header::CONTENT_SECURITY_POLICY, POLICY),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (header::REFERRER_POLICY, "no-referrer"),
        // An upgraded binary must not run with an older page.
        (header::CACHE_CONTROL, "no-cache"),
    ];
    (headers, body)
}
