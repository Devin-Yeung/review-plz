pub mod error;
pub mod model;
pub mod render;
pub mod resolve;

pub use error::ReviewError;
pub use model::{ResolveWarning, ReviewItem, ReviewReport, Severity, SpanInput};
pub use render::{OutputFormat, RenderOptions, Renderer, render_report};
pub use resolve::{ResolveOptions, ResolvedReport, Resolver, resolve_report};

/// Parse a JSON string into a [`ReviewReport`].
pub fn parse_report_json(input: &str) -> Result<ReviewReport, ReviewError> {
    serde_json::from_str(input).map_err(ReviewError::from)
}

/// Generate the canonical JSON Schema for [`ReviewReport`].
pub fn report_json_schema() -> String {
    let schema = schemars::schema_for!(ReviewReport);
    serde_json::to_string_pretty(&schema).expect("JSON schema serialization is infallible")
}
