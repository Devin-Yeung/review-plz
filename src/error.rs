use std::path::PathBuf;
use thiserror::Error;

/// Domain errors returned by the internal `review-plz` library.
#[derive(Debug, Error)]
pub enum ReviewError {
    #[error("failed to parse review JSON: {source}")]
    InvalidJson {
        #[from]
        source: serde_json::Error,
    },

    #[error("failed to read file `{path}`: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("source file not found: `{file}` (resolved under `{root}`)")]
    FileNotFound { file: String, root: PathBuf },

    #[error("line {line} is out of range for `{file}` (file has {max_line} lines)")]
    LineOutOfRange {
        file: String,
        line: usize,
        max_line: usize,
    },

    #[error("invalid line range {start}..={end} for `{file}`")]
    InvalidLineRange {
        file: String,
        start: usize,
        end: usize,
    },

    #[error("span in `{file}` requires a `line` (1-based)")]
    MissingLine { file: String },

    #[error("invalid column range {start}..{end} on `{file}:{line}`")]
    InvalidColumnRange {
        file: String,
        line: usize,
        start: usize,
        end: usize,
    },

    #[error("target `{target}` not found on `{file}:{line}`")]
    TargetNotFound {
        file: String,
        line: usize,
        target: String,
        nearby_line: Option<usize>,
    },

    #[error(
        "target `{target}` shifted from line {requested_line} to line {matched_line} in `{file}`"
    )]
    TargetShiftedStrict {
        file: String,
        requested_line: usize,
        matched_line: usize,
        target: String,
    },

    #[error(
        "multi-line span `{file}:{start}-{end}` cannot also specify `target` or `col_start`"
    )]
    ConflictingMultilineSpan {
        file: String,
        start: usize,
        end: usize,
    },
}

impl ReviewError {
    /// Returns an actionable `Hint:` string to help an agent or user fix the error.
    pub fn hint(&self) -> Option<String> {
        match self {
            Self::InvalidJson { .. } => Some(
                "run `review-plz schema --example` to inspect the expected JSON structure"
                    .to_string(),
            ),
            Self::Io { .. } => Some("check file permissions and ensure the path is readable".to_string()),
            Self::FileNotFound { file, .. } => Some(format!(
                "verify `{file}` exists relative to `--root` (or pass `--root <dir>`)"
            )),
            Self::LineOutOfRange { file, max_line, .. } => Some(format!(
                "use a 1-based line number between 1 and {max_line} for `{file}`"
            )),
            Self::InvalidLineRange { start, end, .. } => Some(format!(
                "ensure 1 <= line <= end_line (got {start}..={end})"
            )),
            Self::MissingLine { .. } => {
                Some("set `line` to a 1-based line number (e.g. `\"line\": 42`)".to_string())
            }
            Self::InvalidColumnRange { .. } => {
                Some("ensure 1-based `col_start < col_end`, or use `target` substring matching instead".to_string())
            }
            Self::TargetNotFound {
                file,
                target,
                nearby_line,
                ..
            } => match nearby_line {
                Some(found) => Some(format!(
                    "found `{target}` on `{file}:{found}`; update `line` to {found}"
                )),
                None => Some(format!(
                    "check the exact text in `{file}` or omit `target` to highlight the entire line"
                )),
            },
            Self::TargetShiftedStrict {
                file,
                matched_line,
                ..
            } => Some(format!(
                "update `line` to {matched_line} in `{file}`, or omit `--strict` to auto-snap nearby matches"
            )),
            Self::ConflictingMultilineSpan { .. } => Some(
                "omit `target`/`col_start` for a multi-line span, or omit `end_line` for a single-line span"
                    .to_string(),
            ),
        }
    }
}
