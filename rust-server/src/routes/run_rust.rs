use std::sync::Arc;

use axum::routing::{get, post};
use utoipa_axum::router::OpenApiRouter;

use crate::{
    controllers::execution_capabilities::api_get_execution_capabilities,
    http::{verify_cpp_request, verify_go_request, verify_request, verify_zig_request},
    models::state::AppState,
};

pub async fn run_rust_routes() -> OpenApiRouter<Arc<AppState>> {
    OpenApiRouter::new()
        .route("/capabilities", get(api_get_execution_capabilities))
        .route(
            "/run",
            post(verify_request).route_layer(crate::execution_limit!("run-rust")),
        )
        .route(
            "/run/go",
            post(verify_go_request).route_layer(crate::execution_limit!("run-go")),
        )
        .route(
            "/run/cpp",
            post(verify_cpp_request).route_layer(crate::execution_limit!("run-cpp")),
        )
        .route(
            "/run/zig",
            post(verify_zig_request).route_layer(crate::execution_limit!("run-zig")),
        )
}
