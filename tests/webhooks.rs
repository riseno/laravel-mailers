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
    use common::{MANDRILL_WEBHOOK_KEY, cluster_with, mandrill_delivery};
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

    #[tokio::test]
    async fn one_event_may_carry_the_secret_in_its_url_instead() {
        let cluster = cluster(1).await;
        let bounce = json_fixture("mailjet/events.json")[3].to_string();

        cluster
            .app()
            .post(format!("/laravel-mailers/mailjet/{MAILJET_WEBHOOK_SECRET}"))
            .body(bounce.clone())
            .await
            .assert_ok();
        assert_eq!(kinds(&cluster).await, ["bounced"]);

        cluster
            .app()
            .post("/laravel-mailers/mailjet/guess")
            .body(bounce.clone())
            .await
            .assert_forbidden();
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
            .body(bounce)
            .await
            .assert_unauthorized();
        assert_eq!(cluster.stored().await, 1);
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
}

#[cfg(feature = "mailtrap")]
mod mailtrap {
    use common::{MAILTRAP_WEBHOOK_SECRET, sha256_signature};
    use laravel::queue;
    use laravel::testing::TestResponse;
    use laravel::time::ToSpan;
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
        let cluster = cluster(1).await;
        let body = common::fixture("mailtrap/events.json");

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
}
