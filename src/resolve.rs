use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use typed_builder::TypedBuilder;
use unicode_width::UnicodeWidthChar;

use crate::error::ReviewError;
use crate::model::{
    CallNode, CallNodeKind, ResolveWarning, ReviewItem, ReviewReport, Severity, SpanInput,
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

/// Fully resolved report ready for rendering.
#[derive(Debug, Clone)]
pub struct ResolvedReport {
    pub title: Option<String>,
    pub summary: Option<String>,
    pub call_tree: Option<ResolvedCallNode>,
    pub items: Vec<ResolvedItem>,
    pub warnings: Vec<ResolveWarning>,
}

/// Resolved call-tree node with validated reference metadata.
#[derive(Debug, Clone)]
pub struct ResolvedCallNode {
    pub name: Option<String>,
    pub label: Option<String>,
    pub kind: CallNodeKind,
    pub item_ref: Option<CallNodeRef>,
    pub children: Vec<ResolvedCallNode>,
}

/// Resolved link from a call-tree node to its diagnostic item.
#[derive(Debug, Clone)]
pub struct CallNodeRef {
    pub id: String,
    pub severity: Severity,
}

/// Relationship between a [`ResolvedItem`] and the enclosing call tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CallSite {
    Entry,
    Caller {
        name: String,
        item_ref: Option<String>,
    },
}

#[derive(Debug, Clone)]
pub struct ResolvedItem {
    pub id: String,
    pub severity: Severity,
    pub title: String,
    pub message: Option<String>,
    pub help: Option<String>,
    pub context_lines: usize,
    pub call_sites: Vec<CallSite>,
    pub files: Vec<ResolvedFileBlock>,
}

#[derive(Debug, Clone)]
pub struct ResolvedFileBlock {
    pub file: String,
    pub lines: Vec<String>,
    pub spans: Vec<ResolvedSpan>,
}

#[derive(Debug, Clone)]
pub struct ResolvedSpan {
    pub start_line: usize,
    pub end_line: usize,
    /// Visual starting column (0-based, after tab expansion & unicode width).
    pub display_col: usize,
    /// Visual underline width (>= 1).
    pub display_width: usize,
    pub label: Option<String>,
    pub primary: bool,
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

/// Stateful resolver that caches loaded source files and collects non-fatal warnings.
pub struct Resolver<'a> {
    options: &'a ResolveOptions,
    file_cache: HashMap<String, SourceFile>,
    warnings: Vec<ResolveWarning>,
}

impl<'a> Resolver<'a> {
    pub fn new(options: &'a ResolveOptions) -> Self {
        Self {
            options,
            file_cache: HashMap::new(),
            warnings: Vec::new(),
        }
    }

    pub fn resolve(mut self, report: &ReviewReport) -> Result<ResolvedReport, ReviewError> {
        let mut resolved_items = Vec::with_capacity(report.items.len());
        let mut seen_ids = HashSet::with_capacity(report.items.len());
        let mut item_index = HashMap::with_capacity(report.items.len());
        let mut available_ids = Vec::with_capacity(report.items.len());

        for (idx, item) in report.items.iter().enumerate() {
            let resolved = self.resolve_item(item, idx)?;
            if !seen_ids.insert(resolved.id.clone()) {
                return Err(ReviewError::DuplicateItemId { id: resolved.id });
            }
            item_index.insert(resolved.id.clone(), idx);
            available_ids.push(resolved.id.clone());
            resolved_items.push(resolved);
        }

        let call_tree = match &report.call_tree {
            Some(tree) => Some(
                CallTreeResolver::new(&mut resolved_items, &item_index, &available_ids)
                    .resolve(tree)?,
            ),
            None => None,
        };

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
        index: usize,
    ) -> Result<ResolvedItem, ReviewError> {
        let id = item
            .id
            .clone()
            .unwrap_or_else(|| format!("R{}", index + 1));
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
        for file in file_order {
            let mut spans = spans_by_file.remove(&file).unwrap_or_default();
            spans.sort_by_key(|s| (s.start_line, s.end_line, s.display_col));
            let lines = self
                .file_cache
                .get(&file)
                .expect("file was cached during span resolution")
                .expanded_lines
                .clone();
            files.push(ResolvedFileBlock { file, lines, spans });
        }

        Ok(ResolvedItem {
            id,
            severity: item.severity,
            title: item.title.clone(),
            message: item.message.clone(),
            help: item.help.clone(),
            context_lines,
            call_sites: Vec::new(),
            files,
        })
    }

    fn ensure_file_loaded(&mut self, file: &str) -> Result<(), ReviewError> {
        if self.file_cache.contains_key(file) {
            return Ok(());
        }
        let full_path = self.resolve_file_path(file);
        if !full_path.exists() {
            return Err(ReviewError::FileNotFound {
                file: file.to_string(),
                root: self.options.root.clone(),
            });
        }
        let loaded = SourceFile::load(&full_path, self.options.tab_width).map_err(|source| {
            ReviewError::Io {
                path: full_path,
                source,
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
            start_line: span.line,
            end_line: span.line,
            display_col,
            display_width,
            label: span.label.clone(),
            primary: span.primary,
        })
    }

    fn resolve_multiline_span(
        &mut self,
        span: &SpanInput,
        end_line: usize,
    ) -> Result<ResolvedSpan, ReviewError> {
        if span.target.is_some() || span.col_start.is_some() {
            if self.options.strict {
                return Err(ReviewError::ConflictingMultilineSpan {
                    file: span.file.clone(),
                    start: span.line,
                    end: end_line,
                });
            }
            self.warnings.push(ResolveWarning {
                file: span.file.clone(),
                requested_line: span.line,
                resolved_line: span.line,
                message: format!(
                    "multi-line span `{}:{}-{}` ignores `target`/`col_start`",
                    span.file, span.line, end_line
                ),
                hint: "omit `target`/`col_start` for a multi-line span, or omit `end_line` for a single-line span"
                    .to_string(),
            });
        }

        let source = &self.file_cache[&span.file];
        let raw_line = &source.raw_lines[span.line - 1];
        let (display_col, display_width) = whole_code_span(raw_line, self.options.tab_width);
        Ok(ResolvedSpan {
            start_line: span.line,
            end_line,
            display_col,
            display_width,
            label: span.label.clone(),
            primary: span.primary,
        })
    }

    fn resolve_target_span(
        &mut self,
        span: &SpanInput,
        target: &str,
    ) -> Result<ResolvedSpan, ReviewError> {
        let occurrence = span.occurrence.unwrap_or(1).max(1);
        let source = &self.file_cache[&span.file];
        let raw_line = &source.raw_lines[span.line - 1];

        if let Some((byte_start, byte_end)) = find_nth_occurrence(raw_line, target, occurrence) {
            let (display_col, display_width) =
                byte_range_to_display_span(raw_line, byte_start, byte_end, self.options.tab_width);
            return Ok(ResolvedSpan {
                start_line: span.line,
                end_line: span.line,
                display_col,
                display_width,
                label: span.label.clone(),
                primary: span.primary,
            });
        }

        if let Some((matched_line, byte_start, byte_end)) =
            source.find_nearby(span.line, target, occurrence, self.options.fuzzy_line_window)
        {
            if self.options.strict {
                return Err(ReviewError::TargetShiftedStrict {
                    file: span.file.clone(),
                    requested_line: span.line,
                    matched_line,
                    target: target.to_string(),
                });
            }
            let matched_raw = &source.raw_lines[matched_line - 1];
            let (display_col, display_width) = byte_range_to_display_span(
                matched_raw,
                byte_start,
                byte_end,
                self.options.tab_width,
            );
            self.warnings.push(ResolveWarning {
                file: span.file.clone(),
                requested_line: span.line,
                resolved_line: matched_line,
                message: format!(
                    "target `{target}` not found on `{}:{}`; snapped to line {matched_line}",
                    span.file, span.line
                ),
                hint: format!("update `line` to {matched_line} in `{}`", span.file),
            });
            return Ok(ResolvedSpan {
                start_line: matched_line,
                end_line: matched_line,
                display_col,
                display_width,
                label: span.label.clone(),
                primary: span.primary,
            });
        }

        if self.options.strict {
            return Err(ReviewError::TargetNotFound {
                file: span.file.clone(),
                line: span.line,
                target: target.to_string(),
                nearby_line: None,
            });
        }

        let (display_col, display_width) = whole_code_span(raw_line, self.options.tab_width);
        self.warnings.push(ResolveWarning {
            file: span.file.clone(),
            requested_line: span.line,
            resolved_line: span.line,
            message: format!(
                "target `{target}` not found near `{}:{}`; highlighting full line",
                span.file, span.line
            ),
            hint: format!(
                "verify the exact text on `{}:{}` or omit `target`",
                span.file, span.line
            ),
        });
        Ok(ResolvedSpan {
            start_line: span.line,
            end_line: span.line,
            display_col,
            display_width,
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
            start_line: span.line,
            end_line: span.line,
            display_col,
            display_width,
            label: span.label.clone(),
            primary: span.primary,
        })
    }
}

/// Resolve all spans in a [`ReviewReport`] against real source files on disk.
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

/// Validates a [`CallNode`] tree against resolved items and records caller breadcrumbs.
struct CallTreeResolver<'a> {
    items: &'a mut [ResolvedItem],
    item_index: &'a HashMap<String, usize>,
    available_ids: &'a [String],
}

impl<'a> CallTreeResolver<'a> {
    fn new(
        items: &'a mut [ResolvedItem],
        item_index: &'a HashMap<String, usize>,
        available_ids: &'a [String],
    ) -> Self {
        Self {
            items,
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

        Self::validate_node_fields(node.kind, name.as_deref(), label.as_deref())?;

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
                let item = &mut self.items[idx];
                if !item.call_sites.contains(&call_site) {
                    item.call_sites.push(call_site);
                }

                Some(CallNodeRef {
                    id: item.id.clone(),
                    severity: item.severity,
                })
            }
            None => None,
        };

        let next_caller = match (node.kind, &name) {
            (CallNodeKind::Concurrent, _) => enclosing_caller.cloned(),
            (_, Some(node_name)) => Some(CallerContext {
                name: node_name.clone(),
                item_ref: item_ref.as_ref().map(|r| r.id.clone()),
            }),
            (_, None) => enclosing_caller.cloned(),
        };

        let mut children = Vec::with_capacity(node.children.len());
        for child in &node.children {
            children.push(self.resolve_node(child, next_caller.as_ref())?);
        }

        Ok(ResolvedCallNode {
            name,
            label,
            kind: node.kind,
            item_ref,
            children,
        })
    }

    fn validate_node_fields(
        kind: CallNodeKind,
        name: Option<&str>,
        label: Option<&str>,
    ) -> Result<(), ReviewError> {
        match kind {
            CallNodeKind::Step => {
                if name.is_none() && label.is_none() {
                    return Err(ReviewError::InvalidCallNode {
                        kind: kind.as_str().to_string(),
                        reason: "step node must specify `name` or `label`".to_string(),
                    });
                }
            }
            CallNodeKind::Outcome | CallNodeKind::Effect => {
                if name.is_none() {
                    return Err(ReviewError::InvalidCallNode {
                        kind: kind.as_str().to_string(),
                        reason: "node requires a non-empty `name`".to_string(),
                    });
                }
            }
            CallNodeKind::Concurrent => {}
        }
        Ok(())
    }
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

/// Expand tabs to spaces aligned to `tab_width` using Unicode display widths.
pub fn expand_tabs(line: &str, tab_width: usize) -> String {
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

/// Convert a byte range on `raw_line` into `(display_col_start, display_width)`.
pub fn byte_range_to_display_span(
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expand_tabs_respects_tab_stops_and_cjk_widths() {
        assert_eq!(expand_tabs("\tabc", 4), "    abc");
        assert_eq!(expand_tabs("ab\tc", 4), "ab  c");
        assert_eq!(expand_tabs("你\tx", 4), "你  x");
    }

    #[test]
    fn byte_range_to_display_span_handles_cjk_and_tabs() {
        let line = "\tlet msg = \"你好\"; // unwrap()";
        let start = line.find("unwrap()").unwrap();
        let end = start + "unwrap()".len();
        let (col, width) = byte_range_to_display_span(line, start, end, 4);
        assert_eq!(col, 25);
        assert_eq!(width, 8);
    }

    #[test]
    fn find_nth_occurrence_selects_requested_match() {
        let line = "foo(a) + foo(b) + foo(c)";
        let (start, end) = find_nth_occurrence(line, "foo", 2).unwrap();
        assert_eq!(&line[start..end], "foo");
        assert_eq!(start, 9);
    }
}
