use std::path::PathBuf;

use serde::Serialize;
use thiserror::Error;

use crate::model::CallNodeKind;

const CONFLICTING_MULTILINE_HINT: &str =
    "omit `target`/`col_start`/`col_end`/`occurrence` for a multi-line span, or omit `end_line` for a single-line span";

/// Non-fatal warning emitted during span resolution (e.g., auto-snapped line drift).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ResolveWarning {
    pub file: String,
    pub requested_line: usize,
    pub resolved_line: usize,
    pub message: String,
    pub hint: String,
}

/// Resolution issue that becomes a hard error in `--strict` mode or a [`ResolveWarning`] otherwise.
#[derive(Debug, Clone)]
pub(crate) enum SpanIssue {
    ConflictingMultilineSpan {
        file: String,
        start: usize,
        end: usize,
    },
    TargetShifted {
        file: String,
        requested_line: usize,
        matched_line: usize,
        target: String,
    },
    TargetNotFound {
        file: String,
        line: usize,
        target: String,
    },
}

impl SpanIssue {
    pub(crate) fn into_error(self) -> ReviewError {
        match self {
            Self::ConflictingMultilineSpan { file, start, end } => {
                ReviewError::ConflictingMultilineSpan { file, start, end }
            }
            Self::TargetShifted {
                file,
                requested_line,
                matched_line,
                target,
            } => ReviewError::TargetShiftedStrict {
                file,
                requested_line,
                matched_line,
                target,
            },
            Self::TargetNotFound { file, line, target } => {
                ReviewError::TargetNotFound { file, line, target }
            }
        }
    }

    pub(crate) fn into_warning(self) -> ResolveWarning {
        match self {
            Self::ConflictingMultilineSpan { file, start, end } => ResolveWarning {
                message: format!(
                    "multi-line span `{file}:{start}-{end}` ignores `target`/`col_start`/`col_end`/`occurrence`"
                ),
                hint: CONFLICTING_MULTILINE_HINT.to_string(),
                file,
                requested_line: start,
                resolved_line: start,
            },
            Self::TargetShifted {
                file,
                requested_line,
                matched_line,
                target,
            } => ResolveWarning {
                message: format!(
                    "target `{target}` not found on `{file}:{requested_line}`; snapped to line {matched_line}"
                ),
                hint: format!("update `line` to {matched_line} in `{file}`"),
                file,
                requested_line,
                resolved_line: matched_line,
            },
            Self::TargetNotFound { file, line, target } => ResolveWarning {
                message: format!(
                    "target `{target}` not found near `{file}:{line}`; highlighting full line"
                ),
                hint: format!("verify the exact text on `{file}:{line}` or omit `target`"),
                file,
                requested_line: line,
                resolved_line: line,
            },
        }
    }
}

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

    #[error("invalid target occurrence {occurrence} on `{file}:{line}`")]
    InvalidOccurrence {
        file: String,
        line: usize,
        occurrence: usize,
    },

    #[error("target `{target}` not found on `{file}:{line}`")]
    TargetNotFound {
        file: String,
        line: usize,
        target: String,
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
        "multi-line span `{file}:{start}-{end}` cannot also specify `target`, `col_start`, `col_end`, or `occurrence`"
    )]
    ConflictingMultilineSpan {
        file: String,
        start: usize,
        end: usize,
    },

    #[error("duplicate review item id `{id}`")]
    DuplicateItemId { id: String },

    #[error("call tree node references unknown item id `{item_ref}`")]
    UnknownCallTreeRef {
        item_ref: String,
        available_ids: Vec<String>,
    },

    #[error("invalid call tree node ({}): {reason}", kind.as_str())]
    InvalidCallNode { kind: CallNodeKind, reason: String },
}

impl ReviewError {
    /// Returns an actionable `Hint:` string to help an agent or user fix the error.
    pub fn hint(&self) -> Option<String> {
        match self {
            Self::InvalidJson { .. } => Some(
                "run `review-plz schema --example` to inspect the expected JSON structure"
                    .to_string(),
            ),
            Self::Io { .. } => {
                Some("check file permissions and ensure the path is readable".to_string())
            }
            Self::FileNotFound { file, .. } => Some(format!(
                "verify `{file}` exists relative to `--root` (or pass `--root <dir>`)"
            )),
            Self::LineOutOfRange { file, max_line, .. } => {
                if *max_line == 0 {
                    Some(format!(
                        "`{file}` is empty; remove spans referencing it or add lines to the file"
                    ))
                } else {
                    Some(format!(
                        "use a 1-based line number between 1 and {max_line} for `{file}`"
                    ))
                }
            }
            Self::InvalidLineRange { start, end, .. } => Some(format!(
                "ensure 1 <= line <= end_line (got {start}..={end})"
            )),
            Self::MissingLine { .. } => {
                Some("set `line` to a 1-based line number (e.g. `\"line\": 42`)".to_string())
            }
            Self::InvalidColumnRange { .. } => Some(
                "ensure 1-based `col_start < col_end`, or use `target` substring matching instead"
                    .to_string(),
            ),
            Self::InvalidOccurrence { .. } => Some(
                "set `occurrence` to a 1-based index (>= 1), or omit it to match the first occurrence"
                    .to_string(),
            ),
            Self::TargetNotFound { file, .. } => Some(format!(
                "check the exact text in `{file}` or omit `target` to highlight the entire line"
            )),
            Self::TargetShiftedStrict {
                file, matched_line, ..
            } => Some(format!(
                "update `line` to {matched_line} in `{file}`, or omit `--strict` to auto-snap nearby matches"
            )),
            Self::ConflictingMultilineSpan { .. } => Some(CONFLICTING_MULTILINE_HINT.to_string()),
            Self::DuplicateItemId { id } => Some(format!(
                "assign a unique `id` to each item (or omit `id` to auto-assign); `{id}` is duplicated"
            )),
            Self::UnknownCallTreeRef {
                item_ref,
                available_ids,
            } => {
                if available_ids.is_empty() {
                    Some(format!(
                        "add an item with `\"id\": \"{item_ref}\"` to `items`, or remove `ref` from the call tree node"
                    ))
                } else {
                    Some(format!(
                        "available item ids: {}; update `ref` to match an `items[].id`",
                        available_ids.join(", ")
                    ))
                }
            }
            Self::InvalidCallNode { kind, .. } => match kind {
                CallNodeKind::Outcome | CallNodeKind::Effect => Some(format!(
                    "set a non-empty `name` for `{}` nodes (e.g. `\"name\": \"400 BadRequest\"`)",
                    kind.as_str()
                )),
                CallNodeKind::Concurrent => Some(
                    "omit `label` on `concurrent` nodes; `[concurrent]` is rendered automatically"
                        .to_string(),
                ),
                CallNodeKind::Step => Some(
                    "set a non-empty `name` or `label` on `step` nodes, or use `\"kind\": \"concurrent\"`"
                        .to_string(),
                ),
            },
        }
    }
}
