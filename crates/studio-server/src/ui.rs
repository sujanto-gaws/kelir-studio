//! The studio's pages: `packages/studio-ui`, built into the binary by the `ui`
//! feature (Studio UI §9). Without it `cargo build` needs no Node, and the
//! server says what is missing.

#[cfg(feature = "ui")]
mod pages {
    use axum::extract::Path;
    use axum::http::{StatusCode, header};
    use axum::response::{IntoResponse, Response};
    use rust_embed::{EmbeddedFile, RustEmbed};

    use crate::api::no_route;

    #[derive(RustEmbed)]
    #[folder = "../../packages/studio-ui/dist"]
    struct Files;

    pub const INCLUDED: bool = true;

    pub async fn index() -> Response {
        match Files::get("index.html") {
            Some(file) => serve("index.html", file),
            None => no_route().await.into_response(),
        }
    }

    /// A file named after its content, so a browser may keep it.
    pub async fn asset(Path(path): Path<String>) -> Response {
        let path = format!("assets/{path}");
        match Files::get(&path) {
            Some(file) => (
                [(header::CACHE_CONTROL, "max-age=31536000, immutable")],
                serve(&path, file),
            )
                .into_response(),
            None => no_route().await.into_response(),
        }
    }

    fn serve(path: &str, file: EmbeddedFile) -> Response {
        let kind = match path.rsplit('.').next() {
            Some("html") => "text/html; charset=utf-8",
            Some("js") => "text/javascript; charset=utf-8",
            Some("css") => "text/css; charset=utf-8",
            Some("wasm") => "application/wasm",
            Some("svg") => "image/svg+xml",
            _ => "application/octet-stream",
        };
        (
            StatusCode::OK,
            [(header::CONTENT_TYPE, kind)],
            file.data.into_owned(),
        )
            .into_response()
    }
}

#[cfg(not(feature = "ui"))]
mod pages {
    use axum::response::{Html, IntoResponse, Response};

    use crate::api::no_route;

    pub const INCLUDED: bool = false;

    const PAGE: &str = "<!doctype html>\n<html lang=\"en\">\n<meta charset=\"utf-8\">\n\
<title>Kelir Studio</title>\n<h1>Kelir Studio</h1>\n\
<p>This build of <code>kelir</code> does not include the studio's pages. \
Only its local API is running.</p>\n</html>\n";

    pub async fn index() -> Html<&'static str> {
        Html(PAGE)
    }

    pub async fn asset() -> Response {
        no_route().await.into_response()
    }
}

pub use pages::{INCLUDED, asset, index};
