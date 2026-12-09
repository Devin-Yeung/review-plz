use std::fs;
use indoc::indoc;
use tempfile::TempDir;

use review_plz::{
    OutputFormat, RenderOptions, ResolveOptions, ReviewItem, ReviewReport, Severity, SpanInput,
    render_report, resolve_report,
};

fn write_fixture(dir: &TempDir, rel: &str, content: &str) {
    let path = dir.path().join(rel);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, content).unwrap();
}

#[test]
fn snapshot_cross_file_plain_diagnostic() {
    let dir = TempDir::new().unwrap();
    write_fixture(
        &dir,
        "src/parser.rs",
        indoc! {r#"
            pub fn parse_entry(tokens: &[&str]) -> Option<String> {
                let mode = "strict";
                let head = tokens.first().unwrap();
                Some(format!("{mode}:{head}"))
            }
        "#},
    );
    write_fixture(
        &dir,
        "src/api.rs",
        indoc! {r#"
            pub fn handle(tokens: &[&str]) -> Option<String> {
                // empty slice check removed in refactor
                parser::parse_entry(tokens)
            }
        "#},
    );

    let report = ReviewReport::builder()
        .title("Review: parser boundary checks")
        .summary("1 potential panic traced to caller.")
        .items(vec![
            ReviewItem::builder()
                .id("R1")
                .severity(Severity::Warning)
                .title("空输入会导致 panic")
                .message("上游已经移除了空切片校验，这里直接 unwrap 会在运行时崩溃。")
                .spans(vec![
                    SpanInput::builder()
                        .file("src/parser.rs")
                        .line(3)
                        .target("tokens.first().unwrap()")
                        .label("这里会 panic")
                        .primary(true)
                        .build(),
                    SpanInput::builder()
                        .file("src/api.rs")
                        .line(3)
                        .target("parser::parse_entry(tokens)")
                        .label("上游允许空切片传入")
                        .primary(false)
                        .build(),
                ])
                .help("改为 `let Some(head) = tokens.first() else { return None; };`")
                .build(),
        ])
        .build();

    let resolved = resolve_report(
        &report,
        &ResolveOptions::builder().root(dir.path()).build(),
    )
    .unwrap();
    let rendered = render_report(&resolved, &RenderOptions::builder().build());

    insta::assert_snapshot!(rendered);
}

#[test]
fn snapshot_same_file_gap_folding_and_multiple_spans_on_same_line() {
    let dir = TempDir::new().unwrap();
    write_fixture(
        &dir,
        "src/math.rs",
        indoc! {r#"
            pub fn total(a: i32, b: i32, c: i32, d: i32) -> i32 {
                let scale = 2;
                let sum = compute(a, b) + compute(c, d);
                let adjusted = sum * scale;
                let clamped = adjusted.max(0);
                let normalized = clamped / scale;
                let offset = 1;
                let result = normalized + offset;
                let final_val = result - offset;
                let _ = final_val;
                return sum;
            }
        "#},
    );

    let report = ReviewReport::builder()
        .items(vec![
            ReviewItem::builder()
                .severity(Severity::Suggestion)
                .title("Duplicate call and early return")
                .spans(vec![
                    SpanInput::builder()
                        .file("src/math.rs")
                        .line(3)
                        .target("compute(a, b)")
                        .label("first call")
                        .primary(true)
                        .build(),
                    SpanInput::builder()
                        .file("src/math.rs")
                        .line(3)
                        .target("compute(c, d)")
                        .label("second call on same line")
                        .primary(false)
                        .build(),
                    SpanInput::builder()
                        .file("src/math.rs")
                        .line(11)
                        .target("return sum;")
                        .label("tail expression can omit `return`")
                        .primary(false)
                        .build(),
                ])
                .context_lines(1)
                .build(),
        ])
        .build();

    let resolved = resolve_report(
        &report,
        &ResolveOptions::builder().root(dir.path()).build(),
    )
    .unwrap();
    let rendered = render_report(&resolved, &RenderOptions::builder().build());

    insta::assert_snapshot!(rendered);
}

#[test]
fn snapshot_multiline_span() {
    let dir = TempDir::new().unwrap();
    write_fixture(
        &dir,
        "src/worker.rs",
        indoc! {r#"
            async fn run(state: &Mutex<State>) {
                let guard = state.lock().unwrap();
                let id = guard.next_id();
                fetch(id).await;
                drop(guard);
            }
        "#},
    );

    let report = ReviewReport::builder()
        .items(vec![
            ReviewItem::builder()
                .id("R2")
                .severity(Severity::Error)
                .title("MutexGuard held across await point")
                .spans(vec![
                    SpanInput::builder()
                        .file("src/worker.rs")
                        .line(2)
                        .end_line(5)
                        .label("guard stays locked across `fetch(id).await`")
                        .primary(true)
                        .build(),
                ])
                .help("Drop `guard` before awaiting `fetch(id)`.")
                .build(),
        ])
        .build();

    let resolved = resolve_report(
        &report,
        &ResolveOptions::builder().root(dir.path()).build(),
    )
    .unwrap();
    let rendered = render_report(&resolved, &RenderOptions::builder().build());

    insta::assert_snapshot!(rendered);
}

#[test]
fn snapshot_cjk_and_tab_alignment() {
    let dir = TempDir::new().unwrap();
    write_fixture(
        &dir,
        "src/i18n.rs",
        &indoc! {r#"
            fn greet() {
                let msg = "你好世界"; // unwrap() 检查
                println!("{msg}");
            }
        "#}
        .replace("    ", "\t"),
    );

    let report = ReviewReport::builder()
        .items(vec![
            ReviewItem::builder()
                .severity(Severity::Note)
                .title("CJK wide characters and tab width alignment")
                .spans(vec![
                    SpanInput::builder()
                        .file("src/i18n.rs")
                        .line(2)
                        .target("你好世界")
                        .label("宽字符应精确对齐")
                        .primary(true)
                        .build(),
                    SpanInput::builder()
                        .file("src/i18n.rs")
                        .line(2)
                        .target("unwrap()")
                        .label("中文之后的 ASCII 也应精确对齐")
                        .primary(false)
                        .build(),
                ])
                .build(),
        ])
        .build();

    let resolved = resolve_report(
        &report,
        &ResolveOptions::builder().root(dir.path()).build(),
    )
    .unwrap();
    let rendered = render_report(&resolved, &RenderOptions::builder().build());

    insta::assert_snapshot!(rendered);
}

#[test]
fn snapshot_markdown_output() {
    let dir = TempDir::new().unwrap();
    write_fixture(
        &dir,
        "src/lib.rs",
        indoc! {r#"
            pub fn add(a: i32, b: i32) -> i32 {
                a + b
            }
        "#},
    );

    let report = ReviewReport::builder()
        .title("PR Review")
        .summary("Quick check on arithmetic overflow.")
        .items(vec![
            ReviewItem::builder()
                .severity(Severity::Question)
                .title("Should this use `checked_add`?")
                .spans(vec![
                    SpanInput::builder()
                        .file("src/lib.rs")
                        .line(2)
                        .target("a + b")
                        .label("wraps in release builds")
                        .build(),
                ])
                .build(),
        ])
        .build();

    let resolved = resolve_report(
        &report,
        &ResolveOptions::builder().root(dir.path()).build(),
    )
    .unwrap();
    let rendered = render_report(
        &resolved,
        &RenderOptions::builder()
            .format(OutputFormat::Markdown)
            .build(),
    );

    insta::assert_snapshot!(rendered);
}

#[test]
fn fuzzy_snap_emits_warning_and_resolves_in_non_strict_mode() {
    let dir = TempDir::new().unwrap();
    write_fixture(
        &dir,
        "src/demo.rs",
        indoc! {r#"
            fn alpha() {}
            fn beta() {
                let x = risky();
            }
        "#},
    );

    let report = ReviewReport::builder()
        .items(vec![
            ReviewItem::builder()
                .severity(Severity::Warning)
                .title("Line drifted by 2 lines")
                .spans(vec![
                    SpanInput::builder()
                        .file("src/demo.rs")
                        .line(1)
                        .target("risky()")
                        .label("snapped to line 3")
                        .build(),
                ])
                .build(),
        ])
        .build();

    let resolved = resolve_report(
        &report,
        &ResolveOptions::builder().root(dir.path()).build(),
    )
    .unwrap();

    assert_eq!(resolved.warnings.len(), 1);
    assert_eq!(resolved.warnings[0].requested_line, 1);
    assert_eq!(resolved.warnings[0].resolved_line, 3);
    assert_eq!(resolved.items[0].files[0].spans[0].start_line, 3);
}

#[test]
fn header_anchors_to_primary_span_even_when_secondary_appears_earlier() {
    let dir = TempDir::new().unwrap();
    write_fixture(
        &dir,
        "src/flow.rs",
        indoc! {r#"
            fn caller() {
                callee();
            }
            fn callee() {
                panic!();
            }
        "#},
    );

    let report = ReviewReport::builder()
        .items(vec![
            ReviewItem::builder()
                .severity(Severity::Warning)
                .title("Primary span is below secondary span")
                .spans(vec![
                    SpanInput::builder()
                        .file("src/flow.rs")
                        .line(2)
                        .target("callee()")
                        .label("caller")
                        .primary(false)
                        .build(),
                    SpanInput::builder()
                        .file("src/flow.rs")
                        .line(5)
                        .target("panic!()")
                        .label("panics here")
                        .primary(true)
                        .build(),
                ])
                .build(),
        ])
        .build();

    let resolved = resolve_report(
        &report,
        &ResolveOptions::builder().root(dir.path()).build(),
    )
    .unwrap();
    let rendered = render_report(&resolved, &RenderOptions::builder().build());

    assert!(rendered.contains("╭─[src/flow.rs:5]"));
}

#[test]
fn multiline_span_with_target_warns_or_errors_in_strict_mode() {
    let dir = TempDir::new().unwrap();
    write_fixture(&dir, "src/demo.rs", "line 1\nline 2\nline 3\n");

    let report = ReviewReport::builder()
        .items(vec![
            ReviewItem::builder()
                .title("Conflicting multiline span")
                .spans(vec![
                    SpanInput::builder()
                        .file("src/demo.rs")
                        .line(1)
                        .end_line(3)
                        .target("line 1")
                        .build(),
                ])
                .build(),
        ])
        .build();

    let non_strict = resolve_report(
        &report,
        &ResolveOptions::builder().root(dir.path()).build(),
    )
    .unwrap();
    assert_eq!(non_strict.warnings.len(), 1);
    assert!(non_strict.warnings[0].message.contains("ignores `target`"));

    let strict = resolve_report(
        &report,
        &ResolveOptions::builder()
            .root(dir.path())
            .strict(true)
            .build(),
    );
    assert!(matches!(
        strict,
        Err(review_plz::ReviewError::ConflictingMultilineSpan { .. })
    ));
}
