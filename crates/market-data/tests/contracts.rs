//! The public contract of `market-data` that needs no server: what a caller can
//! ask for, how answers are ranked and assessed, and the text of failures. The
//! client's requests and parsing are tested beside their code, because only the
//! crate can point a client at a loopback server.

use std::time::Duration;

use market_data::{
    ClientConfig, ConfigError, DEFAULT_LIMIT, DEFAULT_MAX_AGE_SECONDS, Endpoint, Freshness,
    HARDCORE_BASE_URL, HardcoreClient, ItemInfo, ItemQuery, LatestPrices, MAX_AGE_SECONDS,
    MAX_LIMIT, MarketDataError, MatchKind, MaxAge, ObservationAge, QueryError, ResultLimit,
    TimedPrice, TransportKind, assess_latest, classify_age, search,
};
use osrs_types::{ItemId, Price, UnixSeconds};

fn item(id: u32, name: &str) -> ItemInfo {
    ItemInfo {
        id: ItemId(id),
        name: name.to_owned(),
        members: None,
        buy_limit: None,
        value: None,
        low_alchemy: None,
        high_alchemy: None,
    }
}

#[test]
fn only_the_hardcore_endpoint_set_is_named() {
    assert_eq!(
        HARDCORE_BASE_URL,
        "https://prices.runescape.wiki/api/v2/osrs-hc/"
    );
}

#[test]
fn a_blank_user_agent_is_refused_with_fixed_text() {
    let error = HardcoreClient::new(ClientConfig {
        user_agent: " ".to_owned(),
        ..ClientConfig::default()
    })
    .map(drop)
    .unwrap_err();

    assert_eq!(error, ConfigError::BlankUserAgent);
    assert_eq!(error.to_string(), "user agent must not be blank");
}

// A server keeps these futures across threads.
#[test]
fn queries_are_send_and_make_no_request_until_awaited() {
    fn send<T: Send>(_: &T) {}
    let client = HardcoreClient::new(ClientConfig::default()).unwrap();

    send(&client.mapping());
    send(&client.latest(Some(ItemId(2))));
}

#[test]
fn a_lookup_ranks_exact_then_prefix_then_substring_and_reports_truncation() {
    // The substring match sorts first by name, so kind has to decide.
    let items = [
        item(3, "Ammo cannonball"),
        item(2, "Cannonball"),
        item(1, "Cannonball mould"),
    ];
    let query = ItemQuery::from_parts(None, Some("  CANNONBALL ")).unwrap();

    let outcome = search(&items, &query, ResultLimit::new(2).unwrap());

    let found: Vec<(u32, MatchKind)> = outcome
        .matches
        .iter()
        .map(|found| (found.item.id.0, found.kind))
        .collect();
    assert_eq!(
        found,
        [(2, MatchKind::ExactName), (1, MatchKind::Prefix)],
        "best first"
    );
    assert_eq!(outcome.total_matches, 3);
    assert!(outcome.truncated());
    assert!(!outcome.ambiguous);
}

#[test]
fn invalid_lookups_are_refused_before_any_data_is_needed() {
    assert_eq!(ItemQuery::from_parts(None, None), Err(QueryError::Missing));
    assert_eq!(
        ResultLimit::new(MAX_LIMIT + 1),
        Err(QueryError::LimitOutOfRange)
    );
    assert_eq!(
        ResultLimit::DEFAULT,
        ResultLimit::new(DEFAULT_LIMIT).unwrap()
    );
    assert!(MaxAge::new(MAX_AGE_SECONDS + 1).is_err());
    assert_eq!(MaxAge::DEFAULT.seconds(), DEFAULT_MAX_AGE_SECONDS);
}

#[test]
fn an_assessment_keeps_missing_zero_stale_and_future_apart() {
    let now = UnixSeconds(10_000);
    let prices = LatestPrices {
        high: Some(TimedPrice {
            price: Price(0),
            observed_at: UnixSeconds(10_500),
        }),
        low: None,
    };

    let assessment = assess_latest(Some(&prices), now, MaxAge::DEFAULT);
    let omitted = assess_latest(None, now, MaxAge::DEFAULT);

    assert!(assessment.present_in_latest);
    assert_eq!(assessment.high.map(|side| side.price), Some(Price(0)));
    assert_eq!(
        assessment.high.map(|side| side.age),
        Some(ObservationAge::Future { ahead_seconds: 500 })
    );
    assert_eq!(assessment.low, None);
    assert_eq!(assessment.crossed, None);
    assert!(!omitted.present_in_latest);
    assert_eq!(
        classify_age(UnixSeconds(1_000), now, Duration::from_secs(60)),
        Freshness::Stale { age_seconds: 9_000 }
    );
}

// Tools show these to clients as they are.
#[test]
fn failures_have_fixed_text_that_names_the_endpoint() {
    let endpoint = Endpoint::Latest;
    let cases = [
        (
            MarketDataError::Transport {
                endpoint,
                kind: TransportKind::Timeout,
            },
            "request to Hardcore latest endpoint failed: timeout",
        ),
        (
            MarketDataError::Http {
                endpoint,
                status: 429,
            },
            "Hardcore latest endpoint returned HTTP 429",
        ),
        (
            MarketDataError::Malformed {
                endpoint,
                field: Some("high"),
                reason: "required field is missing",
            },
            "Hardcore latest response was malformed: required field is missing (field `high`)",
        ),
        (
            MarketDataError::ResponseTooLarge {
                endpoint,
                limit_bytes: 1_024,
            },
            "Hardcore latest response exceeded 1024 bytes",
        ),
        (
            MarketDataError::ClockBeforeEpoch,
            "system clock is before the Unix epoch",
        ),
    ];

    for (error, text) in cases {
        assert_eq!(error.to_string(), text);
    }
}
