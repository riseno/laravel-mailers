//! The webhook routes: each service's signed sample deliveries become their Laravel events,
//! once however often they're delivered; unsigned, mis-signed and unconfigured deliveries are
//! refused before anything is stored; and the stored events are queued and pruned.

#![cfg(any(
    feature = "mandrill",
    feature = "mailjet",
    feature = "mailersend",
    feature = "mailtrap"
))]

mod common;

use common::{cluster, json_fixture};
use laravel::testing::prelude::*;
use serde_json::json;

/// The kinds the listeners recorded, in order.
async fn kinds(cluster: &common::Cluster) -> Vec<String> {
    cluster
        .processed()
        .await
        .into_iter()
        .map(|(event, _, _)| event)
        .collect()
}

#[cfg(feature = "mandrill")]
mod mandrill {
    use common::{MANDRILL_WEBHOOK_KEY, cluster_with, mandrill_delivery, mandrill_delivery_to};
    use laravel::axum::http::Method;
    use laravel::testing::TestResponse;

    use super::*;

    async fn post(app: &Application, body: &str, signature: &str) -> TestResponse {
        app.post("/laravel-mailers/mandrill")
            .header("content-type", "application/x-www-form-urlencoded")
            .header("x-mandrill-signature", signature)
            .body(body.to_owned())
            .await
    }

    #[tokio::test]
    async fn a_signed_batch_becomes_its_events_once() {
        let cluster = cluster(1).await;
        let events = json_fixture("mandrill/events.json");
        let (body, signature) = mandrill_delivery(&events, MANDRILL_WEBHOOK_KEY);

        post(cluster.app(), &body, &signature).await.assert_ok();
        // Mandrill sends a batch again when it didn't see it answered.
        post(cluster.app(), &body, &signature).await.assert_ok();

        assert_eq!(
            kinds(&cluster).await,
            [
                "delivered",
                "bounced",
                "bounced",
                "deferred",
                "opened",
                "clicked",
                "complained",
                "unsubscribed",
                "rejected"
            ],
            "`send` and the sync event aren't events, and the retry changed nothing"
        );
        assert_eq!(cluster.stored().await, 9);
        let bounced = &cluster.events("bounced").await[0];
        assert_eq!(bounced["service"], "mandrill");
        assert_eq!(bounced["message_id"], "7761633");
        assert_eq!(bounced["recipient"], "foo@example.com");
        assert_eq!(bounced["hard"], true);
        assert_eq!(bounced["tags"], json!(["shipping"]));
        assert_eq!(bounced["metadata"], json!({ "order_id": "42" }));
        assert_eq!(bounced["payload"]["event"], "hard_bounce");
        assert_eq!(
            cluster.events("clicked").await[0]["url"],
            "https://www.eiffelflowers.biz/news/ultraviolet-sale"
        );
    }

    #[tokio::test]
    async fn only_a_delivery_signed_for_this_url_with_this_key_is_taken() {
        let cluster = cluster(1).await;
        let events = json!([json_fixture("mandrill/events.json")[2]]);

        let (body, _) = mandrill_delivery(&events, MANDRILL_WEBHOOK_KEY);
        post(cluster.app(), &body, "").await.assert_forbidden();
        let (_, other_key) = mandrill_delivery(&events, "another-key");
        post(cluster.app(), &body, &other_key)
            .await
            .assert_forbidden();
        let (_, signature) = mandrill_delivery(&events, MANDRILL_WEBHOOK_KEY);
        let tampered = body.replace("hard_bounce", "soft_bounce");
        post(cluster.app(), &tampered, &signature)
            .await
            .assert_forbidden();
        assert_eq!(cluster.stored().await, 0);

        // Mandrill checks a new URL with `HEAD`.
        cluster
            .app()
            .request(Method::HEAD, "/laravel-mailers/mandrill")
            .await
            .assert_ok();
        assert_eq!(cluster.stored().await, 0);
    }

    #[tokio::test]
    async fn a_proxy_url_is_signed_as_mandrill_has_it() {
        // Mandrill posts to the proxy's URL, which isn't APP_URL's.
        let cluster = cluster_with(
            1,
            &[
                ("APP_URL", "http://10.0.0.5:8080"),
                ("MANDRILL_WEBHOOK_URL", common::MANDRILL_WEBHOOK_URL),
            ],
        )
        .await;
        let (body, signature) =
            mandrill_delivery(&json_fixture("mandrill/events.json"), MANDRILL_WEBHOOK_KEY);

        post(cluster.app(), &body, &signature).await.assert_ok();
        assert_eq!(cluster.stored().await, 9);
    }

    /// The URL Mandrill signs is APP_URL's (or MANDRILL_WEBHOOK_URL), never one that the
    /// request's own `Host` header makes up.
    #[tokio::test]
    async fn the_signed_url_doesnt_come_from_the_requests_host() {
        let cluster = cluster(1).await;
        // The test client sends a `Host` header's request with APP_URL's scheme.
        let (body, signature) = mandrill_delivery_to(
            "https://attacker.example/laravel-mailers/mandrill",
            &json!([json_fixture("mandrill/events.json")[2]]),
            MANDRILL_WEBHOOK_KEY,
        );

        cluster
            .app()
            .post("/laravel-mailers/mandrill")
            .header("host", "attacker.example")
            .header("content-type", "application/x-www-form-urlencoded")
            .header("x-mandrill-signature", signature)
            .body(body)
            .await
            .assert_forbidden();
        assert_eq!(cluster.stored().await, 0);
    }

    /// One statement stores the batch, and an event in it twice is stored and dispatched once,
    /// on every database's `insert_or_ignore`.
    #[tokio::test]
    async fn an_event_twice_in_one_batch_is_processed_once() {
        let cluster = cluster(1).await;
        let bounce = json_fixture("mandrill/events.json")[2].clone();
        let (body, signature) =
            mandrill_delivery(&json!([bounce.clone(), bounce]), MANDRILL_WEBHOOK_KEY);

        post(cluster.app(), &body, &signature).await.assert_ok();

        assert_eq!(kinds(&cluster).await, ["bounced"]);
        assert_eq!(cluster.stored().await, 1);
    }

    #[tokio::test]
    async fn without_its_key_the_webhook_isnt_there() {
        let cluster = cluster_with(1, &[("MANDRILL_WEBHOOK_KEY", "")]).await;
        let (body, signature) =
            mandrill_delivery(&json_fixture("mandrill/events.json"), MANDRILL_WEBHOOK_KEY);

        post(cluster.app(), &body, &signature)
            .await
            .assert_not_found();
        cluster
            .app()
            .post("/laravel-mailers/sendgrid")
            .await
            .assert_not_found();
    }
}

#[cfg(feature = "mailjet")]
mod mailjet {
    use common::{MAILJET_WEBHOOK_SECRET, mailjet_authorization};

    use super::*;

    #[tokio::test]
    async fn grouped_events_with_the_secret_become_their_events_once() {
        let cluster = cluster(1).await;
        let events = common::fixture("mailjet/events.json");

        for _ in 0..2 {
            cluster
                .app()
                .post("/laravel-mailers/mailjet")
                .header("content-type", "application/json")
                .header(
                    "authorization",
                    mailjet_authorization(MAILJET_WEBHOOK_SECRET),
                )
                .body(events.clone())
                .await
                .assert_ok();
        }

        assert_eq!(
            kinds(&cluster).await,
            [
                "delivered",
                "opened",
                "clicked",
                "bounced",
                "rejected",
                "complained",
                "unsubscribed"
            ]
        );
        let delivered = &cluster.events("delivered").await[0];
        assert_eq!(delivered["message_id"], "19421777835146490");
        assert_eq!(delivered["metadata"], json!({ "order_id": "42" }));
        assert_eq!(delivered["tags"], json!(["shipping"]));
    }

    /// Mailjet signs nothing, so its secret goes as basic auth only. In the URL's path, which
    /// the framework writes on every request's log line and trace, anyone who reads the logs
    /// could forge bounces with it.
    #[tokio::test]
    async fn the_secret_is_taken_as_basic_auth_never_in_the_url() {
        let cluster = cluster(1).await;
        let bounce = json_fixture("mailjet/events.json")[3].to_string();

        cluster
            .app()
            .post(format!("/laravel-mailers/mailjet/{MAILJET_WEBHOOK_SECRET}"))
            .body(bounce.clone())
            .await
            .assert_not_found();
        cluster
            .app()
            .post("/laravel-mailers/mailjet")
            .body(bounce.clone())
            .await
            .assert_unauthorized();
        cluster
            .app()
            .post("/laravel-mailers/mailjet")
            .header("authorization", mailjet_authorization("guess"))
            .body(bounce.clone())
            .await
            .assert_unauthorized();
        assert_eq!(cluster.stored().await, 0);

        cluster
            .app()
            .post("/laravel-mailers/mailjet")
            .header(
                "authorization",
                mailjet_authorization(MAILJET_WEBHOOK_SECRET),
            )
            .body(bounce)
            .await
            .assert_ok();
        assert_eq!(kinds(&cluster).await, ["bounced"]);
    }
}

#[cfg(feature = "mailersend")]
mod mailersend {
    use common::{MAILERSEND_WEBHOOK_SECRET, sha256_signature};
    use laravel::testing::TestResponse;
    use serde_json::Value;

    use super::*;

    async fn post(app: &Application, event: &Value, secret: &str) -> TestResponse {
        let body = event.to_string();
        app.post("/laravel-mailers/mailersend")
            .header("content-type", "application/json")
            .header("signature", sha256_signature(&body, secret))
            .body(body)
            .await
    }

    #[tokio::test]
    async fn signed_events_become_their_events_once() {
        let cluster = cluster(1).await;
        let fixtures = json_fixture("mailersend/events.json");

        for name in [
            "activity.sent",
            "activity.hard_bounced",
            "activity.clicked",
            "activity.suppressed",
            "activity.hard_bounced",
        ] {
            post(cluster.app(), &fixtures[name], MAILERSEND_WEBHOOK_SECRET)
                .await
                .assert_ok();
        }

        assert_eq!(kinds(&cluster).await, ["bounced", "clicked", "rejected"]);
        let bounced = &cluster.events("bounced").await[0];
        assert_eq!(bounced["event_id"], "6892766a5b66e2daf3dc9160");
        assert_eq!(bounced["message_id"], "6892766ae78995a317577aa1");
        assert_eq!(bounced["metadata"], json!({ "order_id": "42" }));
        assert_eq!(bounced["tags"], json!(["shipping"]));
    }

    #[tokio::test]
    async fn a_delivery_without_the_signature_is_refused() {
        let cluster = cluster(1).await;
        let bounced = &json_fixture("mailersend/events.json")["activity.hard_bounced"];

        post(cluster.app(), bounced, "another-secret")
            .await
            .assert_forbidden();
        cluster
            .app()
            .post("/laravel-mailers/mailersend")
            .body(bounced.to_string())
            .await
            .assert_forbidden();
        assert_eq!(cluster.stored().await, 0);
    }

    /// MailerSend sends one event a request, so an unsigned body is read only up to what one
    /// event can be, not the 32 MiB a Mandrill batch can.
    #[tokio::test]
    async fn a_body_larger_than_one_event_isnt_read() {
        let cluster = cluster(1).await;

        cluster
            .app()
            .post("/laravel-mailers/mailersend")
            .header("signature", "0".repeat(64))
            .body(" ".repeat(2 * 1024 * 1024))
            .await
            .assert_status(413);
    }
}

#[cfg(feature = "mailtrap")]
mod mailtrap {
    use common::{MAILTRAP_WEBHOOK_SECRET, cluster_with, sha256_signature};
    use laravel::queue;
    use laravel::testing::TestResponse;
    use laravel::time::{Timestamp, ToSpan};
    use laravel_mailers::ProcessWebhook;

    use super::*;

    async fn post(app: &Application, body: &str, content_type: &str) -> TestResponse {
        app.post("/laravel-mailers/mailtrap")
            .header("content-type", content_type)
            .header(
                "mailtrap-signature",
                sha256_signature(body, MAILTRAP_WEBHOOK_SECRET),
            )
            .body(body.to_owned())
            .await
    }

    #[tokio::test]
    async fn a_signed_batch_becomes_its_events_once() {
        let cluster = cluster(1).await;
        let body = common::fixture("mailtrap/events.json");

        post(cluster.app(), &body, "application/json")
            .await
            .assert_ok();
        post(cluster.app(), &body, "application/json")
            .await
            .assert_ok();

        assert_eq!(
            kinds(&cluster).await,
            [
                "delivered",
                "bounced",
                "bounced",
                "opened",
                "clicked",
                "unsubscribed",
                "complained",
                "rejected",
                "rejected"
            ]
        );
        let soft = &cluster.events("bounced").await[1];
        assert_eq!(
            (soft["hard"].clone(), soft["reason"].clone()),
            (json!(false), json!("4.7.1 Temporary error, please retry"))
        );
    }

    #[tokio::test]
    async fn json_lines_are_read_too_and_a_bad_body_is_refused() {
        let cluster = cluster(1).await;
        let events = json_fixture("mailtrap/events.json");
        let lines: String = events["events"]
            .as_array()
            .unwrap()
            .iter()
            .take(2)
            .map(|event| format!("{event}\n"))
            .collect();

        post(cluster.app(), &lines, "application/jsonl")
            .await
            .assert_ok();
        assert_eq!(kinds(&cluster).await, ["delivered", "bounced"]);

        post(cluster.app(), "{not json", "application/jsonl")
            .await
            .assert_bad_request();
        cluster
            .app()
            .post("/laravel-mailers/mailtrap")
            .header("mailtrap-signature", "0".repeat(64))
            .body(lines)
            .await
            .assert_forbidden();
    }

    #[tokio::test]
    async fn the_events_are_queued_for_a_worker_and_pruned_once_processed() {
        let cluster = cluster_with(1, &[("MAILERS_WEBHOOK_RETENTION_DAYS", "7")]).await;
        let body = common::fixture("mailtrap/events.json");
        // An hour after the fixture's events.
        cluster
            .app()
            .travel_to(Timestamp::from_second(1_728_673_300).unwrap());

        let queued = cluster.run(async || queue::fake()).await;
        post(cluster.app(), &body, "application/json")
            .await
            .assert_ok();
        queued.assert_pushed_where::<ProcessWebhook>(|job| {
            job.ids.len() == 9 && job.ids[1] == "mailtrap:bede7236-2284-43d6-a953-1fdcafd0fdbc"
        });
        assert!(
            kinds(&cluster).await.is_empty(),
            "nothing is dispatched until the job runs"
        );
        drop(queued);

        // The retry finds the events stored but not processed, and processes them.
        post(cluster.app(), &body, "application/json")
            .await
            .assert_ok();
        assert_eq!(kinds(&cluster).await.len(), 9);
        assert_eq!(cluster.stored().await, 9);

        cluster
            .app()
            .command("mailers:prune")
            .await
            .assert_successful();
        assert_eq!(
            cluster.stored().await,
            9,
            "kept for a week, to recognize retries"
        );
        cluster.app().travel(8.days());
        cluster
            .app()
            .command("mailers:prune")
            .await
            .assert_successful();
        assert_eq!(cluster.stored().await, 0);
    }

    /// No service's signature carries a time, so a delivery captured once verifies forever, and
    /// only its stored events made it a repeat. Once they're pruned, its events are older than
    /// the retention, which the route refuses.
    #[tokio::test]
    async fn a_delivery_replayed_after_its_events_are_pruned_isnt_processed_again() {
        let cluster = cluster_with(1, &[("MAILERS_WEBHOOK_RETENTION_DAYS", "7")]).await;
        let now = Timestamp::from_second(1_765_000_000).unwrap();
        cluster.app().travel_to(now);
        let event = |id: &str, at: Timestamp| json!({ "event": "bounce", "message_id": "m1", "email": "ada@example.com", "timestamp": at.as_second(), "event_id": id });
        let body = json!({ "events": [event("e1", now)] }).to_string();
        let late =
            json!({ "events": [event("e2", now.checked_sub(144.hours()).unwrap())] }).to_string();

        post(cluster.app(), &body, "application/json")
            .await
            .assert_ok();
        post(cluster.app(), &late, "application/json")
            .await
            .assert_ok();
        assert_eq!(
            kinds(&cluster).await,
            ["bounced", "bounced"],
            "a retry days late is taken"
        );

        cluster.app().travel(8.days());
        cluster
            .app()
            .command("mailers:prune")
            .await
            .assert_successful();
        assert_eq!(cluster.stored().await, 0);
        post(cluster.app(), &body, "application/json")
            .await
            .assert_ok();

        assert_eq!(
            kinds(&cluster).await,
            ["bounced", "bounced"],
            "the replay changed nothing"
        );
        assert_eq!(cluster.stored().await, 0);
    }
}

/// An application's own webhook test, as the README shows: `testing::webhook` signs each
/// service's documented delivery with the application's secret, as the service would.
#[tokio::test]
async fn testing_webhook_signs_a_delivery_as_its_service_does() {
    use laravel_mailers::{Service, testing};

    let cluster = cluster(1).await;
    let deliveries = [
        #[cfg(feature = "mandrill")]
        (Service::Mandrill, json_fixture("mandrill/events.json")),
        #[cfg(feature = "mailjet")]
        (Service::Mailjet, json_fixture("mailjet/events.json")),
        #[cfg(feature = "mailersend")]
        (
            Service::MailerSend,
            json_fixture("mailersend/events.json")["activity.hard_bounced"].clone(),
        ),
        #[cfg(feature = "mailtrap")]
        (Service::Mailtrap, json_fixture("mailtrap/events.json")),
    ];
    for (service, payload) in deliveries {
        let stored = cluster.stored().await;

        testing::webhook(cluster.app(), service, payload)
            .await
            .assert_ok();
        assert!(cluster.stored().await > stored, "{service}");
    }
}

/// Settings that would drop the services' retries, or let anyone guess the way in, stop the
/// application with what to set, and never show a secret.
#[tokio::test]
async fn unsafe_webhook_settings_stop_the_application() {
    let error = common::builder(&[("MAILERS_WEBHOOK_RETENTION_DAYS", "0")])
        .try_create()
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("`MAILERS_WEBHOOK_RETENTION_DAYS` is set to `0`, which is invalid: keep events at least 4 days"),
        "{error}"
    );
    #[cfg(feature = "mandrill")]
    {
        let error = common::builder(&[("MANDRILL_WEBHOOK_URL", "not a url")])
            .try_create()
            .unwrap_err()
            .to_string();
        assert!(error.contains("exactly as Mandrill has it"), "{error}");
    }
    #[cfg(feature = "mailjet")]
    {
        let error = common::app(&[("MAILJET_WEBHOOK_SECRET", "short-secret")])
            .boot()
            .await
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("MAILJET_WEBHOOK_SECRET is shorter than 32 characters"),
            "{error}"
        );
        assert!(!error.contains("short-secret"), "{error}");
    }
}
