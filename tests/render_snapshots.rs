use std::fs;
use indoc::indoc;
use tempfile::TempDir;

use review_plz::{
    CallNode, CallNodeKind, OutputFormat, ResolveOptions, ReviewError, ReviewItem, ReviewReport,
    Severity, SpanInput, render_report, resolve_report,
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
    let rendered = render_report(&resolved, OutputFormat::default());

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
    let rendered = render_report(&resolved, OutputFormat::default());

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
    let rendered = render_report(&resolved, OutputFormat::default());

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
    let rendered = render_report(&resolved, OutputFormat::default());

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
    let rendered = render_report(&resolved, OutputFormat::Markdown);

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

    assert_eq!(resolved.warnings().len(), 1);
    assert_eq!(resolved.warnings()[0].requested_line, 1);
    assert_eq!(resolved.warnings()[0].resolved_line, 3);

    let rendered = render_report(&resolved, OutputFormat::default());
    assert!(rendered.contains("╭─[src/demo.rs:3]"));
    assert!(rendered.contains("snapped to line 3"));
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
    let rendered = render_report(&resolved, OutputFormat::default());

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
    assert_eq!(non_strict.warnings().len(), 1);
    assert!(non_strict.warnings()[0].message.contains("ignores `target`"));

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

    let col_end_conflict = ReviewReport::builder()
        .items(vec![
            ReviewItem::builder()
                .title("Conflicting multiline col_end")
                .spans(vec![
                    SpanInput::builder()
                        .file("src/demo.rs")
                        .line(1)
                        .end_line(3)
                        .col_end(4)
                        .build(),
                ])
                .build(),
        ])
        .build();
    let strict_col_end = resolve_report(
        &col_end_conflict,
        &ResolveOptions::builder()
            .root(dir.path())
            .strict(true)
            .build(),
    );
    assert!(matches!(
        strict_col_end,
        Err(ReviewError::ConflictingMultilineSpan { .. })
    ));
}

#[test]
fn snapshot_call_tree_plain_and_markdown() {
    let dir = TempDir::new().unwrap();
    write_fixture(
        &dir,
        "src/api/checkout.rs",
        indoc! {r#"
            pub async fn checkout(&self, req: Request) -> Result<Response> {
                let key = req.header("Idempotency-Key");
                let order = self.build_order(&req)?;
                let _cart = self.check_cart_valid(&order)?;
                let _tax = self.calc_tax(&order);
                let _discount = self.apply_coupon(&order);
                let _audit = self.log_attempt(&order);
                let receipt = self.payment_gateway.charge(&order, key).await?;
                let _metrics = self.record_charge(&receipt);
                let _sync = self.prepare_sync(&order);
                let _trace = self.trace_mark(&order);
                self.order_repo.mark_paid(order.id, receipt.id).await?;
                Ok(Response::ok())
            }
        "#},
    );
    write_fixture(
        &dir,
        "src/payment/gateway.rs",
        indoc! {r#"
            pub async fn charge(&self, order: &Order, key: Option<&str>) -> Result<Receipt> {
                let req_key = key.map(str::to_string).unwrap_or_else(Uuid::new_v4);
                let payload = build_payload(order);
                let client = self.http.clone();
                let timeout = self.timeout;
                let _ = (payload, client, timeout);
                self.http.post("/charges").header("Idempotency-Key", req_key)
            }
        "#},
    );
    write_fixture(
        &dir,
        "src/repo/order.rs",
        indoc! {r#"
            pub async fn mark_paid(&self, id: OrderId, receipt: ReceiptId) -> Result<()> {
                sqlx::query("UPDATE orders SET status='paid' WHERE id=$1")
                    .bind(id)
                    .bind(receipt)
                    .execute(&self.pool)
                    .await
            }
        "#},
    );

    let report = ReviewReport::builder()
        .title("Risk Trace: checkout 超时重试可能导致重复扣款")
        .summary("Tracing idempotency key propagation from HTTP entry to Stripe and DB.")
        .call_tree(
            CallNode::builder()
                .name("OrderController::checkout")
                .item_ref("N1")
                .children(vec![
                    CallNode::builder()
                        .name("check_cart_valid")
                        .children(vec![
                            CallNode::builder()
                                .label("invalid")
                                .kind(CallNodeKind::Outcome)
                                .name("400 BadRequest")
                                .build(),
                        ])
                        .build(),
                    CallNode::builder()
                        .name("payment_gateway.charge")
                        .item_ref("N2")
                        .children(vec![
                            CallNode::builder()
                                .label("declined")
                                .kind(CallNodeKind::Outcome)
                                .name("402 PaymentRequired")
                                .build(),
                            CallNode::builder()
                                .label("approved")
                                .children(vec![
                                    CallNode::builder()
                                        .name("order_repo.mark_paid")
                                        .item_ref("N3")
                                        .children(vec![
                                            CallNode::builder()
                                                .label("db_timeout")
                                                .kind(CallNodeKind::Outcome)
                                                .name("500 (客户端重试 -> 重复扣款)")
                                                .build(),
                                        ])
                                        .build(),
                                    CallNode::builder()
                                        .kind(CallNodeKind::Concurrent)
                                        .children(vec![
                                            CallNode::builder()
                                                .kind(CallNodeKind::Effect)
                                                .name("receipt_worker.send_email")
                                                .build(),
                                            CallNode::builder()
                                                .kind(CallNodeKind::Effect)
                                                .name("analytics.record_purchase")
                                                .build(),
                                        ])
                                        .build(),
                                ])
                                .build(),
                        ])
                        .build(),
                    CallNode::builder()
                        .kind(CallNodeKind::Outcome)
                        .name("200 OK")
                        .build(),
                ])
                .build(),
        )
        .items(vec![
            ReviewItem::builder()
                .id("N1")
                .severity(Severity::Note)
                .title("OrderController::checkout")
                .context_lines(0)
                .spans(vec![
                    SpanInput::builder()
                        .file("src/api/checkout.rs")
                        .line(2)
                        .target("req.header(\"Idempotency-Key\")")
                        .label("可选 header，客户端未传时为 None")
                        .primary(false)
                        .build(),
                    SpanInput::builder()
                        .file("src/api/checkout.rs")
                        .line(8)
                        .target("self.payment_gateway.charge(&order, key)")
                        .label("---> [N2]")
                        .primary(true)
                        .build(),
                    SpanInput::builder()
                        .file("src/api/checkout.rs")
                        .line(12)
                        .target("self.order_repo.mark_paid(order.id, receipt.id)")
                        .label("---> [N3] 无事务回滚")
                        .primary(false)
                        .build(),
                ])
                .build(),
            ReviewItem::builder()
                .id("N2")
                .severity(Severity::Warning)
                .title("PaymentGateway::charge")
                .context_lines(0)
                .spans(vec![
                    SpanInput::builder()
                        .file("src/payment/gateway.rs")
                        .line(2)
                        .target("unwrap_or_else(Uuid::new_v4)")
                        .label("缺省时现造 UUID，幂等失效")
                        .primary(true)
                        .build(),
                    SpanInput::builder()
                        .file("src/payment/gateway.rs")
                        .line(7)
                        .target("req_key")
                        .label("发往 Stripe")
                        .primary(false)
                        .build(),
                ])
                .build(),
            ReviewItem::builder()
                .id("N3")
                .severity(Severity::Error)
                .title("OrderRepo::mark_paid")
                .context_lines(0)
                .spans(vec![
                    SpanInput::builder()
                        .file("src/repo/order.rs")
                        .line(2)
                        .target("\"UPDATE orders SET status='paid' WHERE id=$1\"")
                        .label("DB 超时返回 500，但 [N2] 已扣款")
                        .primary(true)
                        .build(),
                ])
                .message("若客户端未传 Idempotency-Key，DB 超时后的重试会在 [N2] 生成新 key 导致二次扣款。")
                .help("在 [N1] 强制要求或基于 order.id 派生稳定的 idempotency_key。")
                .build(),
        ])
        .build();

    let resolved = resolve_report(
        &report,
        &ResolveOptions::builder().root(dir.path()).build(),
    )
    .unwrap();

    let plain = render_report(&resolved, OutputFormat::default());
    insta::assert_snapshot!("call_tree_plain", plain);

    let markdown = render_report(&resolved, OutputFormat::Markdown);
    insta::assert_snapshot!("call_tree_markdown", markdown);
}

#[test]
fn call_tree_fan_in_deduplicates_callers_and_handles_unreferenced_parent() {
    let dir = TempDir::new().unwrap();
    write_fixture(&dir, "src/charge.rs", "fn charge() { execute(); }\n");

    let report = ReviewReport::builder()
        .call_tree(
            CallNode::builder()
                .name("entrypoint")
                .children(vec![
                    CallNode::builder()
                        .name("checkout")
                        .item_ref("N1")
                        .children(vec![
                            CallNode::builder()
                                .name("charge")
                                .item_ref("N2")
                                .build(),
                        ])
                        .build(),
                    CallNode::builder()
                        .name("retry_worker")
                        .children(vec![
                            CallNode::builder()
                                .name("charge")
                                .item_ref("N2")
                                .build(),
                        ])
                        .build(),
                ])
                .build(),
        )
        .items(vec![
            ReviewItem::builder()
                .id("N1")
                .title("checkout")
                .build(),
            ReviewItem::builder()
                .id("N2")
                .severity(Severity::Warning)
                .title("charge")
                .spans(vec![
                    SpanInput::builder()
                        .file("src/charge.rs")
                        .line(1)
                        .target("execute()")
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
    let rendered = render_report(&resolved, OutputFormat::default());

    assert!(rendered.contains("note[N1]: checkout  (called by entrypoint)"));
    assert!(rendered.contains("warning[N2]: charge  (called by [N1] checkout, retry_worker)"));
}

#[test]
fn call_tree_validation_rejects_dangling_ref_duplicate_id_and_empty_node() {
    let opts = ResolveOptions::builder().root("/nonexistent-root").build();

    let dangling = ReviewReport::builder()
        .call_tree(CallNode::builder().name("root").item_ref("N99").build())
        .items(vec![
            ReviewItem::builder()
                .id("N1")
                .title("item 1")
                .spans(vec![SpanInput::builder().file("missing.rs").line(1).build()])
                .build(),
        ])
        .build();
    let err = resolve_report(&dangling, &opts).unwrap_err();
    assert!(matches!(err, ReviewError::UnknownCallTreeRef { .. }));
    assert!(err.hint().unwrap().contains("N1"));

    let dup = ReviewReport::builder()
        .items(vec![
            ReviewItem::builder()
                .id("N1")
                .title("first")
                .spans(vec![SpanInput::builder().file("missing.rs").line(1).build()])
                .build(),
            ReviewItem::builder().id("N1").title("second").build(),
        ])
        .build();
    let err = resolve_report(&dup, &opts).unwrap_err();
    assert!(matches!(err, ReviewError::DuplicateItemId { .. }));

    let empty_step = ReviewReport::builder()
        .call_tree(CallNode::builder().build())
        .items(vec![])
        .build();
    let err = resolve_report(&empty_step, &opts).unwrap_err();
    assert!(matches!(
        err,
        ReviewError::InvalidCallNode {
            kind: CallNodeKind::Step,
            ..
        }
    ));

    let empty_outcome = ReviewReport::builder()
        .call_tree(CallNode::builder().kind(CallNodeKind::Outcome).build())
        .items(vec![])
        .build();
    let err = resolve_report(&empty_outcome, &opts).unwrap_err();
    assert!(matches!(
        err,
        ReviewError::InvalidCallNode {
            kind: CallNodeKind::Outcome,
            ..
        }
    ));

    let labeled_concurrent = ReviewReport::builder()
        .call_tree(
            CallNode::builder()
                .kind(CallNodeKind::Concurrent)
                .label("parallel")
                .build(),
        )
        .items(vec![])
        .build();
    let err = resolve_report(&labeled_concurrent, &opts).unwrap_err();
    assert!(matches!(
        err,
        ReviewError::InvalidCallNode {
            kind: CallNodeKind::Concurrent,
            ..
        }
    ));
    assert!(err.hint().unwrap().contains("omit `label`"));
}

#[test]
fn target_occurrence_selects_nth_match_and_rejects_zero() {
    let dir = TempDir::new().unwrap();
    write_fixture(&dir, "src/ops.rs", "let total = foo(a) + foo(b) + foo(c);\n");
    let opts = ResolveOptions::builder().root(dir.path()).build();

    let second = ReviewReport::builder()
        .items(vec![
            ReviewItem::builder()
                .title("Second occurrence")
                .spans(vec![
                    SpanInput::builder()
                        .file("src/ops.rs")
                        .line(1)
                        .target("foo")
                        .occurrence(2)
                        .label("second")
                        .build(),
                ])
                .build(),
        ])
        .build();
    let resolved = resolve_report(&second, &opts).unwrap();
    let rendered = render_report(&resolved, OutputFormat::default());
    let expected_indent = "let total = foo(a) + ".len();
    assert!(rendered.contains(&format!("│ {}^^^ second", " ".repeat(expected_indent))));

    let zero = ReviewReport::builder()
        .items(vec![
            ReviewItem::builder()
                .title("Zero occurrence")
                .spans(vec![
                    SpanInput::builder()
                        .file("src/ops.rs")
                        .line(1)
                        .target("foo")
                        .occurrence(0)
                        .build(),
                ])
                .build(),
        ])
        .build();
    let err = resolve_report(&zero, &opts).unwrap_err();
    assert!(matches!(err, ReviewError::InvalidOccurrence { .. }));
    assert!(err.hint().unwrap().contains("1-based"));
}

#[test]
fn empty_file_line_out_of_range_emits_clear_hint() {
    let dir = TempDir::new().unwrap();
    write_fixture(&dir, "src/empty.rs", "");
    let report = ReviewReport::builder()
        .items(vec![
            ReviewItem::builder()
                .title("Empty file span")
                .spans(vec![SpanInput::builder().file("src/empty.rs").line(1).build()])
                .build(),
        ])
        .build();

    let err = resolve_report(&report, &ResolveOptions::builder().root(dir.path()).build())
        .unwrap_err();
    assert!(matches!(
        err,
        ReviewError::LineOutOfRange { max_line: 0, .. }
    ));
    let hint = err.hint().unwrap();
    assert!(hint.contains("is empty"));
    assert!(!hint.contains("1 and 0"));
}
