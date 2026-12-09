use std::fmt::Write;

use anstyle::{AnsiColor, Effects, Style};
use typed_builder::TypedBuilder;

use crate::model::Severity;
use crate::resolve::{ResolvedFileBlock, ResolvedItem, ResolvedReport, ResolvedSpan};

/// Output format for rendered review diagnostics.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OutputFormat {
    #[default]
    Plain,
    Markdown,
}

/// Configuration for rendering a [`ResolvedReport`].
#[derive(Debug, Clone, TypedBuilder)]
pub struct RenderOptions {
    /// Output format (`Plain` or `Markdown`).
    #[builder(default)]
    pub format: OutputFormat,

    /// Emit ANSI escape sequences (only applies to [`OutputFormat::Plain`]).
    #[builder(default = false)]
    pub color: bool,
}

#[derive(Debug, Clone, Copy)]
struct Palette {
    enabled: bool,
}

impl Palette {
    fn new(enabled: bool) -> Self {
        Self { enabled }
    }

    fn paint(&self, style: Style, text: &str) -> String {
        if !self.enabled {
            return text.to_string();
        }
        format!("{}{}{}", style.render(), text, style.render_reset())
    }

    fn severity_style(severity: Severity) -> Style {
        let color = match severity {
            Severity::Error => AnsiColor::BrightRed,
            Severity::Warning => AnsiColor::Yellow,
            Severity::Suggestion => AnsiColor::Cyan,
            Severity::Question => AnsiColor::Magenta,
            Severity::Note => AnsiColor::Blue,
        };
        Style::new().fg_color(Some(color.into())).effects(Effects::BOLD)
    }

    fn bold(&self, text: &str) -> String {
        self.paint(Style::new().effects(Effects::BOLD), text)
    }

    fn dim(&self, text: &str) -> String {
        self.paint(Style::new().fg_color(Some(AnsiColor::BrightBlack.into())), text)
    }

    fn frame(&self, text: &str) -> String {
        self.paint(Style::new().fg_color(Some(AnsiColor::Blue.into())), text)
    }

    fn secondary(&self, text: &str) -> String {
        self.paint(
            Style::new()
                .fg_color(Some(AnsiColor::Blue.into()))
                .effects(Effects::BOLD),
            text,
        )
    }

    fn primary(&self, severity: Severity, text: &str) -> String {
        self.paint(Self::severity_style(severity), text)
    }
}

/// Renders a [`ResolvedReport`] according to [`RenderOptions`].
pub struct Renderer<'a> {
    options: &'a RenderOptions,
}

impl<'a> Renderer<'a> {
    pub fn new(options: &'a RenderOptions) -> Self {
        Self { options }
    }

    pub fn render(&self, report: &ResolvedReport) -> String {
        match self.options.format {
            OutputFormat::Plain => self.render_plain(report),
            OutputFormat::Markdown => self.render_markdown(report),
        }
    }

    fn render_plain(&self, report: &ResolvedReport) -> String {
        let palette = Palette::new(self.options.color);
        let mut out = String::new();

        if let Some(title) = &report.title {
            let _ = writeln!(out, "{}", palette.bold(title));
        }
        if let Some(summary) = &report.summary {
            let _ = writeln!(out, "{summary}");
        }
        if (report.title.is_some() || report.summary.is_some()) && !report.items.is_empty() {
            out.push('\n');
        }

        for (idx, item) in report.items.iter().enumerate() {
            if idx > 0 {
                out.push('\n');
            }
            ItemRenderer::new(item, palette).render(&mut out, true);
        }

        out
    }

    fn render_markdown(&self, report: &ResolvedReport) -> String {
        let palette = Palette::new(false);
        let mut out = String::new();

        if let Some(title) = &report.title {
            let _ = writeln!(out, "# {title}\n");
        }
        if let Some(summary) = &report.summary {
            let _ = writeln!(out, "{summary}\n");
        }

        for (idx, item) in report.items.iter().enumerate() {
            if idx > 0 {
                out.push('\n');
            }
            let _ = writeln!(
                out,
                "### {}[{}]: {}\n",
                item.severity.as_str(),
                item.id,
                item.title
            );
            out.push_str("```text\n");
            ItemRenderer::new(item, palette).render(&mut out, false);
            out.push_str("```\n");
        }

        out
    }
}

/// Renders a single [`ResolvedItem`] with shared gutter, severity, and palette state.
struct ItemRenderer<'a> {
    item: &'a ResolvedItem,
    palette: Palette,
    gutter_width: usize,
    pad: String,
}

impl<'a> ItemRenderer<'a> {
    fn new(item: &'a ResolvedItem, palette: Palette) -> Self {
        let gutter_width = Self::compute_gutter_width(item);
        let pad = " ".repeat(gutter_width);
        Self {
            item,
            palette,
            gutter_width,
            pad,
        }
    }

    fn compute_gutter_width(item: &ResolvedItem) -> usize {
        let mut max_line = 1usize;
        for block in &item.files {
            let file_len = block.lines.len();
            for span in &block.spans {
                let last = (span.end_line + item.context_lines).min(file_len);
                max_line = max_line.max(last);
            }
        }
        max_line.to_string().len().max(2)
    }

    fn render(&self, out: &mut String, include_header: bool) {
        if include_header {
            let sev = self.palette.primary(
                self.item.severity,
                &format!("{}[{}]", self.item.severity.as_str(), self.item.id),
            );
            let _ = writeln!(out, "{}: {}", sev, self.palette.bold(&self.item.title));
        }

        for (file_idx, block) in self.item.files.iter().enumerate() {
            self.render_file_block(out, block, file_idx == 0);
        }

        if !self.item.files.is_empty() {
            let _ = writeln!(out, "{}{}", self.pad, self.palette.frame("╰─"));
        }

        if let Some(message) = &self.item.message {
            self.write_footer_block(out, "note", message);
        }
        if let Some(help) = &self.item.help {
            self.write_footer_block(out, "help", help);
        }
    }

    fn render_file_block(&self, out: &mut String, block: &ResolvedFileBlock, is_first: bool) {
        let connector = if is_first { "╭─" } else { "├─" };
        let loc = format_file_header_location(block);
        let _ = writeln!(
            out,
            "{}{}[{}]",
            self.pad,
            self.palette.frame(connector),
            self.palette.bold(&loc)
        );

        let line_ranges =
            merge_visible_ranges(&block.spans, block.lines.len(), self.item.context_lines);
        let has_multiline = block.spans.iter().any(|s| s.end_line > s.start_line);

        for (range_idx, (range_start, range_end)) in line_ranges.iter().enumerate() {
            if range_idx > 0 {
                let _ = writeln!(out, "{}{}", self.pad, self.palette.frame("⋮"));
            }

            for line_no in *range_start..=*range_end {
                let code = block
                    .lines
                    .get(line_no - 1)
                    .map(String::as_str)
                    .unwrap_or("");
                let line_num_str = format!("{line_no:>width$}", width = self.gutter_width);
                let ml_marker = if has_multiline {
                    self.multiline_margin_for_line(line_no, &block.spans)
                } else {
                    String::new()
                };

                let _ = writeln!(
                    out,
                    "{}{} {}{}",
                    self.palette.dim(&line_num_str),
                    self.palette.frame("│"),
                    ml_marker,
                    code
                );

                self.render_single_line_underlines(out, line_no, &block.spans, has_multiline);
                self.render_multiline_closings(out, line_no, &block.spans);
            }
        }
    }

    fn render_single_line_underlines(
        &self,
        out: &mut String,
        line_no: usize,
        spans: &[ResolvedSpan],
        has_multiline: bool,
    ) {
        let ml_pad = if has_multiline { "  " } else { "" };

        for span in spans
            .iter()
            .filter(|s| s.start_line == line_no && s.end_line == line_no)
        {
            let caret_char = if span.primary { '^' } else { '-' };
            let carets = caret_char.to_string().repeat(span.display_width);
            let styled_carets = self.style_span_text(span.primary, &carets);
            let col_pad = " ".repeat(span.display_col);

            match &span.label {
                Some(label) => {
                    let styled_label = self.style_span_text(span.primary, label);
                    let _ = writeln!(
                        out,
                        "{}{} {}{}{} {}",
                        self.pad,
                        self.palette.frame("│"),
                        ml_pad,
                        col_pad,
                        styled_carets,
                        styled_label
                    );
                }
                None => {
                    let _ = writeln!(
                        out,
                        "{}{} {}{}{}",
                        self.pad,
                        self.palette.frame("│"),
                        ml_pad,
                        col_pad,
                        styled_carets
                    );
                }
            }
        }
    }

    fn render_multiline_closings(&self, out: &mut String, line_no: usize, spans: &[ResolvedSpan]) {
        for span in spans
            .iter()
            .filter(|s| s.end_line == line_no && s.end_line > s.start_line)
        {
            if let Some(label) = &span.label {
                let marker = self.style_span_text(span.primary, &format!("╰── {label}"));
                let _ = writeln!(out, "{}{} {}", self.pad, self.palette.frame("│"), marker);
            }
        }
    }

    fn multiline_margin_for_line(&self, line_no: usize, spans: &[ResolvedSpan]) -> String {
        let active = spans.iter().find(|s| {
            s.end_line > s.start_line && line_no >= s.start_line && line_no <= s.end_line
        });

        let Some(span) = active else {
            return "  ".to_string();
        };

        let ch = if line_no == span.start_line {
            "╭"
        } else if line_no == span.end_line {
            "╰"
        } else {
            "│"
        };

        format!("{} ", self.style_span_text(span.primary, ch))
    }

    fn style_span_text(&self, primary: bool, text: &str) -> String {
        if primary {
            self.palette.primary(self.item.severity, text)
        } else {
            self.palette.secondary(text)
        }
    }

    fn write_footer_block(&self, out: &mut String, tag: &str, content: &str) {
        let prefix = format!(
            "{} {} {}: ",
            self.pad,
            self.palette.frame("="),
            self.palette.bold(tag)
        );
        let cont_indent = " ".repeat(self.pad.len() + 3 + tag.len() + 2);
        for (idx, line) in content.lines().enumerate() {
            if idx == 0 {
                let _ = writeln!(out, "{prefix}{line}");
            } else {
                let _ = writeln!(out, "{cont_indent}{line}");
            }
        }
    }
}

/// Render a [`ResolvedReport`] into a human-readable string.
pub fn render_report(report: &ResolvedReport, options: &RenderOptions) -> String {
    Renderer::new(options).render(report)
}

fn format_file_header_location(block: &ResolvedFileBlock) -> String {
    let anchor = block
        .spans
        .iter()
        .find(|s| s.primary)
        .or_else(|| block.spans.first());
    match anchor {
        Some(span) if span.end_line > span.start_line => {
            format!("{}:{}-{}", block.file, span.start_line, span.end_line)
        }
        Some(span) => format!("{}:{}", block.file, span.start_line),
        None => block.file.clone(),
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
            let start = s.start_line.saturating_sub(context_lines).max(1);
            let end = (s.end_line + context_lines).min(max_line);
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
