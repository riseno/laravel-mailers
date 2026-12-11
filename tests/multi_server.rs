//! Two servers on one database: a webhook delivered to both at once, as a service retries a
//! delivery it didn't see answered while the first is still being processed, is processed once.

#![cfg(any(feature = "mandrill", feature = "mailtrap"))]

mod common;

use common::cluster;
use laravel::testing::TestRequest;
use laravel::testing::prelude::*;
use serde_json::json;

/// Delivers `body` to both servers twice at the same moment, for twenty rounds of new events,
/// and checks each event reached a listener once.
async fn delivered_twice_to_each_server(
    cluster: &common::Cluster,
    deliver: impl Fn(&Application, usize) -> TestRequest,
    events_per_round: usize,
) {
    let (first, second) = (&cluster.apps[0], &cluster.apps[1]);
    for round in 0..20 {
        let (a, b, c, d) = tokio::join!(
            deliver(first, round),
            deliver(second, round),
            deliver(first, round),
            deliver(second, round),
        );
        for response in [a, b, c, d] {
            response.assert_ok();
        }
    }
    let processed = cluster.processed().await;
    let mut ids: Vec<&String> = processed.iter().map(|(_, id, _)| id).collect();
    ids.sort();
    ids.dedup();

    assert_eq!(processed.len(), 20 * events_per_round, "{processed:?}");
    assert_eq!(ids.len(), processed.len(), "an event was processed twice");
    assert_eq!(
        cluster.stored().await,
        u64::try_from(20 * events_per_round).unwrap()
    );
}

#[cfg(feature = "mailtrap")]
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn one_mailtrap_delivery_to_two_servers_at_once_is_processed_once() {
    let cluster = cluster(2).await;
    let fixture = common::json_fixture("mailtrap/events.json");

    delivered_twice_to_each_server(
        &cluster,
        |app, round| {
            let events: Vec<_> = fixture["events"]
                .as_array()
                .unwrap()
                .iter()
                .take(3)
                .enumerate()
                .map(|(i, event)| {
                    let mut event = event.clone();
                    event["event_id"] = json!(format!("event-{round:02}-{i}"));
                    event
                })
                .collect();
            let body = json!({ "events": events }).to_string();
            app.post("/laravel-mailers/mailtrap")
                .header("content-type", "application/json")
                .header(
                    "mailtrap-signature",
                    common::sha256_signature(&body, common::MAILTRAP_WEBHOOK_SECRET),
                )
                .body(body)
        },
        3,
    )
    .await;
}

#[cfg(feature = "mandrill")]
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn one_mandrill_batch_to_two_servers_at_once_is_processed_once() {
    let cluster = cluster(2).await;
    let fixture = common::json_fixture("mandrill/events.json");

    // Mandrill's events have no ID: each is known by its hash, which a retry repeats.
    delivered_twice_to_each_server(
        &cluster,
        |app, round| {
            let events: Vec<_> = fixture
                .as_array()
                .unwrap()
                .iter()
                .skip(1)
                .take(3)
                .map(|event| {
                    let mut event = event.clone();
                    event["ts"] = json!(1_765_000_000 + round);
                    event
                })
                .collect();
            let (body, signature) =
                common::mandrill_delivery(&json!(events), common::MANDRILL_WEBHOOK_KEY);
            app.post("/laravel-mailers/mandrill")
                .header("content-type", "application/x-www-form-urlencoded")
                .header("x-mandrill-signature", signature)
                .body(body)
        },
        3,
    )
    .await;
}
