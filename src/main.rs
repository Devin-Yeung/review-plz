use std::fs;
use std::io::{self, IsTerminal, Read};
use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{Context, Result};
use clap::{Parser, Subcommand, ValueEnum};
use indoc::indoc;
use serde::Serialize;
use thiserror::Error;

use review_plz::{
    OutputFormat, RenderOptions, ResolveOptions, ReviewError, ReviewReport, parse_report_json,
    render_report, report_json_schema, resolve_report,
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

impl From<RenderFormatArg> for OutputFormat {
    fn from(value: RenderFormatArg) -> Self {
        match value {
            RenderFormatArg::Plain => Self::Plain,
            RenderFormatArg::Markdown => Self::Markdown,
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
    fn should_color_stdout(self) -> bool {
        match self {
            Self::Always => true,
            Self::Never => false,
            Self::Auto => io::stdout().is_terminal(),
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
    warnings: Vec<review_plz::ResolveWarning>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<CheckJsonError>,
}

#[derive(Debug, Serialize)]
struct CheckJsonError {
    message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    hint: Option<String>,
}

fn main() -> ExitCode {
    let cli = Cli::parse();

    match run(cli) {
        Ok(code) => code,
        Err(err) => {
            eprintln!("error: {err}");
            if let Some(hint) = extract_hint(&err) {
                eprintln!("Hint: {hint}");
            }
            ExitCode::from(1)
        }
    }
}

fn run(cli: Cli) -> Result<ExitCode> {
    match cli.command {
        Commands::Schema { example } => {
            if example {
                let json = serde_json::to_string_pretty(&ReviewReport::example())?;
                println!("{json}");
            } else {
                println!("{}", report_json_schema());
            }
            Ok(ExitCode::SUCCESS)
        }

        Commands::Render {
            input,
            root,
            format,
            color,
            context,
            strict,
        } => {
            let raw = read_input(&input)?;
            let report = parse_report_json(&raw)?;
            let resolve_opts = ResolveOptions::builder()
                .root(root)
                .context_lines(context)
                .strict(strict)
                .build();
            let resolved = resolve_report(&report, &resolve_opts)?;

            for warning in &resolved.warnings {
                eprintln!("warning: {}", warning.message);
                eprintln!("Hint: {}", warning.hint);
            }

            let output_format: OutputFormat = format.into();
            let use_color =
                matches!(output_format, OutputFormat::Plain) && color.should_color_stdout();
            let render_opts = RenderOptions::builder()
                .format(output_format)
                .color(use_color)
                .build();
            let rendered = render_report(&resolved, &render_opts);
            print!("{rendered}");
            Ok(ExitCode::SUCCESS)
        }

        Commands::Check {
            input,
            root,
            format,
            strict,
        } => run_check(&input, root, format, strict),
    }
}

fn run_check(
    input: &str,
    root: PathBuf,
    format: CheckFormatArg,
    strict: bool,
) -> Result<ExitCode> {
    let raw = match read_input(input) {
        Ok(raw) => raw,
        Err(err) => {
            return emit_check_error(format, err);
        }
    };

    let report = match parse_report_json(&raw) {
        Ok(report) => report,
        Err(err) => {
            return emit_check_error(format, err.into());
        }
    };

    let item_count = report.items.len();
    let span_count: usize = report.items.iter().map(|i| i.spans.len()).sum();
    let call_tree_nodes = report.call_tree.as_ref().map(review_plz::CallNode::node_count);

    let resolve_opts = ResolveOptions::builder().root(root).strict(strict).build();
    match resolve_report(&report, &resolve_opts) {
        Ok(resolved) => {
            match format {
                CheckFormatArg::Plain => {
                    for warning in &resolved.warnings {
                        eprintln!("warning: {}", warning.message);
                        eprintln!("Hint: {}", warning.hint);
                    }
                    if let Some(nodes) = call_tree_nodes {
                        println!(
                            "ok: {} item(s), {} span(s), {} call-tree node(s), {} warning(s)",
                            item_count,
                            span_count,
                            nodes,
                            resolved.warnings.len()
                        );
                    } else {
                        println!(
                            "ok: {} item(s), {} span(s), {} warning(s)",
                            item_count,
                            span_count,
                            resolved.warnings.len()
                        );
                    }
                }
                CheckFormatArg::Json => {
                    let payload = CheckJsonOutput {
                        ok: true,
                        items: item_count,
                        spans: span_count,
                        call_tree_nodes,
                        warnings: resolved.warnings,
                        error: None,
                    };
                    println!("{}", serde_json::to_string_pretty(&payload)?);
                }
            }
            Ok(ExitCode::SUCCESS)
        }
        Err(err) => emit_check_error(format, err.into()),
    }
}

fn emit_check_error(format: CheckFormatArg, err: anyhow::Error) -> Result<ExitCode> {
    match format {
        CheckFormatArg::Plain => Err(err),
        CheckFormatArg::Json => {
            let payload = CheckJsonOutput {
                ok: false,
                items: 0,
                spans: 0,
                call_tree_nodes: None,
                warnings: Vec::new(),
                error: Some(CheckJsonError {
                    message: err.to_string(),
                    hint: extract_hint(&err),
                }),
            };
            println!("{}", serde_json::to_string_pretty(&payload)?);
            Ok(ExitCode::from(1))
        }
    }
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

fn read_input(input: &str) -> Result<String> {
    if input == "-" {
        let mut buf = String::new();
        io::stdin()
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

fn extract_hint(err: &anyhow::Error) -> Option<String> {
    if let Some(review_err) = err.downcast_ref::<ReviewError>() {
        return review_err.hint();
    }
    if let Some(cli_err) = err.downcast_ref::<CliInputError>() {
        return Some(cli_err.hint().to_string());
    }
    None
}
