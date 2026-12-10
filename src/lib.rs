mod error;
mod model;
mod render;
mod resolve;

pub use error::{ResolveWarning, ReviewError};
pub use model::{
    CallNode, CallNodeKind, ReportCounts, ReviewItem, ReviewReport, Severity, SpanInput,
};
pub use render::{OutputFormat, render_report};
pub use resolve::{ResolveOptions, ResolvedReport, resolve_report};

/// Parse a JSON string into a [`ReviewReport`].
pub fn parse_report_json(input: &str) -> Result<ReviewReport, ReviewError> {
    serde_json::from_str(input).map_err(ReviewError::from)
}

/// Generate the canonical JSON Schema for [`ReviewReport`].
pub fn report_json_schema() -> String {
    let schema = schemars::schema_for!(ReviewReport);
    serde_json::to_string_pretty(&schema).expect("JSON schema serialization is infallible")
}

/// Generate a runnable pretty-printed JSON example for [`ReviewReport`].
pub fn report_example_json() -> String {
    serde_json::to_string_pretty(&ReviewReport::example())
        .expect("example report serialization is infallible")
}
