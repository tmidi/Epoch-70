//! The HTTP interface of the API service.

use axum::Router;
use axum::routing::get;

/// Every route of the API.
pub fn router() -> Router {
    Router::new().route("/healthz", get(|| async { "ok" }))
}

#[cfg(test)]
mod tests {
    use axum::body::{Body, to_bytes};
    use axum::http::{Request, StatusCode};
    use tower::ServiceExt;

    use super::router;

    #[tokio::test]
    async fn healthz_returns_ok() -> Result<(), Box<dyn std::error::Error>> {
        let request = Request::get("/healthz").body(Body::empty())?;

        let response = router().oneshot(request).await?;

        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(to_bytes(response.into_body(), 1024).await?, "ok");
        Ok(())
    }
}
