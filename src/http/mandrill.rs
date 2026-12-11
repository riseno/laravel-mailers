//! Mandrill's webhook: a form with one field, `mandrill_events`, a JSON list of up to 1,000
//! events, signed in `X-Mandrill-Signature`.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use laravel::axum::body::Body;
use laravel::time::Timestamp;
use ring::hmac;
use serde_json::Value;

use super::webhook::{Delivery, MAX_BODY, hash, malformed, rejected, secret, skip, strings, text};
use crate::events::{Activity, Kind};
use crate::{MailersConfig, Service};

pub(crate) async fn receive(
    config: &MailersConfig,
    delivery: Delivery,
    body: Body,
) -> laravel::Result<Vec<Activity>> {
    let key = secret(
        config.mandrill_webhook_key.as_deref(),
        "Mandrill",
        "MANDRILL_WEBHOOK_KEY",
    )?;
    if delivery.head {
        return Ok(Vec::new());
    }
    let delivery = delivery.read(body, MAX_BODY).await?;
    let fields: Vec<(String, String)> = url::form_urlencoded::parse(&delivery.body)
        .into_owned()
        .collect();
    // APP_URL's, not the request's host, which the client names.
    let url = config.mandrill_webhook_url.clone().unwrap_or_else(|| {
        let path = format!("{}/mandrill", config.webhook_path.trim_matches('/'));
        format!(
            "{}/{}",
            laravel::config().app.url.trim_end_matches('/'),
            path.trim_start_matches('/')
        )
    });
    let signature = delivery.header("x-mandrill-signature").unwrap_or_default();
    if !signed(key, &url, &fields, signature) {
        return Err(rejected(
            "mandrill",
            "the X-Mandrill-Signature doesn't match: check MANDRILL_WEBHOOK_KEY, and set MANDRILL_WEBHOOK_URL to the URL Mandrill has when it isn't APP_URL's",
        ));
    }

    let events = fields
        .iter()
        .find(|(name, _)| name == "mandrill_events")
        .ok_or_else(|| malformed("there's no `mandrill_events` field"))?;
    let events: Vec<Value> = serde_json::from_str(&events.1)
        .map_err(|error| malformed(&format!("`mandrill_events` isn't a JSON list: {error}")))?;

    Ok(events.iter().filter_map(activity).collect())
}

/// Whether `signature` is the base64 HMAC-SHA1 of the webhook's URL followed by each field's
/// name and value, sorted by name, keyed with the webhook's key.
fn signed(key: &str, url: &str, fields: &[(String, String)], signature: &str) -> bool {
    let Ok(tag) = STANDARD.decode(signature.trim()) else {
        return false;
    };
    let mut sorted: Vec<&(String, String)> = fields.iter().collect();
    sorted.sort_by(|a, b| a.0.cmp(&b.0));
    let mut data = url.to_owned();
    for (name, value) in sorted {
        data.push_str(name);
        data.push_str(value);
    }
    let key = hmac::Key::new(hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, key.as_bytes());

    hmac::verify(&key, data.as_bytes(), &tag).is_ok()
}

/// A message event as an activity; `send`, sync and inbound events aren't one.
fn activity(event: &Value) -> Option<Activity> {
    let name = event["event"].as_str()?;
    let kind = match name {
        "delivered" => Kind::Delivered,
        "hard_bounce" | "soft_bounce" => Kind::Bounced,
        "spam" => Kind::Complained,
        "open" => Kind::Opened,
        "click" => Kind::Clicked,
        "unsub" => Kind::Unsubscribed,
        "deferral" => Kind::Deferred,
        "reject" => Kind::Rejected,
        _ => return None,
    };
    let message = &event["msg"];
    let Some(message_id) = text(&event["_id"]).or_else(|| text(&message["_id"])) else {
        return skip("mandrill", name, "message id");
    };
    let Some(recipient) = text(&message["email"]) else {
        return skip("mandrill", name, "recipient");
    };
    // `msg` is a snapshot of the message, whose opens and state can change between retries of
    // one delivery, so the event's ID leaves it out, but for which message and recipient it is.
    let mut stable = event.clone();
    if let Some(fields) = stable.as_object_mut() {
        fields.remove("msg");
        fields.insert("_id".into(), message_id.clone().into());
        fields.insert("email".into(), recipient.clone().into());
    }
    let smtp_reply = message["smtp_events"]
        .as_array()
        .and_then(|events| events.last())
        .and_then(|last| text(&last["diag"]));

    Some(Activity {
        kind,
        service: Service::Mandrill,
        event_id: hash(&stable),
        message_id,
        recipient,
        at: event["ts"]
            .as_i64()
            .and_then(|ts| Timestamp::from_second(ts).ok())
            .unwrap_or_else(|| laravel::now().timestamp()),
        tags: message["tags"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(text)
            .collect(),
        metadata: strings(&message["metadata"]),
        reason: text(&message["diag"])
            .or_else(|| text(&message["bounce_description"]))
            .or(smtp_reply),
        hard: name == "hard_bounce",
        url: text(&event["url"]),
        payload: event.clone(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const URL: &str = "https://example.com/laravel-mailers/mandrill";

    /// Signs as Mandrill's documentation does, the PHP example in "Authenticating webhook
    /// requests".
    fn sign(key: &str, url: &str, events: &str) -> String {
        let key = hmac::Key::new(hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, key.as_bytes());
        STANDARD.encode(hmac::sign(
            &key,
            format!("{url}mandrill_events{events}").as_bytes(),
        ))
    }

    #[test]
    fn a_delivery_signed_with_the_key_and_url_is_accepted() {
        let events = r#"[{"event":"open"}]"#;
        let fields = vec![("mandrill_events".to_owned(), events.to_owned())];
        let signature = sign("webhook-key", URL, events);

        assert!(signed("webhook-key", URL, &fields, &signature));
        assert!(!signed("another-key", URL, &fields, &signature));
        assert!(!signed(
            "webhook-key",
            "http://example.com/laravel-mailers/mandrill",
            &fields,
            &signature
        ));
        let tampered = vec![(
            "mandrill_events".to_owned(),
            r#"[{"event":"click"}]"#.to_owned(),
        )];
        assert!(!signed("webhook-key", URL, &tampered, &signature));
        assert!(!signed("webhook-key", URL, &fields, "not base64!"));
    }

    #[test]
    fn every_documented_message_event_becomes_its_activity() {
        let fixture: Value =
            serde_json::from_str(include_str!("../../tests/fixtures/mandrill/events.json"))
                .unwrap();
        let activities: Vec<Activity> = fixture
            .as_array()
            .unwrap()
            .iter()
            .filter_map(activity)
            .collect();
        let kinds: Vec<(Kind, bool)> = activities
            .iter()
            .map(|activity| (activity.kind, activity.hard))
            .collect();

        assert_eq!(
            kinds,
            [
                (Kind::Delivered, false),
                (Kind::Bounced, true),
                (Kind::Bounced, false),
                (Kind::Deferred, false),
                (Kind::Opened, false),
                (Kind::Clicked, false),
                (Kind::Complained, false),
                (Kind::Unsubscribed, false),
                (Kind::Rejected, false),
            ],
            "`send` and the sync event aren't activities"
        );
        let bounced = &activities[1];
        assert_eq!(bounced.message_id, "7761633");
        assert_eq!(bounced.recipient, "foo@example.com");
        assert_eq!(
            bounced.reason.as_deref(),
            Some("smtp;550 5.1.1 The email account that you tried to reach does not exist.")
        );
        assert_eq!(bounced.tags, ["shipping"]);
        assert_eq!(bounced.metadata["order_id"], "42");
        assert_eq!(bounced.at, Timestamp::from_second(1_365_109_999).unwrap());
        assert_eq!(
            activities[5].url.as_deref(),
            Some("https://www.eiffelflowers.biz/news/ultraviolet-sale")
        );
        assert_ne!(activities[4].event_id, activities[5].event_id);
    }
}
