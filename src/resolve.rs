use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use typed_builder::TypedBuilder;
use unicode_width::UnicodeWidthChar;

use crate::error::{ResolveWarning, ReviewError, SpanIssue};
use crate::model::{
    CallNode, CallNodeKind, ReviewItem, ReviewReport, Severity, SpanInput,
};

/// Configuration for loading source files and resolving review spans.
#[derive(Debug, Clone, TypedBuilder)]
pub struct ResolveOptions {
    /// Root directory used to resolve relative file paths in spans.
    #[builder(setter(into))]
    pub root: PathBuf,

    /// Default number of surrounding context lines above and below each span.
    #[builder(default = 2)]
    pub context_lines: usize,

    /// Search radius (+/- lines) when a `target` misses on the requested line.
    #[builder(default = 3)]
    pub fuzzy_line_window: usize,

    /// Treat drifted, missing, or conflicting spans as hard errors instead of warnings.
    #[builder(default = false)]
    pub strict: bool,

    /// Visual tab stop width used when computing column alignment.
    #[builder(default = 4)]
    pub tab_width: usize,
}

/// Validated, pre-windowed report ready for rendering.
#[derive(Debug, Clone)]
pub struct ResolvedReport {
    pub(crate) title: Option<String>,
    pub(crate) summary: Option<String>,
    pub(crate) call_tree: Option<ResolvedCallNode>,
    pub(crate) items: Vec<ResolvedItem>,
    pub(crate) warnings: Vec<ResolveWarning>,
}

impl ResolvedReport {
    /// Non-fatal warnings recorded during resolution (e.g., auto-snapped line drift).
    pub fn warnings(&self) -> &[ResolveWarning] {
        &self.warnings
    }

    /// Consume the report and return its recorded warnings.
    pub fn into_warnings(self) -> Vec<ResolveWarning> {
        self.warnings
    }
}

/// Validated call-tree node body with invariants enforced by type.
#[derive(Debug, Clone)]
pub(crate) enum ResolvedCallNodeBody {
    Step {
        label: Option<String>,
        name: String,
    },
    Branch {
        label: String,
    },
    Outcome {
        label: Option<String>,
        name: String,
    },
    Effect {
        label: Option<String>,
        name: String,
    },
    Concurrent {
        name: Option<String>,
    },
}

/// Resolved call-tree node with validated body and reference metadata.
#[derive(Debug, Clone)]
pub(crate) struct ResolvedCallNode {
    pub(crate) body: ResolvedCallNodeBody,
    pub(crate) item_ref: Option<CallNodeRef>,
    pub(crate) children: Vec<ResolvedCallNode>,
}

/// Resolved link from a call-tree node to its diagnostic item.
#[derive(Debug, Clone)]
pub(crate) struct CallNodeRef {
    pub(crate) id: String,
    pub(crate) severity: Severity,
}

/// Relationship between a [`ResolvedItem`] and the enclosing call tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum CallSite {
    Entry,
    Caller {
        name: String,
        item_ref: Option<String>,
    },
}

#[derive(Debug, Clone)]
pub(crate) struct ResolvedItem {
    pub(crate) id: String,
    pub(crate) severity: Severity,
    pub(crate) title: String,
    pub(crate) message: Option<String>,
    pub(crate) help: Option<String>,
    pub(crate) call_sites: Vec<CallSite>,
    pub(crate) files: Vec<ResolvedFileBlock>,
    pub(crate) max_visible_line: usize,
}

#[derive(Debug, Clone)]
pub(crate) struct ResolvedFileBlock {
    pub(crate) header_location: String,
    pub(crate) has_multiline: bool,
    pub(crate) hunks: Vec<ResolvedHunk>,
}

#[derive(Debug, Clone)]
pub(crate) struct ResolvedHunk {
    pub(crate) start_line: usize,
    pub(crate) lines: Vec<String>,
    pub(crate) spans: Vec<ResolvedSpan>,
}

impl ResolvedHunk {
    pub(crate) fn end_line(&self) -> usize {
        self.start_line + self.lines.len().saturating_sub(1)
    }
}

#[derive(Debug, Clone)]
pub(crate) enum SpanGeometry {
    Inline {
        line: usize,
        /// Visual starting column (0-based, after tab expansion & unicode width).
        display_col: usize,
        /// Visual underline width (>= 1).
        display_width: usize,
    },
    Multiline {
        start_line: usize,
        end_line: usize,
    },
}

impl SpanGeometry {
    fn start_line(&self) -> usize {
        match *self {
            Self::Inline { line, .. } => line,
            Self::Multiline { start_line, .. } => start_line,
        }
    }

    fn end_line(&self) -> usize {
        match *self {
            Self::Inline { line, .. } => line,
            Self::Multiline { end_line, .. } => end_line,
        }
    }

    fn sort_key(&self) -> (usize, usize, usize) {
        match *self {
            Self::Inline {
                line, display_col, ..
            } => (line, line, display_col),
            Self::Multiline {
                start_line,
                end_line,
            } => (start_line, end_line, 0),
        }
    }

    fn is_multiline(&self) -> bool {
        matches!(self, Self::Multiline { .. })
    }
}

#[derive(Debug, Clone)]
pub(crate) struct ResolvedSpan {
    pub(crate) geometry: SpanGeometry,
    pub(crate) label: Option<String>,
    pub(crate) primary: bool,
}

#[derive(Debug, Clone)]
struct SourceFile {
    raw_lines: Vec<String>,
    expanded_lines: Vec<String>,
}

impl SourceFile {
    fn load(path: &Path, tab_width: usize) -> Result<Self, std::io::Error> {
        let content = fs::read_to_string(path)?;
        let raw_lines: Vec<String> = content
            .lines()
            .map(|l| l.strip_suffix('\r').unwrap_or(l).to_string())
            .collect();
        let expanded_lines = raw_lines
            .iter()
            .map(|l| expand_tabs(l, tab_width))
            .collect();
        Ok(Self {
            raw_lines,
            expanded_lines,
        })
    }

    fn find_nearby(
        &self,
        requested_line: usize,
        target: &str,
        occurrence: usize,
        window: usize,
    ) -> Option<(usize, usize, usize)> {
        let max_line = self.raw_lines.len();
        for delta in 1..=window {
            if let Some(prev) = requested_line.checked_sub(delta)
                && prev >= 1
                && let Some((start, end)) =
                    find_nth_occurrence(&self.raw_lines[prev - 1], target, occurrence)
            {
                return Some((prev, start, end));
            }
            let next = requested_line + delta;
            if next <= max_line
                && let Some((start, end)) =
                    find_nth_occurrence(&self.raw_lines[next - 1], target, occurrence)
            {
                return Some((next, start, end));
            }
        }
        None
    }
}

struct ItemMeta {
    id: String,
    severity: Severity,
    call_sites: Vec<CallSite>,
}

/// Stateful resolver that validates structure first, then loads source files and slices hunks.
struct Resolver<'a> {
    options: &'a ResolveOptions,
    file_cache: HashMap<String, SourceFile>,
    warnings: Vec<ResolveWarning>,
}

impl<'a> Resolver<'a> {
    fn new(options: &'a ResolveOptions) -> Self {
        Self {
            options,
            file_cache: HashMap::new(),
            warnings: Vec::new(),
        }
    }

    fn resolve(mut self, report: &ReviewReport) -> Result<ResolvedReport, ReviewError> {
        // Phase 1 (pure): assign item IDs, reject duplicates, and validate call tree before disk I/O.
        let mut metas = Vec::with_capacity(report.items.len());
        let mut seen_ids = HashSet::with_capacity(report.items.len());
        let mut item_index = HashMap::with_capacity(report.items.len());
        let mut available_ids = Vec::with_capacity(report.items.len());

        for (idx, item) in report.items.iter().enumerate() {
            let id = item
                .id
                .clone()
                .unwrap_or_else(|| format!("R{}", idx + 1));
            if !seen_ids.insert(id.clone()) {
                return Err(ReviewError::DuplicateItemId { id });
            }
            item_index.insert(id.clone(), idx);
            available_ids.push(id.clone());
            metas.push(ItemMeta {
                id,
                severity: item.severity,
                call_sites: Vec::new(),
            });
        }

        let call_tree = match &report.call_tree {
            Some(tree) => {
                Some(CallTreeResolver::new(&mut metas, &item_index, &available_ids).resolve(tree)?)
            }
            None => None,
        };

        // Phase 2 (I/O): load referenced source files, resolve spans, and slice visible hunks.
        let mut resolved_items = Vec::with_capacity(report.items.len());
        for (item, meta) in report.items.iter().zip(metas) {
            resolved_items.push(self.resolve_item(item, meta)?);
        }

        Ok(ResolvedReport {
            title: report.title.clone(),
            summary: report.summary.clone(),
            call_tree,
            items: resolved_items,
            warnings: self.warnings,
        })
    }

    fn resolve_item(
        &mut self,
        item: &ReviewItem,
        meta: ItemMeta,
    ) -> Result<ResolvedItem, ReviewError> {
        let context_lines = item.context_lines.unwrap_or(self.options.context_lines);

        let mut file_order: Vec<String> = Vec::new();
        let mut spans_by_file: HashMap<String, Vec<ResolvedSpan>> = HashMap::new();

        for span in &item.spans {
            self.ensure_file_loaded(&span.file)?;
            let resolved_span = self.resolve_span(span)?;

            if !spans_by_file.contains_key(&span.file) {
                file_order.push(span.file.clone());
            }
            spans_by_file
                .entry(span.file.clone())
                .or_default()
                .push(resolved_span);
        }

        let mut files = Vec::with_capacity(file_order.len());
        let mut max_visible_line = 1usize;

        for file in file_order {
            let mut spans = spans_by_file.remove(&file).unwrap_or_default();
            spans.sort_by_key(|s| s.geometry.sort_key());
            let source = self
                .file_cache
                .get(&file)
                .expect("file was cached during span resolution");
            let block = build_file_block(&file, &source.expanded_lines, spans, context_lines);
            if let Some(last_hunk) = block.hunks.last() {
                max_visible_line = max_visible_line.max(last_hunk.end_line());
            }
            files.push(block);
        }

        Ok(ResolvedItem {
            id: meta.id,
            severity: meta.severity,
            title: item.title.clone(),
            message: item.message.clone(),
            help: item.help.clone(),
            call_sites: meta.call_sites,
            files,
            max_visible_line,
        })
    }

    fn ensure_file_loaded(&mut self, file: &str) -> Result<(), ReviewError> {
        if self.file_cache.contains_key(file) {
            return Ok(());
        }
        let full_path = self.resolve_file_path(file);
        let loaded = SourceFile::load(&full_path, self.options.tab_width).map_err(|source| {
            if source.kind() == ErrorKind::NotFound {
                ReviewError::FileNotFound {
                    file: file.to_string(),
                    root: self.options.root.clone(),
                }
            } else {
                ReviewError::Io {
                    path: full_path,
                    source,
                }
            }
        })?;
        self.file_cache.insert(file.to_string(), loaded);
        Ok(())
    }

    fn resolve_file_path(&self, file: &str) -> PathBuf {
        let candidate = Path::new(file);
        if candidate.is_absolute() {
            candidate.to_path_buf()
        } else {
            self.options.root.join(candidate)
        }
    }

    fn report_issue(&mut self, issue: SpanIssue) -> Result<(), ReviewError> {
        if self.options.strict {
            return Err(issue.into_error());
        }
        self.warnings.push(issue.into_warning());
        Ok(())
    }

    fn resolve_span(&mut self, span: &SpanInput) -> Result<ResolvedSpan, ReviewError> {
        let source = self
            .file_cache
            .get(&span.file)
            .expect("file must be loaded before resolving spans");
        let max_line = source.raw_lines.len();

        if span.line == 0 {
            return Err(ReviewError::MissingLine {
                file: span.file.clone(),
            });
        }
        if span.line > max_line {
            return Err(ReviewError::LineOutOfRange {
                file: span.file.clone(),
                line: span.line,
                max_line,
            });
        }

        let end_line = span.end_line.unwrap_or(span.line);
        if end_line < span.line {
            return Err(ReviewError::InvalidLineRange {
                file: span.file.clone(),
                start: span.line,
                end: end_line,
            });
        }
        if end_line > max_line {
            return Err(ReviewError::LineOutOfRange {
                file: span.file.clone(),
                line: end_line,
                max_line,
            });
        }

        if end_line > span.line {
            return self.resolve_multiline_span(span, end_line);
        }

        if let Some(target) = span.target.clone() {
            return self.resolve_target_span(span, &target);
        }

        if let Some(col_start) = span.col_start {
            return self.resolve_column_span(span, col_start);
        }

        let raw_line = &source.raw_lines[span.line - 1];
        let (display_col, display_width) = whole_code_span(raw_line, self.options.tab_width);
        Ok(ResolvedSpan {
            geometry: SpanGeometry::Inline {
                line: span.line,
                display_col,
                display_width,
            },
            label: span.label.clone(),
            primary: span.primary,
        })
    }

    fn resolve_multiline_span(
        &mut self,
        span: &SpanInput,
        end_line: usize,
    ) -> Result<ResolvedSpan, ReviewError> {
        if span.target.is_some()
            || span.col_start.is_some()
            || span.col_end.is_some()
            || span.occurrence.is_some()
        {
            self.report_issue(SpanIssue::ConflictingMultilineSpan {
                file: span.file.clone(),
                start: span.line,
                end: end_line,
            })?;
        }

        Ok(ResolvedSpan {
            geometry: SpanGeometry::Multiline {
                start_line: span.line,
                end_line,
            },
            label: span.label.clone(),
            primary: span.primary,
        })
    }

    fn resolve_target_span(
        &mut self,
        span: &SpanInput,
        target: &str,
    ) -> Result<ResolvedSpan, ReviewError> {
        let occurrence = match span.occurrence {
            Some(0) => {
                return Err(ReviewError::InvalidOccurrence {
                    file: span.file.clone(),
                    line: span.line,
                    occurrence: 0,
                });
            }
            Some(n) => n,
            None => 1,
        };

        let source = &self.file_cache[&span.file];
        let raw_line = &source.raw_lines[span.line - 1];

        if let Some((byte_start, byte_end)) = find_nth_occurrence(raw_line, target, occurrence) {
            let (display_col, display_width) =
                byte_range_to_display_span(raw_line, byte_start, byte_end, self.options.tab_width);
            return Ok(ResolvedSpan {
                geometry: SpanGeometry::Inline {
                    line: span.line,
                    display_col,
                    display_width,
                },
                label: span.label.clone(),
                primary: span.primary,
            });
        }

        if let Some((matched_line, byte_start, byte_end)) =
            source.find_nearby(span.line, target, occurrence, self.options.fuzzy_line_window)
        {
            let matched_raw = &source.raw_lines[matched_line - 1];
            let (display_col, display_width) = byte_range_to_display_span(
                matched_raw,
                byte_start,
                byte_end,
                self.options.tab_width,
            );
            self.report_issue(SpanIssue::TargetShifted {
                file: span.file.clone(),
                requested_line: span.line,
                matched_line,
                target: target.to_string(),
            })?;
            return Ok(ResolvedSpan {
                geometry: SpanGeometry::Inline {
                    line: matched_line,
                    display_col,
                    display_width,
                },
                label: span.label.clone(),
                primary: span.primary,
            });
        }

        let (display_col, display_width) = whole_code_span(raw_line, self.options.tab_width);
        self.report_issue(SpanIssue::TargetNotFound {
            file: span.file.clone(),
            line: span.line,
            target: target.to_string(),
        })?;
        Ok(ResolvedSpan {
            geometry: SpanGeometry::Inline {
                line: span.line,
                display_col,
                display_width,
            },
            label: span.label.clone(),
            primary: span.primary,
        })
    }

    fn resolve_column_span(
        &self,
        span: &SpanInput,
        col_start: usize,
    ) -> Result<ResolvedSpan, ReviewError> {
        let raw_line = &self.file_cache[&span.file].raw_lines[span.line - 1];
        let char_count = raw_line.chars().count();
        let col_end = span.col_end.unwrap_or(char_count + 1);
        if col_start == 0 || col_start >= col_end {
            return Err(ReviewError::InvalidColumnRange {
                file: span.file.clone(),
                line: span.line,
                start: col_start,
                end: col_end,
            });
        }
        let byte_start = char_index_to_byte(raw_line, col_start - 1);
        let byte_end = char_index_to_byte(raw_line, (col_end - 1).min(char_count));
        let (display_col, display_width) =
            byte_range_to_display_span(raw_line, byte_start, byte_end, self.options.tab_width);
        Ok(ResolvedSpan {
            geometry: SpanGeometry::Inline {
                line: span.line,
                display_col,
                display_width,
            },
            label: span.label.clone(),
            primary: span.primary,
        })
    }
}

/// Resolve and validate a [`ReviewReport`] against real source files on disk.
pub fn resolve_report(
    report: &ReviewReport,
    options: &ResolveOptions,
) -> Result<ResolvedReport, ReviewError> {
    Resolver::new(options).resolve(report)
}

#[derive(Debug, Clone)]
struct CallerContext {
    name: String,
    item_ref: Option<String>,
}

/// Validates a [`CallNode`] tree against item metadata and records caller breadcrumbs.
struct CallTreeResolver<'a> {
    metas: &'a mut [ItemMeta],
    item_index: &'a HashMap<String, usize>,
    available_ids: &'a [String],
}

impl<'a> CallTreeResolver<'a> {
    fn new(
        metas: &'a mut [ItemMeta],
        item_index: &'a HashMap<String, usize>,
        available_ids: &'a [String],
    ) -> Self {
        Self {
            metas,
            item_index,
            available_ids,
        }
    }

    fn resolve(mut self, root: &CallNode) -> Result<ResolvedCallNode, ReviewError> {
        self.resolve_node(root, None)
    }

    fn resolve_node(
        &mut self,
        node: &CallNode,
        enclosing_caller: Option<&CallerContext>,
    ) -> Result<ResolvedCallNode, ReviewError> {
        let name = node
            .name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);
        let label = node
            .label
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);

        let body = Self::build_validated_body(node.kind, name, label)?;

        let item_ref = match &node.item_ref {
            Some(raw_ref) => {
                let ref_id = raw_ref.trim();
                let Some(&idx) = self.item_index.get(ref_id) else {
                    return Err(ReviewError::UnknownCallTreeRef {
                        item_ref: raw_ref.clone(),
                        available_ids: self.available_ids.to_vec(),
                    });
                };

                let call_site = match enclosing_caller {
                    Some(caller) => CallSite::Caller {
                        name: caller.name.clone(),
                        item_ref: caller.item_ref.clone(),
                    },
                    None => CallSite::Entry,
                };
                let meta = &mut self.metas[idx];
                if !meta.call_sites.contains(&call_site) {
                    meta.call_sites.push(call_site);
                }

                Some(CallNodeRef {
                    id: meta.id.clone(),
                    severity: meta.severity,
                })
            }
            None => None,
        };

        let next_caller = match &body {
            ResolvedCallNodeBody::Step { name, .. }
            | ResolvedCallNodeBody::Outcome { name, .. }
            | ResolvedCallNodeBody::Effect { name, .. } => Some(CallerContext {
                name: name.clone(),
                item_ref: item_ref.as_ref().map(|r| r.id.clone()),
            }),
            ResolvedCallNodeBody::Branch { .. } | ResolvedCallNodeBody::Concurrent { .. } => {
                enclosing_caller.cloned()
            }
        };

        let mut children = Vec::with_capacity(node.children.len());
        for child in &node.children {
            children.push(self.resolve_node(child, next_caller.as_ref())?);
        }

        Ok(ResolvedCallNode {
            body,
            item_ref,
            children,
        })
    }

    fn build_validated_body(
        kind: CallNodeKind,
        name: Option<String>,
        label: Option<String>,
    ) -> Result<ResolvedCallNodeBody, ReviewError> {
        match kind {
            CallNodeKind::Step => match (label, name) {
                (label, Some(name)) => Ok(ResolvedCallNodeBody::Step { label, name }),
                (Some(label), None) => Ok(ResolvedCallNodeBody::Branch { label }),
                (None, None) => Err(ReviewError::InvalidCallNode {
                    kind,
                    reason: "step node must specify `name` or `label`".to_string(),
                }),
            },
            CallNodeKind::Outcome => match name {
                Some(name) => Ok(ResolvedCallNodeBody::Outcome { label, name }),
                None => Err(ReviewError::InvalidCallNode {
                    kind,
                    reason: "node requires a non-empty `name`".to_string(),
                }),
            },
            CallNodeKind::Effect => match name {
                Some(name) => Ok(ResolvedCallNodeBody::Effect { label, name }),
                None => Err(ReviewError::InvalidCallNode {
                    kind,
                    reason: "node requires a non-empty `name`".to_string(),
                }),
            },
            CallNodeKind::Concurrent => {
                if label.is_some() {
                    return Err(ReviewError::InvalidCallNode {
                        kind,
                        reason: "concurrent node cannot specify `label`".to_string(),
                    });
                }
                Ok(ResolvedCallNodeBody::Concurrent { name })
            }
        }
    }
}

fn build_file_block(
    file: &str,
    expanded_lines: &[String],
    spans: Vec<ResolvedSpan>,
    context_lines: usize,
) -> ResolvedFileBlock {
    let header_location = format_header_location(file, &spans);
    let has_multiline = spans.iter().any(|s| s.geometry.is_multiline());
    let ranges = merge_visible_ranges(&spans, expanded_lines.len(), context_lines);

    let mut span_iter = spans.into_iter().peekable();
    let mut hunks = Vec::with_capacity(ranges.len());

    for (range_start, range_end) in ranges {
        let mut hunk_spans = Vec::new();
        while let Some(next) = span_iter.peek() {
            if next.geometry.start_line() <= range_end {
                hunk_spans.push(span_iter.next().expect("peeked span exists"));
            } else {
                break;
            }
        }
        let lines = expanded_lines[range_start - 1..range_end].to_vec();
        hunks.push(ResolvedHunk {
            start_line: range_start,
            lines,
            spans: hunk_spans,
        });
    }

    ResolvedFileBlock {
        header_location,
        has_multiline,
        hunks,
    }
}

fn format_header_location(file: &str, spans: &[ResolvedSpan]) -> String {
    let anchor = spans.iter().find(|s| s.primary).or_else(|| spans.first());
    match anchor.map(|s| &s.geometry) {
        Some(&SpanGeometry::Multiline {
            start_line,
            end_line,
        }) => format!("{file}:{start_line}-{end_line}"),
        Some(&SpanGeometry::Inline { line, .. }) => format!("{file}:{line}"),
        None => file.to_string(),
    }
}

fn merge_visible_ranges(
    spans: &[ResolvedSpan],
    max_line: usize,
    context_lines: usize,
) -> Vec<(usize, usize)> {
    if spans.is_empty() || max_line == 0 {
        return Vec::new();
    }

    let mut raw: Vec<(usize, usize)> = spans
        .iter()
        .map(|s| {
            let start = s.geometry.start_line().saturating_sub(context_lines).max(1);
            let end = s.geometry.end_line().saturating_add(context_lines).min(max_line);
            (start, end)
        })
        .collect();

    raw.sort_by_key(|&(start, end)| (start, end));

    let mut merged: Vec<(usize, usize)> = Vec::new();
    for (start, end) in raw {
        if let Some(last) = merged.last_mut()
            && start <= last.1 + 1
        {
            last.1 = last.1.max(end);
            continue;
        }
        merged.push((start, end));
    }
    merged
}

fn find_nth_occurrence(haystack: &str, needle: &str, occurrence: usize) -> Option<(usize, usize)> {
    if needle.is_empty() {
        return None;
    }
    haystack
        .match_indices(needle)
        .nth(occurrence - 1)
        .map(|(start, matched)| (start, start + matched.len()))
}

fn char_index_to_byte(s: &str, char_idx: usize) -> usize {
    s.char_indices()
        .nth(char_idx)
        .map(|(b, _)| b)
        .unwrap_or(s.len())
}

fn expand_tabs(line: &str, tab_width: usize) -> String {
    let tab_width = tab_width.max(1);
    let mut out = String::with_capacity(line.len());
    let mut col = 0;
    for ch in line.chars() {
        if ch == '\t' {
            let spaces = tab_width - (col % tab_width);
            for _ in 0..spaces {
                out.push(' ');
            }
            col += spaces;
        } else {
            out.push(ch);
            col += ch.width().unwrap_or(0);
        }
    }
    out
}

fn byte_range_to_display_span(
    raw_line: &str,
    byte_start: usize,
    byte_end: usize,
    tab_width: usize,
) -> (usize, usize) {
    let tab_width = tab_width.max(1);
    let mut col = 0usize;
    let mut start_col = None;
    let mut end_col = None;

    for (byte_idx, ch) in raw_line.char_indices() {
        if byte_idx == byte_start {
            start_col = Some(col);
        }
        if byte_idx == byte_end {
            end_col = Some(col);
            break;
        }
        let w = if ch == '\t' {
            tab_width - (col % tab_width)
        } else {
            ch.width().unwrap_or(0)
        };
        col += w;
    }

    let start = start_col.unwrap_or(col);
    let end = end_col.unwrap_or(col);
    (start, end.saturating_sub(start).max(1))
}

fn whole_code_span(raw_line: &str, tab_width: usize) -> (usize, usize) {
    let trimmed_end = raw_line.trim_end();
    if trimmed_end.is_empty() {
        return (0, 1);
    }
    let byte_start = trimmed_end
        .char_indices()
        .find(|(_, c)| !c.is_whitespace())
        .map(|(i, _)| i)
        .unwrap_or(0);
    byte_range_to_display_span(raw_line, byte_start, trimmed_end.len(), tab_width)
}
