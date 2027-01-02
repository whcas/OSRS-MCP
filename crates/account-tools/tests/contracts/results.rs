//! Whole successful results, and every spelling of the arguments that gives
//! each one, including lenient ones the schema does not advertise.
//!
//! Two values depend on when the file is read. `read_at` must fall between the
//! clock samples taken around the call, and `seconds_since_last_change` must
//! be the whole seconds from `exported_at` to it. Those checked values are
//! then put into the expected result, so everything else, including the text,
//! is compared exactly.

use std::error::Error;

use jiff::Timestamp;
use mcp_tool_contract_testkit::{Client, VERSIONS, negotiated, success, wire_result};
use rmcp::model::ProtocolVersion;
use serde_json::{Value, json};

use super::{Directories, Sources, connect};

const EXPORTER_MEANING: &str = "Time of the last change to the exported data. It is not when this \
    file was read and does not show whether the player is online.";
const DATA_SYNC_MEANING: &str = "Time the plugin last wrote progress.json. It is not when this \
    file was read and does not show whether the player is online.";

/// `result` with the timing fields of a file read by the Character Exporter.
/// The two clock-dependent fields are filled in by [`assert_results`].
fn exporter(plugin_version: Option<&str>, result: Value) -> Value {
    observed(
        "2026-01-01T12:00:00Z",
        EXPORTER_MEANING,
        plugin_version,
        result,
    )
}

/// As [`exporter`], for `progress.json`.
fn data_sync(result: Value) -> Value {
    observed("2026-11-03T18:04:12.345Z", DATA_SYNC_MEANING, None, result)
}

fn observed(
    exported_at: &str,
    meaning: &str,
    plugin_version: Option<&str>,
    result: Value,
) -> Value {
    let timing = json!({
        "exported_at": { "text": exported_at, "utc": exported_at },
        "exported_at_meaning": meaning,
        "read_at": null,
        "seconds_since_last_change": null,
        "exported_at_in_future": false,
        "plugin_version": plugin_version,
        "plugin_version_suppressed": false,
    });
    merged(result, &timing)
}

/// `result` with the fields of the object `more`. A result or `more` of another
/// shape is left for the whole-result comparison to reject.
fn merged(mut result: Value, more: &Value) -> Value {
    for (name, value) in more.as_object().into_iter().flatten() {
        result[name.as_str()] = value.clone();
    }
    result
}

/// Calls `tool` with each of `arguments` and expects the same whole result.
async fn assert_results(
    client: &Client,
    version: &ProtocolVersion,
    tool: &'static str,
    arguments: &[Option<Value>],
    expected: &Value,
) -> Result<(), Box<dyn Error>> {
    let exported_at: Timestamp = expected["exported_at"]["utc"]
        .as_str()
        .ok_or("expected result has no exported_at")?
        .parse()?;
    for arguments in arguments {
        let before = Timestamp::now();
        let actual = wire_result(client, tool, arguments.as_ref()).await?;
        let after = Timestamp::now();

        let context = format!("{version:?} {tool} {arguments:?}");
        let read_at = actual["structuredContent"]["read_at"]
            .as_str()
            .ok_or_else(|| format!("{context}: {actual}"))?;
        let read: Timestamp = read_at.parse()?;
        assert!(before <= read && read <= after, "{context}: {read_at}");
        let mut expected = expected.clone();
        expected["read_at"] = json!(read_at);
        expected["seconds_since_last_change"] = (exported_at <= read)
            .then(|| read.duration_since(exported_at).as_secs())
            .into();
        expected["exported_at_in_future"] = json!(exported_at > read);
        assert_eq!(
            actual,
            negotiated(success(&expected.to_string())?, version),
            "{context}"
        );
    }
    Ok(())
}

/// Omitted arguments, an empty object and unknown fields are all accepted by
/// a tool that takes none.
fn ignored_arguments() -> [Option<Value>; 4] {
    [
        None,
        Some(json!({})),
        Some(json!({ "extra": 1 })),
        Some(json!({ "path": "/x", "limit": 0 })),
    ]
}

fn row(slot: u32, item_id: u32, quantity: u32, name: Option<&str>) -> Value {
    json!({
        "slot": slot,
        "item_id": item_id,
        "quantity": quantity,
        "name": name,
        "name_truncated": false,
    })
}

#[tokio::test]
async fn character_summary_reports_skills_and_ignores_arguments() {
    let directories = Directories::synthetic().unwrap();
    let expected = exporter(
        Some("0.6.0"),
        json!({
            "status": "ok",
            "skills": [
                { "name": "Attack", "name_truncated": false, "recognised": true,
                  "real_level": 5, "experience": 0 },
                { "name": "Sailing2", "name_truncated": false, "recognised": false,
                  "real_level": 3, "experience": 200 },
            ],
            "skill_count": 2,
            "skills_truncated": false,
            "warnings": [
                { "kind": "level_experience_mismatch", "skill": "Attack",
                  "recorded_level": 5, "implied_level": 1 },
                { "kind": "unknown_skill", "position": 2 },
            ],
            "warning_count": 2,
            "warnings_truncated": false,
        }),
    );

    for version in VERSIONS {
        let client = connect(directories.sources(), &version).await.unwrap();
        assert_results(
            &client,
            &version,
            "character_summary",
            &ignored_arguments(),
            &expected,
        )
        .await
        .unwrap();
        client.close().await.unwrap();
    }
}

#[tokio::test]
async fn equipment_and_inventory_are_returned_whole_and_ignore_arguments() {
    let directories = Directories::synthetic().unwrap();
    let equipment = exporter(
        None,
        json!({
            "status": "ok",
            "container": "equipment",
            "rows": [row(3, 4151, 1, Some("Abyssal whip")), row(99, 1163, 1, None)],
            "total_rows": 2,
            "snapshot_rows": 2,
            "item_filter": null,
            "offset": 0,
            "limit": 64,
            "truncated": false,
            "warnings": [{ "kind": "unknown_equipment_slot", "row": 2 }],
            "warning_count": 1,
            "warnings_truncated": false,
        }),
    );
    let inventory = exporter(
        None,
        json!({
            "status": "ok",
            "container": "inventory",
            "rows": [row(0, 995, 5, Some("Coins"))],
            "total_rows": 1,
            "snapshot_rows": 1,
            "item_filter": null,
            "offset": 0,
            "limit": 28,
            "truncated": false,
            "warnings": [],
            "warning_count": 0,
            "warnings_truncated": false,
        }),
    );

    for version in VERSIONS {
        let client = connect(directories.sources(), &version).await.unwrap();
        for (tool, expected) in [
            ("equipment_contents", &equipment),
            ("inventory_contents", &inventory),
        ] {
            assert_results(&client, &version, tool, &ignored_arguments(), expected)
                .await
                .unwrap();
        }
        client.close().await.unwrap();
    }
}

#[tokio::test]
async fn bank_contents_browses_and_filters() {
    let directories = Directories::synthetic().unwrap();
    let bank = |page: Value| {
        let expected = exporter(
            Some("0.6.0"),
            json!({
                "status": "ok",
                "container": "bank",
                "snapshot_rows": 3,
                "warnings": [{ "kind": "item_count_mismatch" }],
                "warning_count": 1,
                "warnings_truncated": false,
            }),
        );
        merged(expected, &page)
    };
    let everything = bank(json!({
        "rows": [
            row(0, 4151, 1, Some("Abyssal whip")),
            row(1, 995, 1000, None),
            row(2, 4151, 2, None),
        ],
        "total_rows": 3,
        "item_filter": null,
        "offset": 0,
        "limit": 100,
        "truncated": false,
    }));
    let filtered = bank(json!({
        "rows": [row(2, 4151, 2, None)],
        "total_rows": 2,
        "item_filter": { "requested_item_ids": [4151, 7], "unmatched_item_ids": [7] },
        "offset": 1,
        "limit": 1,
        "truncated": false,
    }));

    for version in VERSIONS {
        let client = connect(directories.sources(), &version).await.unwrap();
        let browse = [
            None,
            Some(json!({})),
            Some(json!({ "offset": null, "limit": null, "item_ids": null })),
        ];
        assert_results(&client, &version, "bank_contents", &browse, &everything)
            .await
            .unwrap();
        let filter = [
            Some(json!({ "item_ids": [4151, 7], "offset": 1, "limit": 1 })),
            // Repeated ids are ignored.
            Some(json!({ "item_ids": [4151, 4151, 7, 4151], "offset": 1, "limit": 1 })),
        ];
        assert_results(&client, &version, "bank_contents", &filter, &filtered)
            .await
            .unwrap();
        client.close().await.unwrap();
    }
}

#[tokio::test]
async fn quest_status_filters_and_pages() {
    let directories = Directories::synthetic().unwrap();
    let quest = |id: u32, name: &str, state: &str| json!({ "runelite_id": id, "name": name, "name_truncated": false, "state": state });
    let quests = |page: Value| {
        let expected = exporter(
            Some("0.6.0"),
            json!({
                "status": "ok",
                "counts": { "recorded": 3, "finished": 1, "in_progress": 1, "not_started": 1 },
                "warnings": [{ "kind": "summary_mismatch" }],
            }),
        );
        merged(expected, &page)
    };
    let everything = quests(json!({
        "quests": [
            quest(203, "Quest A", "finished"),
            quest(18, "Quest B", "in_progress"),
            quest(90, "Quest C", "not_started"),
        ],
        "matched": 3,
        "offset": 0,
        "limit": 100,
        "truncated": false,
    }));
    let in_progress = quests(json!({
        "quests": [quest(18, "Quest B", "in_progress")],
        "matched": 1,
        "offset": 0,
        "limit": 1,
        "truncated": false,
    }));

    for version in VERSIONS {
        let client = connect(directories.sources(), &version).await.unwrap();
        let browse = [
            None,
            Some(json!({})),
            Some(json!({ "state": null, "offset": null, "limit": null })),
        ];
        assert_results(&client, &version, "quest_status", &browse, &everything)
            .await
            .unwrap();
        let filter = [
            Some(json!({ "state": "in_progress", "limit": 1 })),
            Some(json!({ "state": { "in_progress": null }, "limit": 1 })),
        ];
        assert_results(&client, &version, "quest_status", &filter, &in_progress)
            .await
            .unwrap();
        client.close().await.unwrap();
    }
}

/// A diary tier of the Character Exporter, without a task list.
fn counted_tier(tier: &str, flagged_complete: bool) -> Value {
    json!({
        "tier": tier,
        "flagged_complete": flagged_complete,
        "tasks_done": 0,
        "tasks_listed": null,
        "tasks_listed_complete": null,
        "tasks": null,
    })
}

fn area(name: &str, tiers: &[Value]) -> Value {
    json!({ "name": name, "name_truncated": false, "tiers": tiers })
}

/// `diaries.json` with the areas and paging in `page`.
fn exporter_diaries(page: &Value) -> Value {
    let expected = exporter(
        Some("0.6.0"),
        json!({
            "status": "ok",
            "source": "character_exporter",
            "counts": { "areas_recorded": 2, "tiers_recorded": 3, "tiers_flagged_complete": 2 },
            "offset": 0,
            "limit": 25,
            "truncated": false,
            "warnings": [
                { "kind": "task_count_mismatch", "area": "Alpha", "tier": "medium" },
                { "kind": "complete_with_incomplete_task", "area": "Alpha", "tier": "medium" },
            ],
            "warning_count": 2,
            "warnings_truncated": false,
        }),
    );
    merged(expected, page)
}

#[tokio::test]
async fn diary_status_reads_the_character_exporter() {
    let directories = Directories::synthetic().unwrap();
    let medium = |tasks: Value| {
        json!({
            "tier": "medium",
            "flagged_complete": true,
            "tasks_done": 5,
            "tasks_listed": 2,
            "tasks_listed_complete": 1,
            "tasks": tasks,
        })
    };
    let everything = exporter_diaries(&json!({
        "areas": [
            area("Alpha", &[counted_tier("easy", true), medium(Value::Null)]),
            area("Beta", &[counted_tier("easy", false)]),
        ],
        "matched": 2,
    }));
    let named = exporter_diaries(&json!({
        "areas": [area("Alpha", &[medium(json!([
            { "name": "Task M1", "name_truncated": false, "complete": true },
            { "name": "Task M2", "name_truncated": false, "complete": false },
        ]))])],
        "matched": 1,
    }));
    let named_arguments = [
        Some(json!({ "area": "alpha", "tier": "medium", "include_tasks": true })),
        Some(json!({
            "area": "  ALPHA ",
            "tier": { "medium": null },
            "include_tasks": true,
            "source": null,
        })),
    ];

    for version in VERSIONS {
        // Without Data Sync, the exporter is the default source.
        let sources = Sources {
            export: directories.export_source(),
            ..Sources::default()
        };
        let client = connect(sources, &version).await.unwrap();
        let browse = [
            None,
            Some(json!({})),
            Some(json!({ "include_tasks": false })),
            Some(json!({
                "source": null, "area": null, "tier": null,
                "include_tasks": null, "offset": null, "limit": null,
            })),
        ];
        assert_results(&client, &version, "diary_status", &browse, &everything)
            .await
            .unwrap();
        assert_results(&client, &version, "diary_status", &named_arguments, &named)
            .await
            .unwrap();
        client.close().await.unwrap();

        // With it, the exporter is read only on request.
        let client = connect(directories.sources(), &version).await.unwrap();
        let explicit = [
            Some(json!({ "source": "character_exporter" })),
            Some(json!({ "source": { "character_exporter": null } })),
        ];
        assert_results(&client, &version, "diary_status", &explicit, &everything)
            .await
            .unwrap();
        client.close().await.unwrap();
    }
}

#[tokio::test]
async fn diary_status_reads_data_sync_by_default_when_it_is_configured() {
    let directories = Directories::synthetic().unwrap();
    let tier = |tier: &str, flagged_complete: bool, listed: u32, complete: u32| {
        json!({
            "tier": tier,
            "flagged_complete": flagged_complete,
            "tasks_done": null,
            "tasks_listed": listed,
            "tasks_listed_complete": complete,
            "tasks": null,
        })
    };
    let expected = data_sync(json!({
        "status": "ok",
        "source": "osrs_data_sync",
        "counts": { "areas_recorded": 1, "tiers_recorded": 2, "tiers_flagged_complete": 1 },
        "areas": [area("Karamja", &[tier("easy", true, 5, 5), tier("medium", false, 4, 2)])],
        "matched": 1,
        "offset": 0,
        "limit": 25,
        "truncated": false,
        "warnings": [],
        "warning_count": 0,
        "warnings_truncated": false,
    }));

    for version in VERSIONS {
        let client = connect(directories.sources(), &version).await.unwrap();
        let arguments = [
            None,
            Some(json!({})),
            Some(json!({ "source": "osrs_data_sync" })),
        ];
        assert_results(&client, &version, "diary_status", &arguments, &expected)
            .await
            .unwrap();
        client.close().await.unwrap();
    }
}

#[tokio::test]
async fn combat_achievements_resolves_ids_and_ignores_arguments() {
    let directories = Directories::synthetic().unwrap();
    let tier = |tier: &str, points: u32, completed: u32, catalogued: u32| {
        json!({
            "tier": tier,
            "points_per_task": points,
            "completed": completed,
            "catalogue_tasks": catalogued,
            "remaining": catalogued - completed,
        })
    };
    let expected = data_sync(json!({
        "status": "ok",
        "source": "osrs_data_sync",
        "completed_task_ids": 3,
        "resolved_tasks": 2,
        "points": 4,
        "points_exact": false,
        "tiers": [
            tier("easy", 1, 1, 41),
            tier("medium", 2, 0, 64),
            tier("hard", 3, 1, 89),
            tier("elite", 4, 0, 166),
            tier("master", 5, 0, 173),
            tier("grandmaster", 6, 0, 122),
        ],
        "unresolved_task_ids": [9999],
        "unresolved_count": 1,
        "unresolved_truncated": false,
        "catalogue": { "tasks": 655, "highest_task_id": 654, "retrieved": "2026-12-23" },
    }));

    for version in VERSIONS {
        let client = connect(directories.sources(), &version).await.unwrap();
        assert_results(
            &client,
            &version,
            "combat_achievements",
            &ignored_arguments(),
            &expected,
        )
        .await
        .unwrap();
        client.close().await.unwrap();
    }
}
