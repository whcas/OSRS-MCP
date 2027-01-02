//! `report_gap` calls: results, typed failures, protocol errors, disabled
//! kinds, accepted and malformed arguments, and what is written.

// As in `common`: `unreachable_pub` rejects `pub` in a test crate's module.
#![expect(
    clippy::redundant_pub_crate,
    reason = "unreachable_pub forbids plain `pub` in a test-crate module, so `pub(crate)` is the only form"
)]

use std::fs;

use jiff::Timestamp;
use mcp_tool_contract_testkit::{
    VERSIONS, check_malformed, negotiated, protocol_error, success, tool_error, wire_result,
};
use osrs_mcp::gaps::{GapReport, GapReportSource, GapStore, MAX_OPEN_REPORTS, MissingCapability};
use osrs_mcp::mcp::ServerSources;
use osrs_mcp::wiki::LocalWikiSource;
use serde_json::{Value, json};

use crate::fixture::{Config, REPORTING, Stores, connect};

const TOOL: &str = "report_gap";

const NEXT_STEPS: &str = "The report is kept in a local file for the person to review. Nothing \
was sent anywhere, no issue was filed and no Wiki page was requested. Carry on answering the \
person's question; do not report the same gap again in this task.";

const PAGE_NEXT_STEPS: &str = "The page is now a request in the local Wiki queue; nothing was \
exported, fetched or imported and no report was written. A person exports it by hand and imports \
it. Carry on answering the person's question; do not report the same gap again in this task.";

/// The failure text of a report that has no file to go to.
pub(crate) const NOT_CONFIGURED: &str = r#"{"status":"not_configured","message":"No gap report file is configured. Set OSRS_MCP_GAP_REPORTS to the file reports should be kept in; it is created if it does not exist. Carry on answering without it."}"#;

fn recorded(kind: &str, is_new: bool, times: u64) -> Value {
    success(&format!(
        r#"{{"is_new":{is_new},"kind":"{kind}","next_steps":{},"status":"ok","times_reported":{times}}}"#,
        json!(NEXT_STEPS),
    )).unwrap()
}

fn queued(title: &str) -> Value {
    queued_for("Example Wiki", "https://wiki.example/w/Main_Page", title)
}

fn queued_for(site: &str, base: &str, title: &str) -> Value {
    success(&format!(
        r#"{{"kind":"missing_page","next_steps":{},"requested_page":{},"source":{{"base_url":{},"site_name":{}}},"status":"ok"}}"#,
        json!(PAGE_NEXT_STEPS),
        json!(title),
        json!(base),
        json!(site),
    )).unwrap()
}

/// A typed failure: its JSON text, in the order the fields are serialised.
fn failure(status: &str, message: &str) -> Value {
    tool_error(&format!(
        r#"{{"status":"{status}","message":{}}}"#,
        json!(message)
    ))
}

/// A gap report failure, whose message always says to carry on.
fn gap_failure(status: &str, message: &str) -> Value {
    failure(status, &format!("{message} Carry on answering without it."))
}

fn capability(needed: &str) -> Value {
    json!({ "kind": "missing_capability", "task": "task", "needed": needed })
}

fn retrieval() -> Value {
    json!({ "kind": "retrieval_problem", "query": "opening hours", "page": "workshop" })
}

fn missing_page(page: &str) -> Value {
    json!({ "kind": "missing_page", "page": page, "task": "a task" })
}

async fn assert_calls(stores: &Stores, config: Config, cases: &[(Value, Value)]) {
    for version in VERSIONS {
        let client = connect(stores.sources(config), &version).await;
        for (arguments, expected) in cases {
            assert_eq!(
                wire_result(&client, TOOL, Some(arguments)).await.unwrap(),
                negotiated(expected.clone(), &version),
                "{config:?} {version:?} {arguments}"
            );
        }
        client.close().await.unwrap();
    }
}

#[tokio::test]
async fn capability_and_retrieval_reports_are_counted_in_the_report_file() {
    for version in VERSIONS {
        let stores = Stores::new();
        let client = connect(stores.sources(Config::Both), &version).await;
        let cases = [
            (
                capability("Screen by volume"),
                recorded("missing_capability", true, 1),
            ),
            (
                json!({
                    "kind": "missing_capability",
                    "task": "another task",
                    "tools": ["item_prices"],
                    "needed": "  screen BY   volume ",
                }),
                recorded("missing_capability", false, 2),
            ),
            (retrieval(), recorded("retrieval_problem", true, 1)),
        ];
        for (arguments, expected) in cases {
            assert_eq!(
                wire_result(&client, TOOL, Some(&arguments)).await.unwrap(),
                negotiated(expected, &version),
                "{version:?} {arguments}"
            );
        }

        assert_eq!(stores.reported().len(), 2);
        assert!(!stores.queue().exists());
        client.close().await.unwrap();
    }
}

#[tokio::test]
async fn missing_pages_are_queued_and_no_report_is_written() {
    for version in VERSIONS {
        let stores = Stores::new();
        let client = connect(stores.sources(Config::Both), &version).await;
        let cases = [
            ("fairy_rings", "Fairy rings"),
            ("Shed", "Garden shed"),
            ("Shed plans", "Garden shed"),
            ("garden_shed#Plans", "Garden shed"),
        ];
        for (page, title) in cases {
            assert_eq!(
                wire_result(&client, TOOL, Some(&missing_page(page)))
                    .await
                    .unwrap(),
                negotiated(queued(title), &version),
                "{version:?} {page}"
            );
        }

        let reason = vec!["reported by an agent: a task".to_owned()];
        assert_eq!(
            stores.queued(),
            [
                ("Fairy rings".to_owned(), reason.clone()),
                ("Garden shed".to_owned(), reason),
            ]
        );
        assert!(!stores.reports().exists());
        client.close().await.unwrap();
    }
}

// Two sources need `site` to choose between them, so a lookup or a request
// that ignored it would fail or reach the wrong one.
#[tokio::test]
async fn a_missing_page_is_looked_up_and_queued_at_the_named_site() {
    const SITES: [(&str, &str, &str); 2] = [
        (
            "Example Wiki",
            "https://wiki.example/w/Main_Page",
            "Fairy rings",
        ),
        (
            "Other Wiki",
            "https://other.example/w/Main_Page",
            "Spirit trees",
        ),
    ];
    for version in VERSIONS {
        let stores = Stores::empty();
        for (site, base, _) in SITES {
            stores.import_site(site, base);
        }
        let client = connect(stores.sources(Config::Queue), &version).await;
        for (site, base, title) in SITES {
            let mut arguments = missing_page(title);
            arguments["site"] = json!(site);
            assert_eq!(
                wire_result(&client, TOOL, Some(&arguments)).await.unwrap(),
                negotiated(queued_for(site, base, title), &version),
                "{version:?} {site}"
            );
        }

        let reason = vec!["reported by an agent: a task".to_owned()];
        for (site, _, title) in SITES {
            assert_eq!(
                stores.queued_for(Some(site)),
                [(title.to_owned(), reason.clone())],
                "{site}"
            );
        }
        client.close().await.unwrap();
    }
}

// Lenient decoding the schema does not advertise, but which clients can rely on.
#[tokio::test]
async fn leniently_decoded_arguments_stay_accepted() {
    let stores = Stores::new();
    stores.report("n");
    let nulls = json!({
        "kind": "missing_capability", "task": "t", "needed": "n",
        "tools": null, "query": null, "page": null, "section": null, "site": null,
    });
    let mut unit_as_map = capability("n");
    unit_as_map["kind"] = json!({ "missing_capability": null });
    let mut no_tools = capability("n");
    no_tools["tools"] = json!([]);

    for (count, arguments) in (2..).zip([nulls, unit_as_map, no_tools]) {
        let client = connect(stores.sources(Config::ReportFile), &VERSIONS[0]).await;
        assert_eq!(
            wire_result(&client, TOOL, Some(&arguments)).await.unwrap(),
            recorded("missing_capability", false, count),
            "{arguments}"
        );
        client.close().await.unwrap();
    }

    let mut page_as_map = missing_page("Fairy rings");
    page_as_map["kind"] = json!({ "missing_page": null });
    assert_calls(
        &stores,
        Config::Queue,
        &[(page_as_map, queued("Fairy rings"))],
    )
    .await;
}

// ---- typed failures ----

/// Calls the tool on a server built on `sources` and expects `expected`,
/// changing no file.
async fn assert_failure(
    stores: &Stores,
    sources: ServerSources,
    arguments: &Value,
    expected: &Value,
) {
    for version in VERSIONS {
        let client = connect(sources.clone(), &version).await;
        let before = stores.snapshot();
        assert_eq!(
            wire_result(&client, TOOL, Some(arguments)).await.unwrap(),
            negotiated(expected.clone(), &version),
            "{version:?} {arguments}"
        );
        assert_eq!(stores.snapshot(), before, "{arguments}");
        client.close().await.unwrap();
    }
}

#[tokio::test]
async fn report_file_failures_keep_their_text_and_record_nothing() {
    let newer = Stores::new();
    rusqlite::Connection::open(newer.reports())
        .unwrap()
        .pragma_update(None, "user_version", 99)
        .unwrap();
    assert_failure(
        &newer,
        newer.sources(Config::ReportFile),
        &capability("n"),
        &gap_failure(
            "reports_not_current",
            "The report file is not at a version this server can write. Nothing was recorded.",
        ),
    )
    .await;

    let unwritable = Stores::new();
    fs::create_dir(unwritable.reports()).unwrap();
    assert_failure(
        &unwritable,
        unwritable.sources(Config::ReportFile),
        &retrieval(),
        &gap_failure(
            "reports_error",
            "The report could not be recorded. Nothing was changed.",
        ),
    )
    .await;

    let full = Stores::new();
    let mut store = GapStore::open(&full.reports()).unwrap();
    for number in 0..MAX_OPEN_REPORTS {
        let report = MissingCapability::new("task", [], &format!("need {number}")).unwrap();
        store
            .record(
                &GapReport::MissingCapability(report),
                Timestamp::from_second(1).unwrap(),
            )
            .unwrap();
    }
    drop(store);
    assert_failure(
        &full,
        full.sources(Config::ReportFile),
        &capability("one more"),
        &gap_failure(
            "reports_full",
            "The report file already holds as many open reports as it may. Nothing was recorded.",
        ),
    )
    .await;
}

// A kind with no destination is not published, but calling it is still refused.
#[tokio::test]
async fn a_disabled_kind_is_refused_when_called() {
    let stores = Stores::new();
    stores.seed();

    let not_configured = tool_error(NOT_CONFIGURED);
    for arguments in [capability("n"), retrieval()] {
        assert_failure(
            &stores,
            stores.sources(Config::Queue),
            &arguments,
            &not_configured,
        )
        .await;
    }

    let disabled = failure(
        "queue_writes_disabled",
        "Wiki queue writes are disabled, so a missing page cannot be recorded. Nothing was \
         recorded. Carry on answering without it.",
    );
    assert_failure(
        &stores,
        stores.queue_writes_off(),
        &missing_page("Fairy rings"),
        &disabled,
    )
    .await;

    // Without a queue the page is still looked up, so an imported one is named.
    let no_queue = failure(
        "queue_not_configured",
        "No request queue is configured. Set OSRS_MCP_WIKI_QUEUE to the queue file this tool \
         should add to; it is created if it does not exist.",
    );
    assert_failure(
        &stores,
        stores.sources(Config::ReportFile),
        &missing_page("Fairy rings"),
        &no_queue,
    )
    .await;
    assert_failure(
        &stores,
        stores.sources(Config::ReportFile),
        &missing_page("Workshop"),
        &already_imported(),
    )
    .await;

    let no_database = ServerSources {
        gaps: stores.report_file(),
        ..ServerSources::default()
    };
    let not_configured = failure(
        "not_configured",
        "No Wiki database is configured. Set OSRS_MCP_WIKI_DB to a database built with \
         `osrs-mcp wiki import`.",
    );
    assert_failure(
        &stores,
        no_database,
        &missing_page("Fairy rings"),
        &not_configured,
    )
    .await;
}

fn already_imported() -> Value {
    failure(
        "page_already_imported",
        "The title leads to an imported page, so nothing is missing and nothing was recorded. If \
         that page lacks the answer, it is a retrieval problem, not a missing page.",
    )
}

#[tokio::test]
async fn missing_page_lookup_failures_keep_their_text_and_queue_nothing() {
    let stores = Stores::new();
    let unresolvable = failure(
        "redirect_unresolvable",
        "The redirects loop or are longer than this server follows.",
    );
    let no_page = failure(
        "redirect_unresolvable",
        "The redirect's target names no page that could be requested, so nothing was recorded.",
    );
    let unknown_site = failure(
        "unknown_site",
        "The Wiki database holds no source with that site name; wiki_status lists them.",
    );
    let mut elsewhere = missing_page("Fairy rings");
    elsewhere["site"] = json!("No such wiki");
    for (arguments, expected) in [
        (missing_page("workshop"), already_imported()),
        (missing_page("Loop A"), unresolvable),
        (missing_page("Section only"), no_page),
        (elsewhere, unknown_site),
    ] {
        assert_failure(&stores, stores.sources(Config::Both), &arguments, &expected).await;
    }

    let missing = Stores::empty();
    assert_failure(
        &missing,
        missing.sources(Config::Queue),
        &missing_page("Fairy rings"),
        &failure(
            "database_missing",
            "The configured Wiki database file does not exist.",
        ),
    )
    .await;

    let two_sites = Stores::new();
    two_sites.import_site("Other Wiki", "https://other.example/w/Main_Page");
    assert_failure(
        &two_sites,
        two_sites.sources(Config::Queue),
        &missing_page("Fairy rings"),
        &failure(
            "ambiguous_source",
            "The Wiki database holds several sources; pass `site` with the site name from \
             wiki_status.",
        ),
    )
    .await;
}

#[tokio::test]
async fn missing_page_queue_failures_keep_their_text_and_queue_nothing() {
    let newer = Stores::new();
    rusqlite::Connection::open(newer.queue())
        .unwrap()
        .pragma_update(None, "user_version", 99)
        .unwrap();
    assert_failure(
        &newer,
        newer.sources(Config::Queue),
        &missing_page("Fairy rings"),
        &failure(
            "queue_not_current",
            "The request queue file is not at a version this server can write. Nothing was \
             recorded; use a queue made by this version.",
        ),
    )
    .await;

    let unwritable = Stores::new();
    fs::create_dir(unwritable.queue()).unwrap();
    assert_failure(
        &unwritable,
        unwritable.sources(Config::Queue),
        &missing_page("Fairy rings"),
        &failure(
            "queue_error",
            "The request could not be recorded. Nothing was changed.",
        ),
    )
    .await;

    let seeded = Stores::new();
    for reason in 0..8 {
        seeded.request(&["Fairy rings"], &format!("reason {reason}"));
    }
    assert_failure(
        &seeded,
        seeded.sources(Config::Queue),
        &missing_page("Fairy rings"),
        &failure(
            "request_refused",
            "A requested page already has eight distinct reasons; reuse one of them. Nothing was \
             recorded.",
        ),
    )
    .await;
}

// ---- refused before anything is written ----

const CAPABILITY_FIELDS: &str =
    "a missing_capability report takes task, needed and tools, not query, page, section or site";
const RETRIEVAL_FIELDS: &str =
    "a retrieval_problem report takes query, page and section, not task, tools, needed or site";
const PAGE_FIELDS: &str =
    "a missing_page report takes page, task and site, not tools, needed, query or section";
const TOO_LONG: &str = "every field must be at most 200 characters";

/// `base` with `field` set to `value`.
fn with(mut base: Value, field: &str, value: Value) -> Value {
    base[field] = value;
    base
}

fn invalid_values() -> Vec<(Value, &'static str)> {
    let mut cases = missing_fields();
    cases.extend(fields_of_another_kind());
    cases.extend(absurd_lengths());
    cases.extend(bad_capability_values());
    cases.extend(bad_titles_and_sections());
    cases
}

fn missing_fields() -> Vec<(Value, &'static str)> {
    let kind = |kind: &str| json!({ "kind": kind });
    vec![
        (
            kind("missing_capability"),
            "a missing_capability report needs a task",
        ),
        (
            json!({ "kind": "missing_capability", "task": "t" }),
            "a missing_capability report needs needed",
        ),
        (
            kind("retrieval_problem"),
            "a retrieval_problem report needs a query",
        ),
        (
            json!({ "kind": "retrieval_problem", "query": "q" }),
            "a retrieval_problem report needs a page",
        ),
        (kind("missing_page"), "a missing_page report needs a page"),
        (
            json!({ "kind": "missing_page", "page": "Bank" }),
            "a missing_page report needs a task: why the page is wanted",
        ),
    ]
}

fn fields_of_another_kind() -> Vec<(Value, &'static str)> {
    let mut cases = vec![
        (with(retrieval(), "tools", json!([])), RETRIEVAL_FIELDS),
        (with(missing_page("Bank"), "tools", json!([])), PAGE_FIELDS),
    ];
    for field in ["query", "page", "section", "site"] {
        cases.push((with(capability("n"), field, json!("x")), CAPABILITY_FIELDS));
    }
    for field in ["task", "needed", "site"] {
        cases.push((with(retrieval(), field, json!("x")), RETRIEVAL_FIELDS));
    }
    for field in ["needed", "query", "section"] {
        cases.push((with(missing_page("Bank"), field, json!("x")), PAGE_FIELDS));
    }
    cases
}

/// A site that is too long, and an absurd field length, which every kind
/// refuses before anything else.
fn absurd_lengths() -> Vec<(Value, &'static str)> {
    let huge = json!("x".repeat(801));
    vec![
        (
            with(missing_page("Bank"), "site", json!("x".repeat(201))),
            "site must be at most 200 characters",
        ),
        (with(capability("n"), "page", huge.clone()), TOO_LONG),
        (with(retrieval(), "task", huge.clone()), TOO_LONG),
        (with(missing_page("Bank"), "needed", huge), TOO_LONG),
    ]
}

fn bad_capability_values() -> Vec<(Value, &'static str)> {
    let nine_tools: Vec<String> = (0..9).map(|number| format!("tool{number}")).collect();
    let long = json!("x".repeat(201));
    vec![
        (
            with(capability("n"), "task", json!("  ")),
            "the task is empty",
        ),
        (
            with(capability("n"), "task", json!("a\u{1b}b")),
            "the task holds a control character",
        ),
        (
            with(capability("n"), "task", long.clone()),
            "the task is longer than 200 characters",
        ),
        (
            with(capability("n"), "needed", json!("")),
            "the needed is empty",
        ),
        (
            with(capability("n"), "needed", long),
            "the needed is longer than 200 characters",
        ),
        (
            with(capability("n"), "tools", json!(nine_tools)),
            "at most 8 tools may be listed",
        ),
        (
            with(capability("n"), "tools", json!(["no_such_tool"])),
            "tools must name tools this server lists",
        ),
        // The tool names are checked before the text.
        (
            with(
                with(capability("n"), "task", json!("")),
                "tools",
                json!(["no_such_tool"]),
            ),
            "tools must name tools this server lists",
        ),
    ]
}

fn bad_titles_and_sections() -> Vec<(Value, &'static str)> {
    let long = json!("x".repeat(201));
    vec![
        (with(retrieval(), "query", json!(" ")), "the query is empty"),
        (
            with(retrieval(), "page", json!("Bank#Fees")),
            "invalid request title",
        ),
        (
            with(retrieval(), "page", json!("é".repeat(130))),
            "request title exceeds 255 bytes",
        ),
        (
            with(retrieval(), "section", json!("")),
            "the section is empty",
        ),
        (missing_page("#Fees"), "invalid request title"),
        (
            missing_page(&"é".repeat(130)),
            "request title exceeds 255 bytes",
        ),
        (
            with(missing_page("Bank"), "task", long),
            "the task is longer than 200 characters",
        ),
        (
            with(missing_page("Bank"), "task", json!("a\u{1b}b")),
            "the task holds a control character",
        ),
        // The page is checked before the task.
        (
            with(missing_page("a|b"), "task", json!("")),
            "invalid request title",
        ),
    ]
}

// A kind that has no destination is validated all the same.
#[tokio::test]
async fn invalid_values_are_protocol_errors_that_write_nothing() {
    let cases = invalid_values();
    let stores = Stores::new();
    for version in VERSIONS {
        for sources in [
            stores.sources(Config::ReportFile),
            stores.sources(Config::Queue),
            stores.sources(Config::Both),
            stores.queue_writes_off(),
        ] {
            let client = connect(sources, &version).await;
            let before = stores.snapshot();
            for (arguments, message) in &cases {
                assert_eq!(
                    protocol_error(&client, TOOL, Some(arguments))
                        .await
                        .unwrap(),
                    json!({ "code": -32602, "message": message }),
                    "{version:?} {arguments}"
                );
            }
            assert_eq!(stores.snapshot(), before);
            client.close().await.unwrap();
        }
    }
}

// Only the shape of these errors is pinned, not their text.
#[tokio::test]
async fn malformed_arguments_are_one_text_tool_error_that_writes_nothing() {
    let cases = [
        None,
        Some(json!({})),
        Some(json!({ "task": "t", "needed": "n" })),
        Some(json!({ "kind": null })),
        Some(json!({ "kind": 1 })),
        Some(json!({ "kind": "missing_everything" })),
        Some(json!({ "kind": { "missing_page": 1 } })),
        Some(with(capability("n"), "task", json!(7))),
        Some(with(capability("n"), "tools", json!("item_prices"))),
        Some(with(capability("n"), "tools", json!([1]))),
        Some(with(capability("n"), "extra", json!(1))),
        Some(with(missing_page("Bank"), "page", json!(["Bank"]))),
    ];
    let stores = Stores::new();
    for version in VERSIONS {
        for config in REPORTING {
            let client = connect(stores.sources(config), &version).await;
            let before = stores.snapshot();
            check_malformed(&client, TOOL, &cases).await.unwrap();
            assert_eq!(stores.snapshot(), before);
            client.close().await.unwrap();
        }
    }
}

#[tokio::test]
async fn where_it_is_not_offered_every_call_is_refused_and_writes_nothing() {
    let stores = Stores::new();
    stores.seed();
    let database = LocalWikiSource::new(stores.database());
    let unoffered = [
        stores.sources(Config::ReadOnly),
        stores.sources(Config::PageRequests),
        ServerSources {
            wiki: database,
            gaps: GapReportSource::unconfigured(),
            ..ServerSources::default()
        },
    ];
    let calls = [
        Some(capability("n")),
        Some(missing_page("Fairy rings")),
        Some(json!({})),
        None,
    ];
    for version in VERSIONS {
        for sources in &unoffered {
            let client = connect(sources.clone(), &version).await;
            let before = stores.snapshot();
            for arguments in &calls {
                assert_eq!(
                    protocol_error(&client, TOOL, arguments.as_ref())
                        .await
                        .unwrap(),
                    json!({ "code": -32602, "message": "tool not found" }),
                    "{version:?} {arguments:?}"
                );
            }
            assert_eq!(stores.snapshot(), before);
            client.close().await.unwrap();
        }
    }
}
