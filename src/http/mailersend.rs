//! MailerSend's webhook: one JSON event per request, signed in `Signature`. Both of MailerSend's
//! payload shapes are read: `data.message_id` and `data.meta` (2025 on), and
//! `data.email.message.id` and `data.morph` (before).

use laravel::axum::body::Body;
use laravel::time::Timestamp;
use serde_json::Value;

use super::webhook::{Delivery, rejected, secret, signed_sha256_hex, skip, text};
use crate::events::{Activity, Kind};
use crate::{MailersConfig, Service};

/// The largest delivery: one event, which is a few kilobytes.
const MAX_BODY: usize = 1024 * 1024;

pub(crate) async fn receive(
    config: &MailersConfig,
    delivery: Delivery,
    body: Body,
) -> laravel::Result<Vec<Activity>> {
    let secret = secret(
        config.mailersend_webhook_secret.as_deref(),
        "MailerSend",
        "MAILERSEND_WEBHOOK_SECRET",
    )?;
    if delivery.head {
        return Ok(Vec::new());
    }
    let delivery = delivery.read(body, MAX_BODY).await?;
    let signature = delivery.header("signature").unwrap_or_default();
    if !signed_sha256_hex(secret, &delivery.body, signature) {
        return Err(rejected(
            "mailersend",
            "the Signature doesn't match: check MAILERSEND_WEBHOOK_SECRET is the webhook's signing secret",
        ));
    }

    Ok(activity(&delivery.json()?).into_iter().collect())
}

fn activity(event: &Value) -> Option<Activity> {
    let name = event["type"].as_str()?;
    let kind = match name {
        "activity.delivered" => Kind::Delivered,
        "activity.hard_bounced" | "activity.soft_bounced" => Kind::Bounced,
        "activity.spam_complaint" => Kind::Complained,
        "activity.opened" | "activity.opened_unique" => Kind::Opened,
        "activity.clicked" | "activity.clicked_unique" => Kind::Clicked,
        "activity.unsubscribed" => Kind::Unsubscribed,
        "activity.deferred" => Kind::Deferred,
        "activity.suppressed" => Kind::Rejected,
        _ => return None,
    };
    let data = &event["data"];
    let email = &data["email"];
    let Some(event_id) = text(&data["id"]) else {
        return skip("mailersend", name, "id");
    };
    let Some(message_id) = text(&data["message_id"]).or_else(|| text(&email["message"]["id"]))
    else {
        return skip("mailersend", name, "message id");
    };
    let Some(recipient) = text(&data["recipient"])
        .or_else(|| text(email))
        .or_else(|| text(&email["recipient"]["email"]))
    else {
        return skip("mailersend", name, "recipient");
    };
    // The transport sends the email's tags as `name:value` tags, as MailerSend keeps no metadata.
    let (mut tags, mut metadata) = (Vec::new(), std::collections::BTreeMap::new());
    let listed = if data["tags"].is_array() {
        &data["tags"]
    } else {
        &email["tags"]
    };
    for tag in listed.as_array().into_iter().flatten().filter_map(text) {
        match tag.split_once(':') {
            Some((name, value)) => {
                metadata.insert(name.to_owned(), value.to_owned());
            }
            None => tags.push(tag),
        }
    }
    let detail = if data["meta"].is_object() {
        &data["meta"]
    } else {
        &data["morph"]
    };
    let at = text(&data["created_at"])
        .or_else(|| text(&event["created_at"]))
        .and_then(|at| at.parse::<Timestamp>().ok())
        .unwrap_or_else(|| laravel::now().timestamp());

    Some(Activity {
        kind,
        service: Service::MailerSend,
        event_id,
        message_id,
        recipient,
        at,
        tags,
        metadata,
        reason: [
            "bounce_reason",
            "unsubscribe_reason",
            "suppression_reason",
            "readable_reason",
            "reason",
        ]
        .into_iter()
        .find_map(|field| text(&detail[field])),
        hard: name == "activity.hard_bounced",
        url: text(&detail["url"]),
        payload: event.clone(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> Value {
        let fixtures: Value =
            serde_json::from_str(include_str!("../../tests/fixtures/mailersend/events.json"))
                .unwrap();
        fixtures[name].clone()
    }

    #[test]
    fn todays_payloads_become_their_activities() {
        let bounced = activity(&fixture("activity.hard_bounced")).unwrap();
        assert_eq!((bounced.kind, bounced.hard), (Kind::Bounced, true));
        assert_eq!(bounced.event_id, "6892766a5b66e2daf3dc9160");
        assert_eq!(bounced.message_id, "6892766ae78995a317577aa1");
        assert_eq!(bounced.recipient, "test@mailersend.com");
        assert_eq!(
            bounced.reason.as_deref(),
            Some("550 5.1.1 The email account does not exist")
        );
        assert_eq!(bounced.tags, ["shipping"]);
        assert_eq!(bounced.metadata["order_id"], "42");
        assert_eq!(
            bounced.at,
            "2025-08-05T21:23:54Z".parse::<Timestamp>().unwrap()
        );

        let clicked = activity(&fixture("activity.clicked")).unwrap();
        assert_eq!(clicked.kind, Kind::Clicked);
        assert_eq!(clicked.url.as_deref(), Some("https://www.mailersend.com"));
        let suppressed = activity(&fixture("activity.suppressed")).unwrap();
        assert_eq!(
            (suppressed.kind, suppressed.reason.as_deref()),
            (Kind::Rejected, Some("blocklisted"))
        );
        assert!(activity(&fixture("activity.sent")).is_none());
    }

    #[test]
    fn the_earlier_payload_shape_still_reads() {
        let bounced = activity(&fixture("earlier activity.hard_bounced")).unwrap();

        assert_eq!((bounced.kind, bounced.hard), (Kind::Bounced, true));
        assert_eq!(bounced.event_id, "62f114f8165fe0d8db0288e5");
        assert_eq!(bounced.message_id, "62fb66bef54a112e920b5493");
        assert_eq!(bounced.recipient, "test@example.com");
        assert_eq!(
            bounced.reason.as_deref(),
            Some("Host or domain name not found")
        );
        assert_eq!(bounced.tags, ["test-tag"]);
    }
}
