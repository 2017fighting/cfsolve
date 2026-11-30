//! The OpenAPI document generated from the contract types.

use schemars::SchemaGenerator;
use serde_json::json;

use super::{
    ClearanceRequest, ClearanceResponse, Cookie, ErrorBody, ErrorResponse, FromResponseRequest,
    HealthResponse, IndexResponse, Page, Profile, ReadyResponse, TurnstileRequest,
    TurnstileResponse,
};

/// The contract version. Raised only for incompatible changes; `version` is the build's.
pub const API_VERSION: &str = "1";

/// Generates the OpenAPI 3.1 document of the contract as JSON. Every request and response
/// type is a component schema under its Rust name, which is the name the `<!-- schema: X -->`
/// markers in `docs/api/` use, and each path refers to them.
#[must_use]
pub fn openapi() -> serde_json::Value {
    let mut generator = SchemaGenerator::default();
    let mut schemas = Vec::new();
    for (name, schema) in [
        ("IndexResponse", generator.subschema_for::<IndexResponse>()),
        (
            "HealthResponse",
            generator.subschema_for::<HealthResponse>(),
        ),
        ("ReadyResponse", generator.subschema_for::<ReadyResponse>()),
        (
            "TurnstileRequest",
            generator.subschema_for::<TurnstileRequest>(),
        ),
        (
            "TurnstileResponse",
            generator.subschema_for::<TurnstileResponse>(),
        ),
        (
            "ClearanceRequest",
            generator.subschema_for::<ClearanceRequest>(),
        ),
        (
            "ClearanceResponse",
            generator.subschema_for::<ClearanceResponse>(),
        ),
        (
            "FromResponseRequest",
            generator.subschema_for::<FromResponseRequest>(),
        ),
        ("Cookie", generator.subschema_for::<Cookie>()),
        ("Page", generator.subschema_for::<Page>()),
        ("Profile", generator.subschema_for::<Profile>()),
        ("ErrorResponse", generator.subschema_for::<ErrorResponse>()),
        ("ErrorBody", generator.subschema_for::<ErrorBody>()),
    ] {
        schemas.push((name.to_owned(), schema));
    }
    // The generator collects nested types under their Rust names as it goes; the named
    // ones above are set aside so they are inserted under the documented names.
    let mut components = generator.take_definitions(true);
    for (name, schema) in schemas {
        components.insert(name, schema.to_value());
    }

    let reference = |name: &str| json!({"$ref": format!("#/components/schemas/{name}")});
    let body = |name: &str| {
        json!({
            "required": true,
            "content": {"application/json": {"schema": reference(name)}}
        })
    };
    let error = |description: &str| {
        json!({
            "description": description,
            "content": {"application/json": {"schema": reference("ErrorResponse")}}
        })
    };
    let ok = |name: &str, description: &str| {
        json!({
            "description": description,
            "content": {"application/json": {"schema": reference(name)}}
        })
    };
    json!({
        "openapi": "3.1.0",
        "info": {
            "title": "cfsolve-server",
            "version": API_VERSION,
            "description": "Solves Cloudflare Turnstile widgets and challenge pages without a browser. Stateless: every request carries its own proxy and profile. Errors are `{\"error\": {\"code\", \"message\", \"retryable\", \"details\"}}` with a code from the closed set in `ErrorCode`; retry on `details.retry_with`, never on the status class.",
        },
        "servers": [{"url": "/"}],
        "security": [{"bearerAuth": []}],
        "paths": {
            "/": {
                "get": {
                    "summary": "Version and profile discovery",
                    "responses": {"200": ok("IndexResponse", "The loaded profiles and build versions."),
                                  "401": error("No or wrong bearer token.")}
                }
            },
            "/health": {
                "get": {
                    "summary": "Liveness. Constant body; not authenticated",
                    "security": [],
                    "responses": {"200": ok("HealthResponse", "The process answers.")}
                }
            },
            "/ready": {
                "get": {
                    "summary": "Readiness. Not authenticated",
                    "security": [],
                    "responses": {"200": ok("ReadyResponse", "Profiles loaded."),
                                  "503": ok("ReadyResponse", "No profile loaded; the body says ready=false.")}
                }
            },
            "/turnstile": {
                "post": {
                    "summary": "Solve a Turnstile widget",
                    "description": "Returns the token and the common fields. A challenge page in place of the page fails with `challenge_page_not_cleared`.",
                    "requestBody": body("TurnstileRequest"),
                    "responses": {"200": ok("TurnstileResponse", "The token."),
                                  "default": error("See `code`.")},
                }
            },
            "/clearance": {
                "post": {
                    "summary": "Navigate to the page and clear its challenge page",
                    "description": "GET navigation only. Returns the clearance; the cleared page when `include_response` is true.",
                    "requestBody": body("ClearanceRequest"),
                    "responses": {"200": ok("ClearanceResponse", "The clearance."),
                                  "default": error("See `code`.")}
                }
            },
            "/clearance/from-response": {
                "post": {
                    "summary": "Clear a challenge page the caller fetched",
                    "description": "Submits the clearance form for the caller and returns the site's response with the new clearance. The input page is spent by one call: on any error, fetch a new one.",
                    "requestBody": body("FromResponseRequest"),
                    "responses": {"200": ok("ClearanceResponse", "The clearance and, by default, the cleared page."),
                                  "default": error("See `code`. `retry_with` is `refetch_input` once a solve started.")}
                }
            }
        },
        "components": {
            "securitySchemes": {
                "bearerAuth": {"type": "http", "scheme": "bearer"}
            },
            "schemas": components,
        }
    })
}
