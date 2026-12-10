use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use typed_builder::TypedBuilder;

/// Top-level review payload authored by an agent and rendered for human review.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, TypedBuilder)]
pub struct ReviewReport {
    /// Optional report title shown at the top of the rendered output.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[builder(default, setter(strip_option, into))]
    pub title: Option<String>,

    /// Optional high-level summary of the review findings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[builder(default, setter(strip_option, into))]
    pub summary: Option<String>,

    /// Optional call tree mapping control flow and linking nodes to `items` via `ref`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[builder(default, setter(strip_option))]
    pub call_tree: Option<CallNode>,

    /// Ordered list of diagnostic-style review comments.
    pub items: Vec<ReviewItem>,
}

/// Semantic kind of a node in a [`CallNode`] tree (follows `/call-tree` notation).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum CallNodeKind {
    /// A step on the execution path (or a standalone `[label]` branch when `name` is omitted).
    #[default]
    Step,
    /// A terminal outcome (`=> <name>`), such as a return, error, or HTTP response.
    Outcome,
    /// A side effect or hand-off (`~> <name>`), such as persistence, event publish, or async job.
    Effect,
    /// A `[concurrent]` grouping node whose direct children execute concurrently.
    Concurrent,
}

impl CallNodeKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Step => "step",
            Self::Outcome => "outcome",
            Self::Effect => "effect",
            Self::Concurrent => "concurrent",
        }
    }
}

/// A node in an optional report-level call tree linking execution flow to [`ReviewItem`] evidence.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, TypedBuilder)]
pub struct CallNode {
    /// Step, outcome, or effect text (optional for standalone `[label]` or `concurrent` nodes).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[builder(default, setter(strip_option, into))]
    pub name: Option<String>,

    /// Optional `[label]` path context (condition, state, choice, phase, or entry).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[builder(default, setter(strip_option, into))]
    pub label: Option<String>,

    /// Semantic node kind: `step` (default), `outcome` (`=>`), `effect` (`~>`), or `concurrent`.
    #[serde(default)]
    #[builder(default)]
    pub kind: CallNodeKind,

    /// Optional [`ReviewItem::id`] linking this node to its diagnostic evidence card.
    #[serde(rename = "ref", default, skip_serializing_if = "Option::is_none")]
    #[builder(default, setter(strip_option, into))]
    pub item_ref: Option<String>,

    /// Ordered child steps or branches under this node.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[builder(default)]
    pub children: Vec<CallNode>,
}

impl CallNode {
    /// Count total nodes in this subtree (including self).
    pub fn node_count(&self) -> usize {
        1 + self.children.iter().map(Self::node_count).sum::<usize>()
    }
}

/// Severity / category of a review comment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Error,
    Warning,
    Suggestion,
    Question,
    #[default]
    Note,
}

impl Severity {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Error => "error",
            Self::Warning => "warning",
            Self::Suggestion => "suggestion",
            Self::Question => "question",
            Self::Note => "note",
        }
    }
}

/// A single review comment rendered as a Rust-diagnostic-style card.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, TypedBuilder)]
pub struct ReviewItem {
    /// Optional short identifier (e.g. `R1`). Auto-assigned as `R1`, `R2`, ... when omitted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[builder(default, setter(strip_option, into))]
    pub id: Option<String>,

    /// Category of the comment: `error`, `warning`, `suggestion`, `question`, or `note`.
    #[serde(default)]
    #[builder(default)]
    pub severity: Severity,

    /// Concise one-line headline shown in the diagnostic header.
    #[builder(setter(into))]
    pub title: String,

    /// Detailed explanation rendered as `= note:` below the code snippets.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[builder(default, setter(strip_option, into))]
    pub message: Option<String>,

    /// One or more source code locations (may span multiple files) that provide context.
    #[serde(default)]
    #[builder(default)]
    pub spans: Vec<SpanInput>,

    /// Concrete fix or next step rendered as `= help:` below the code snippets.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[builder(default, setter(strip_option, into))]
    pub help: Option<String>,

    /// Optional per-item override for surrounding context lines.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[builder(default, setter(strip_option))]
    pub context_lines: Option<usize>,
}

fn default_primary() -> bool {
    true
}

/// A source code location to highlight and annotate.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, TypedBuilder)]
pub struct SpanInput {
    /// Path to the source file, relative to `--root` (or absolute).
    #[builder(setter(into))]
    pub file: String,

    /// 1-based starting line number.
    pub line: usize,

    /// Optional 1-based inclusive ending line number for multi-line spans.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[builder(default, setter(strip_option))]
    pub end_line: Option<usize>,

    /// Exact substring on `line` to underline. Preferred over manual column numbers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[builder(default, setter(strip_option, into))]
    pub target: Option<String>,

    /// 1-based occurrence index when `target` appears multiple times on `line` (default: 1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[builder(default, setter(strip_option))]
    pub occurrence: Option<usize>,

    /// Optional 1-based character start column (used when `target` is omitted).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[builder(default, setter(strip_option))]
    pub col_start: Option<usize>,

    /// Optional 1-based exclusive character end column (used with `col_start`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[builder(default, setter(strip_option))]
    pub col_end: Option<usize>,

    /// Short inline label displayed alongside the underline.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[builder(default, setter(strip_option, into))]
    pub label: Option<String>,

    /// `true` renders primary emphasis (`^^^`); `false` renders secondary context (`---`).
    #[serde(default = "default_primary")]
    #[builder(default = true)]
    pub primary: bool,
}

/// Structural item/span/call-tree counts derived from a parsed [`ReviewReport`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ReportCounts {
    pub items: usize,
    pub spans: usize,
    pub call_tree_nodes: Option<usize>,
}

impl ReviewReport {
    /// Count items, total spans, and optional call-tree nodes in this report.
    pub fn counts(&self) -> ReportCounts {
        ReportCounts {
            items: self.items.len(),
            spans: self.items.iter().map(|i| i.spans.len()).sum(),
            call_tree_nodes: self.call_tree.as_ref().map(CallNode::node_count),
        }
    }

    /// Returns a minimal, self-documenting example report for `review-plz schema --example`.
    pub fn example() -> Self {
        Self::builder()
            .title("Review: parser boundary checks")
            .summary("Found 1 potential panic and verified its caller context.")
            .call_tree(
                CallNode::builder()
                    .name("api::handle")
                    .children(vec![
                        CallNode::builder()
                            .name("parser::parse_entry")
                            .item_ref("R1")
                            .children(vec![
                                CallNode::builder()
                                    .label("empty tokens")
                                    .kind(CallNodeKind::Outcome)
                                    .name("panic!")
                                    .build(),
                            ])
                            .build(),
                    ])
                    .build(),
            )
            .items(vec![
                ReviewItem::builder()
                    .id("R1")
                    .severity(Severity::Warning)
                    .title("Unchecked unwrap on empty token slice")
                    .message(
                        "Upstream no longer rejects empty slices, so this unwrap can panic at runtime.",
                    )
                    .spans(vec![
                        SpanInput::builder()
                            .file("src/parser.rs")
                            .line(42)
                            .target("tokens.first().unwrap()")
                            .label("panics when `tokens` is empty")
                            .primary(true)
                            .build(),
                        SpanInput::builder()
                            .file("src/api.rs")
                            .line(18)
                            .target("parser::parse_entry(&req.tokens)")
                            .label("caller passes unvalidated `req.tokens`")
                            .primary(false)
                            .build(),
                    ])
                    .help("Replace with `let Some(first) = tokens.first() else { return Ok(None); };`")
                    .build(),
            ])
            .build()
    }
}
