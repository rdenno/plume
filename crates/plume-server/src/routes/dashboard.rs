//! Embedded read-mostly web dashboard.

use axum::http::header;
use axum::response::{Html, IntoResponse};

const INDEX: &str = include_str!("../../assets/dashboard.html");
const ICON: &str = include_str!("../../assets/plume-icon.svg");

pub async fn index() -> Html<&'static str> {
    Html(INDEX)
}

pub async fn icon() -> impl IntoResponse {
    (
        [
            (header::CONTENT_TYPE, "image/svg+xml"),
            (header::CACHE_CONTROL, "public, max-age=86400"),
        ],
        ICON,
    )
}
