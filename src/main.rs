use std::fs;
use std::io::{self, IsTerminal, Read, Write};
use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{Context, Result};
use clap::{Parser, Subcommand, ValueEnum};
use indoc::indoc;
use serde::Serialize;
use thiserror::Error;

use review_plz::{
    OutputFormat, ReportCounts, ResolveOptions, ResolveWarning, ReviewError, ReviewReport,
    parse_report_json, render_report, report_example_json, report_json_schema, resolve_report,
};

#[derive(Debug, Parser)]
#[command(
    name = "review-plz",
    version,
    about = "Render agent-authored review comments into Rust-diagnostic-style views.",
    after_help = indoc! {r#"
        Examples:
          # Inspect the input JSON contract or print a starter payload
          review-plz schema
          review-plz schema --example

          # Validate a review payload against local source files
          review-plz check --input review.json --root .

          # Render a review from stdin to plain text or Markdown
          cat review.json | review-plz render --format plain
          review-plz render --input review.json --format markdown
    "#}
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// Render a review JSON payload into Rust-diagnostic-style views.
    #[command(after_help = indoc! {r#"
        Examples:
          cat review.json | review-plz render
          review-plz render --input review.json --root /path/to/repo --format markdown
          review-plz render --input review.json --color always --context 3 --strict
    "#})]
    Render {
        /// Path to review JSON file, or `-` to read from stdin.
        #[arg(short, long, default_value = "-")]
        input: String,

        /// Root directory used to resolve relative file paths in spans.
        #[arg(long, default_value = ".")]
        root: PathBuf,

        /// Output format for the rendered report.
        #[arg(long, value_enum, default_value_t = RenderFormatArg::Plain)]
        format: RenderFormatArg,

        /// When to emit ANSI colors (auto disables color when stdout is not a TTY).
        #[arg(long, value_enum, default_value_t = ColorChoice::Auto)]
        color: ColorChoice,

        /// Number of surrounding context lines shown above and below each span.
        #[arg(long, default_value_t = 2)]
        context: usize,

        /// Fail with exit code 1 if any `target` shifts lines or cannot be matched.
        #[arg(long)]
        strict: bool,
    },

    /// Validate a review JSON payload and verify all file/line/target spans resolve.
    #[command(after_help = indoc! {r#"
        Examples:
          cat review.json | review-plz check
          review-plz check --input review.json --root . --strict
          review-plz check --input review.json --format json
    "#})]
    Check {
        /// Path to review JSON file, or `-` to read from stdin.
        #[arg(short, long, default_value = "-")]
        input: String,

        /// Root directory used to resolve relative file paths in spans.
        #[arg(long, default_value = ".")]
        root: PathBuf,

        /// Output format for validation results.
        #[arg(long, value_enum, default_value_t = CheckFormatArg::Plain)]
        format: CheckFormatArg,

        /// Treat drifted or missing `target` matches as errors.
        #[arg(long)]
        strict: bool,
    },

    /// Print the JSON Schema (or a runnable example) for review-plz input.
    #[command(after_help = indoc! {r#"
        Examples:
          review-plz schema
          review-plz schema --example
    "#})]
    Schema {
        /// Print a minimal, valid example review JSON instead of the JSON Schema.
        #[arg(long)]
        example: bool,
    },
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum RenderFormatArg {
    Plain,
    Markdown,
}

impl RenderFormatArg {
    fn into_output_format(self, color: ColorChoice, stdout_is_tty: bool) -> OutputFormat {
        match self {
            Self::Plain => OutputFormat::Plain {
                color: color.should_color(stdout_is_tty),
            },
            Self::Markdown => OutputFormat::Markdown,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CheckFormatArg {
    Plain,
    Json,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum ColorChoice {
    Auto,
    Always,
    Never,
}

impl ColorChoice {
    fn should_color(self, stdout_is_tty: bool) -> bool {
        match self {
            Self::Always => true,
            Self::Never => false,
            Self::Auto => stdout_is_tty,
        }
    }
}

#[derive(Debug, Serialize)]
struct CheckJsonOutput {
    ok: bool,
    items: usize,
    spans: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    call_tree_nodes: Option<usize>,
    warnings: Vec<ResolveWarning>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<CheckJsonError>,
}

#[derive(Debug, Serialize)]
struct CheckJsonError {
    message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    hint: Option<String>,
}

#[derive(Debug, Error)]
enum CliInputError {
    #[error("failed to read input file `{path}`: {source}")]
    ReadFile {
        path: String,
        #[source]
        source: io::Error,
    },
}

impl CliInputError {
    fn hint(&self) -> &'static str {
        match self {
            Self::ReadFile { .. } => {
                "check the `--input` path or pipe JSON via stdin (`--input -`)"
            }
        }
    }
}

/// Orchestrates CLI subcommands over injected stdio streams and TTY capability.
struct CliRunner<R, W, E> {
    stdin: R,
    stdout: W,
    stderr: E,
    stdout_is_tty: bool,
}

impl<R: Read, W: Write, E: Write> CliRunner<R, W, E> {
    fn new(stdin: R, stdout: W, stderr: E, stdout_is_tty: bool) -> Self {
        Self {
            stdin,
            stdout,
            stderr,
            stdout_is_tty,
        }
    }

    fn execute(&mut self, cli: Cli) -> ExitCode {
        match self.run(cli) {
            Ok(code) => code,
            Err(err) => {
                let _ = writeln!(self.stderr, "error: {err}");
                if let Some(hint) = extract_hint(&err) {
                    let _ = writeln!(self.stderr, "Hint: {hint}");
                }
                ExitCode::from(1)
            }
        }
    }

    fn run(&mut self, cli: Cli) -> Result<ExitCode> {
        match cli.command {
            Commands::Schema { example } => self.run_schema(example),
            Commands::Render {
                input,
                root,
                format,
                color,
                context,
                strict,
            } => self.run_render(&input, root, format, color, context, strict),
            Commands::Check {
                input,
                root,
                format,
                strict,
            } => self.run_check(&input, root, format, strict),
        }
    }

    fn run_schema(&mut self, example: bool) -> Result<ExitCode> {
        let output = if example {
            report_example_json()
        } else {
            report_json_schema()
        };
        writeln!(self.stdout, "{output}")?;
        Ok(ExitCode::SUCCESS)
    }

    fn run_render(
        &mut self,
        input: &str,
        root: PathBuf,
        format: RenderFormatArg,
        color: ColorChoice,
        context: usize,
        strict: bool,
    ) -> Result<ExitCode> {
        let (report, _) = self.load_and_parse(input)?;
        let resolve_opts = ResolveOptions::builder()
            .root(root)
            .context_lines(context)
            .strict(strict)
            .build();
        let resolved = resolve_report(&report, &resolve_opts)?;

        self.emit_warnings(resolved.warnings())?;

        let output_format = format.into_output_format(color, self.stdout_is_tty);
        let rendered = render_report(&resolved, output_format);
        write!(self.stdout, "{rendered}")?;
        Ok(ExitCode::SUCCESS)
    }

    fn run_check(
        &mut self,
        input: &str,
        root: PathBuf,
        format: CheckFormatArg,
        strict: bool,
    ) -> Result<ExitCode> {
        let (report, counts) = match self.load_and_parse(input) {
            Ok(parsed) => parsed,
            Err(err) => return self.emit_check_error(format, None, err),
        };

        let resolve_opts = ResolveOptions::builder().root(root).strict(strict).build();
        match resolve_report(&report, &resolve_opts) {
            Ok(resolved) => {
                match format {
                    CheckFormatArg::Plain => {
                        self.emit_warnings(resolved.warnings())?;
                        if let Some(nodes) = counts.call_tree_nodes {
                            writeln!(
                                self.stdout,
                                "ok: {} item(s), {} span(s), {} call-tree node(s), {} warning(s)",
                                counts.items,
                                counts.spans,
                                nodes,
                                resolved.warnings().len()
                            )?;
                        } else {
                            writeln!(
                                self.stdout,
                                "ok: {} item(s), {} span(s), {} warning(s)",
                                counts.items,
                                counts.spans,
                                resolved.warnings().len()
                            )?;
                        }
                    }
                    CheckFormatArg::Json => {
                        let payload = CheckJsonOutput {
                            ok: true,
                            items: counts.items,
                            spans: counts.spans,
                            call_tree_nodes: counts.call_tree_nodes,
                            warnings: resolved.into_warnings(),
                            error: None,
                        };
                        writeln!(self.stdout, "{}", serde_json::to_string_pretty(&payload)?)?;
                    }
                }
                Ok(ExitCode::SUCCESS)
            }
            Err(err) => self.emit_check_error(format, Some(counts), err.into()),
        }
    }

    fn load_and_parse(&mut self, input: &str) -> Result<(ReviewReport, ReportCounts)> {
        let raw = self.read_input(input)?;
        let report = parse_report_json(&raw)?;
        let counts = report.counts();
        Ok((report, counts))
    }

    fn read_input(&mut self, input: &str) -> Result<String> {
        if input == "-" {
            let mut buf = String::new();
            self.stdin
                .read_to_string(&mut buf)
                .context("failed to read review JSON from stdin")?;
            Ok(buf)
        } else {
            fs::read_to_string(input).map_err(|source| {
                CliInputError::ReadFile {
                    path: input.to_string(),
                    source,
                }
                .into()
            })
        }
    }

    fn emit_warnings(&mut self, warnings: &[ResolveWarning]) -> Result<()> {
        for warning in warnings {
            writeln!(self.stderr, "warning: {}", warning.message)?;
            writeln!(self.stderr, "Hint: {}", warning.hint)?;
        }
        Ok(())
    }

    fn emit_check_error(
        &mut self,
        format: CheckFormatArg,
        counts: Option<ReportCounts>,
        err: anyhow::Error,
    ) -> Result<ExitCode> {
        match format {
            CheckFormatArg::Plain => Err(err),
            CheckFormatArg::Json => {
                let counts = counts.unwrap_or_default();
                let payload = CheckJsonOutput {
                    ok: false,
                    items: counts.items,
                    spans: counts.spans,
                    call_tree_nodes: counts.call_tree_nodes,
                    warnings: Vec::new(),
                    error: Some(CheckJsonError {
                        message: err.to_string(),
                        hint: extract_hint(&err),
                    }),
                };
                writeln!(self.stdout, "{}", serde_json::to_string_pretty(&payload)?)?;
                Ok(ExitCode::from(1))
            }
        }
    }
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let stdout = io::stdout();
    let is_tty = stdout.is_terminal();
    let mut runner = CliRunner::new(io::stdin().lock(), stdout.lock(), io::stderr().lock(), is_tty);
    runner.execute(cli)
}

fn extract_hint(err: &anyhow::Error) -> Option<String> {
    if let Some(review_err) = err.downcast_ref::<ReviewError>() {
        return review_err.hint();
    }
    if let Some(cli_err) = err.downcast_ref::<CliInputError>() {
        return Some(cli_err.hint().to_string());
    }
    None
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use tempfile::TempDir;

    use super::*;

    fn run_cli(args: &[&str], stdin: &str, stdout_is_tty: bool) -> (ExitCode, String, String) {
        let cli = Cli::try_parse_from(args).expect("valid CLI args");
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let mut runner = CliRunner::new(
            Cursor::new(stdin.as_bytes()),
            &mut stdout,
            &mut stderr,
            stdout_is_tty,
        );
        let code = runner.execute(cli);
        (
            code,
            String::from_utf8(stdout).unwrap(),
            String::from_utf8(stderr).unwrap(),
        )
    }

    #[test]
    fn check_json_preserves_counts_on_resolution_error_and_zeroes_on_invalid_json() {
        let dir = TempDir::new().unwrap();
        let missing_file_payload = serde_json::json!({
            "call_tree": { "name": "entry", "ref": "R1" },
            "items": [{
                "id": "R1",
                "title": "Missing source",
                "spans": [{ "file": "missing.rs", "line": 1 }]
            }]
        })
        .to_string();

        let (code, stdout, stderr) = run_cli(
            &[
                "review-plz",
                "check",
                "--root",
                dir.path().to_str().unwrap(),
                "--format",
                "json",
            ],
            &missing_file_payload,
            false,
        );
        assert_eq!(code, ExitCode::from(1));
        assert!(stderr.is_empty());
        let parsed: serde_json::Value = serde_json::from_str(&stdout).unwrap();
        assert_eq!(parsed["ok"], false);
        assert_eq!(parsed["items"], 1);
        assert_eq!(parsed["spans"], 1);
        assert_eq!(parsed["call_tree_nodes"], 1);
        assert!(parsed["error"]["hint"].as_str().unwrap().contains("--root"));

        let (code, stdout, _) = run_cli(
            &["review-plz", "check", "--format", "json"],
            "{ not json",
            false,
        );
        assert_eq!(code, ExitCode::from(1));
        let parsed: serde_json::Value = serde_json::from_str(&stdout).unwrap();
        assert_eq!(parsed["ok"], false);
        assert_eq!(parsed["items"], 0);
        assert_eq!(parsed["spans"], 0);
        assert!(parsed["call_tree_nodes"].is_null());
        assert!(
            parsed["error"]["hint"]
                .as_str()
                .unwrap()
                .contains("review-plz schema --example")
        );
    }

    #[test]
    fn check_plain_emits_summary_and_warnings_on_stderr() {
        let dir = TempDir::new().unwrap();
        fs::write(dir.path().join("demo.rs"), "fn a() {}\nfn b() { risky(); }\n").unwrap();

        let payload = serde_json::json!({
            "items": [{
                "title": "Drifted",
                "spans": [{ "file": "demo.rs", "line": 1, "target": "risky()" }]
            }]
        })
        .to_string();

        let (code, stdout, stderr) = run_cli(
            &["review-plz", "check", "--root", dir.path().to_str().unwrap()],
            &payload,
            false,
        );
        assert_eq!(code, ExitCode::SUCCESS);
        assert_eq!(stdout.trim(), "ok: 1 item(s), 1 span(s), 1 warning(s)");
        assert!(stderr.contains("warning: target `risky()` not found on `demo.rs:1`"));
        assert!(stderr.contains("Hint: update `line` to 2 in `demo.rs`"));
    }

    #[test]
    fn render_color_respects_tty_and_never_colors_markdown() {
        let dir = TempDir::new().unwrap();
        fs::write(dir.path().join("a.rs"), "let x = 1;\n").unwrap();
        let payload = serde_json::json!({
            "items": [{
                "severity": "warning",
                "title": "Sample",
                "spans": [{ "file": "a.rs", "line": 1, "target": "1" }]
            }]
        })
        .to_string();
        let root = dir.path().to_str().unwrap();

        let (code, plain_tty, _) = run_cli(&["review-plz", "render", "--root", root], &payload, true);
        assert_eq!(code, ExitCode::SUCCESS);
        assert!(plain_tty.contains("\x1b["));

        let (code, plain_never, _) = run_cli(
            &["review-plz", "render", "--root", root, "--color", "never"],
            &payload,
            true,
        );
        assert_eq!(code, ExitCode::SUCCESS);
        assert!(!plain_never.contains("\x1b["));

        let (code, markdown_always, _) = run_cli(
            &[
                "review-plz",
                "render",
                "--root",
                root,
                "--format",
                "markdown",
                "--color",
                "always",
            ],
            &payload,
            true,
        );
        assert_eq!(code, ExitCode::SUCCESS);
        assert!(!markdown_always.contains("\x1b["));
    }

    #[test]
    fn missing_input_file_emits_actionable_hint() {
        let (code, stdout, stderr) = run_cli(
            &["review-plz", "render", "--input", "/nonexistent/review.json"],
            "",
            false,
        );
        assert_eq!(code, ExitCode::from(1));
        assert!(stdout.is_empty());
        assert!(stderr.contains("failed to read input file"));
        assert!(stderr.contains("Hint: check the `--input` path"));
    }
}
