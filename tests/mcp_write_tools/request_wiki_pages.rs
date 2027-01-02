//! `request_wiki_pages` calls: results, typed failures, protocol errors,
//! accepted and malformed arguments, and what is written.

use std::fs;

use mcp_tool_contract_testkit::{
    VERSIONS, check_malformed, negotiated, protocol_error, success, tool_error, wire_result,
};
use osrs_mcp::mcp::ServerSources;
use osrs_mcp::wiki::LocalWikiSource;
use serde_json::{Value, json};

use crate::fixture::{Config, Stores, connect};

const TOOL: &str = "request_wiki_pages";

const NEXT_STEPS: &str = "The titles are now requests in the local queue; nothing was exported, \
fetched or imported. `wiki_requests` lists what is waiting. A person pastes those titles into \
Special:Export on the Wiki, imports the XML with `osrs-mcp wiki import`, then runs \
`osrs-mcp wiki queue reconcile`.";

/// The whole successful result for `requested`.
fn requested(titles: &[&str]) -> Value {
    success(&format!(
        r#"{{"next_steps":{},"requested":{},"requested_count":{},"source":{{"base_url":"https://wiki.example/w/Main_Page","site_name":"Example Wiki"}},"status":"ok"}}"#,
        json!(NEXT_STEPS),
        json!(titles),
        titles.len(),
    )).unwrap()
}

/// A typed failure: its JSON text, in the order the fields are serialised.
fn failure(status: &str, message: &str) -> Value {
    tool_error(&format!(
        r#"{{"status":"{status}","message":{}}}"#,
        json!(message)
    ))
}

fn request(titles: &[&str], reason: &str) -> Value {
    json!({ "titles": titles, "reason": reason })
}

#[tokio::test]
async fn successful_results_keep_their_content_and_write_the_queue() {
    for version in VERSIONS {
        let stores = Stores::new();
        let client = connect(stores.sources(Config::PageRequests), &version).await;
        let cases = [
            (
                json!({
                    "titles": ["fairy_rings", "Dragon axe", "Fairy rings"],
                    "reason": "travel",
                    "priority": 7,
                }),
                requested(&["Fairy rings", "Dragon axe"]),
            ),
            // A repeat is listed again.
            (
                json!({ "titles": ["Fairy rings"], "reason": "quests", "site": "Example Wiki" }),
                requested(&["Fairy rings"]),
            ),
            // Absent optional fields may also be null.
            (
                json!({ "titles": ["Bank"], "reason": "needed", "priority": null, "site": null }),
                requested(&["Bank"]),
            ),
        ];
        for (arguments, expected) in cases {
            assert_eq!(
                wire_result(&client, TOOL, Some(&arguments)).await.unwrap(),
                negotiated(expected, &version),
                "{version:?} {arguments}"
            );
        }

        // Highest priority first, then by title.
        let queued = |title: &str, reasons: &[&str]| {
            (
                title.to_owned(),
                reasons.iter().map(|reason| (*reason).to_owned()).collect(),
            )
        };
        assert_eq!(
            stores.queued(),
            [
                queued("Dragon axe", &["travel"]),
                queued("Fairy rings", &["quests", "travel"]),
                queued("Bank", &["needed"]),
            ]
        );
        assert!(!stores.reports().exists());
        client.close().await.unwrap();
    }
}

const DATABASE_MISSING: &str = "The configured Wiki database file does not exist.";
const DATABASE_NOT_CURRENT: &str = "The Wiki database is not at the schema version this server \
reads. Reading never upgrades it; import into it with `osrs-mcp wiki import` or use a database \
built by this version.";
const AMBIGUOUS_SOURCE: &str = "The Wiki database holds several sources; pass `site` with the \
site name from wiki_status.";
const UNKNOWN_SITE: &str = "The Wiki database holds no source with that site name; wiki_status \
lists them.";
const QUEUE_NOT_CURRENT: &str = "The request queue file is not at a version this server can \
write. Nothing was recorded; use a queue made by this version.";
const QUEUE_ERROR: &str = "The request could not be recorded. Nothing was changed.";

/// Calls the tool on `stores` and expects `expected`, changing no file.
async fn assert_failure(stores: &Stores, arguments: &Value, expected: &Value) {
    let sources = stores.sources(Config::PageRequests);
    assert_failure_with(stores, sources, arguments, expected).await;
}

async fn assert_failure_with(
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
async fn database_failures_keep_their_text_and_write_nothing() {
    let bank = request(&["Bank"], "needed");

    let missing = Stores::empty();
    assert_failure(
        &missing,
        &bank,
        &failure("database_missing", DATABASE_MISSING),
    )
    .await;

    let empty_file = Stores::empty();
    fs::write(empty_file.database(), "").unwrap();
    assert_failure(
        &empty_file,
        &bank,
        &failure("database_not_current", DATABASE_NOT_CURRENT),
    )
    .await;

    let two_sites = Stores::new();
    two_sites.import_site("Other Wiki", "https://other.example/w/Main_Page");
    assert_failure(
        &two_sites,
        &bank,
        &failure("ambiguous_source", AMBIGUOUS_SOURCE),
    )
    .await;

    let mut unknown = bank.clone();
    unknown["site"] = json!("No such wiki");
    assert_failure(
        &Stores::new(),
        &unknown,
        &failure("unknown_site", UNKNOWN_SITE),
    )
    .await;
}

#[tokio::test]
async fn queue_failures_keep_their_text_and_record_nothing() {
    let bank = request(&["Bank"], "needed");

    let newer = Stores::new();
    rusqlite::Connection::open(newer.queue())
        .unwrap()
        .pragma_update(None, "user_version", 99)
        .unwrap();
    assert_failure(
        &newer,
        &bank,
        &failure("queue_not_current", QUEUE_NOT_CURRENT),
    )
    .await;

    let unwritable = Stores::new();
    fs::create_dir(unwritable.queue()).unwrap();
    assert_failure(&unwritable, &bank, &failure("queue_error", QUEUE_ERROR)).await;

    let seeded = Stores::new();
    for reason in 0..8 {
        seeded.request(&["Bank"], &format!("reason {reason}"));
    }
    let refused = |message: &str| {
        failure(
            "request_refused",
            &format!("{message} Nothing was recorded."),
        )
    };
    let long_in_bytes = "é".repeat(130);
    let cases = [
        (
            request(&["Axe", "a|b"], "needed"),
            "A title is empty or holds a character the queue refuses (#, brackets, |, %, a \
             backslash or a control character).",
        ),
        (
            request(&[long_in_bytes.as_str()], "needed"),
            "A title is longer than 255 bytes.",
        ),
        (
            request(&["Axe"], "two\nlines"),
            "The reason must be one non-empty line of at most 512 bytes with no control \
             characters.",
        ),
        (
            request(&["Bank"], "a ninth reason"),
            "A requested page already has eight distinct reasons; reuse one of them.",
        ),
    ];
    for (arguments, message) in cases {
        assert_failure(&seeded, &arguments, &refused(message)).await;
    }
}

// A database configured without a queue never offers the tool, so the failures
// for a missing configuration cannot be reached through it.
#[tokio::test]
async fn invalid_values_are_protocol_errors_that_write_nothing() {
    let too_many: Vec<String> = (0..26).map(|index| format!("Page {index}")).collect();
    let long = |count: usize| "é".repeat(count);
    let titles_message = "titles must hold between 1 and 25 titles";
    let cases = [
        (request(&[], "needed"), titles_message),
        (
            json!({ "titles": too_many, "reason": "needed" }),
            titles_message,
        ),
        (
            request(&[&long(256)], "needed"),
            "each title must be at most 255 characters",
        ),
        (
            request(&["Bank"], &long(513)),
            "reason must be at most 512 characters",
        ),
        (
            json!({ "titles": ["Bank"], "reason": "needed", "site": long(201) }),
            "site must be at most 200 characters",
        ),
        // The first rule broken is the one named.
        (request(&[], &long(513)), titles_message),
        (
            request(&[&long(256)], &long(513)),
            "each title must be at most 255 characters",
        ),
        (
            json!({ "titles": ["Bank"], "reason": long(513), "site": long(201) }),
            "reason must be at most 512 characters",
        ),
    ];

    let stores = Stores::new();
    let missing_database = LocalWikiSource::new(stores.path("absent.sqlite"));
    for version in VERSIONS {
        // The values are checked before the database is looked for.
        for sources in [
            stores.sources(Config::Both),
            ServerSources {
                wiki: missing_database.clone().with_queue(stores.queue()),
                ..ServerSources::default()
            },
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
        Some(json!({ "reason": "needed" })),
        Some(json!({ "titles": ["Bank"] })),
        Some(json!({ "titles": "Bank", "reason": "needed" })),
        Some(json!({ "titles": [1], "reason": "needed" })),
        Some(json!({ "titles": ["Bank"], "reason": null })),
        Some(json!({ "titles": ["Bank"], "reason": "needed", "priority": 256 })),
        Some(json!({ "titles": ["Bank"], "reason": "needed", "priority": -1 })),
        Some(json!({ "titles": ["Bank"], "reason": "needed", "priority": 7.0 })),
        Some(json!({ "titles": ["Bank"], "reason": "needed", "site": 1 })),
        Some(json!({ "titles": ["Bank"], "reason": "needed", "dismiss": true })),
    ];
    let stores = Stores::new();
    for version in VERSIONS {
        let client = connect(stores.sources(Config::Both), &version).await;
        let before = stores.snapshot();
        check_malformed(&client, TOOL, &cases).await.unwrap();
        assert_eq!(stores.snapshot(), before);
        client.close().await.unwrap();
    }
}

#[tokio::test]
async fn where_it_is_not_offered_every_call_is_refused_and_writes_nothing() {
    let stores = Stores::new();
    stores.seed();
    let unoffered = [
        stores.sources(Config::ReadOnly),
        stores.sources(Config::ReportFile),
        stores.queue_writes_off(),
    ];
    let calls = [
        Some(request(&["Axe"], "needed")),
        Some(request(&[], "needed")),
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
