//! Mailtrap's webhook: `{"events": [..]}`, or one JSON event per line (`application/jsonl`),
//! signed in `Mailtrap-Signature`.

use laravel::axum::body::Body;
use laravel::time::Timestamp;
use serde_json::Value;

use super::webhook::{
    Delivery, MAX_BODY, malformed, rejected, secret, signed_sha256_hex, skip, strings, text,
};
use crate::events::{Activity, Kind};
use crate::{MailersConfig, Service};

pub(crate) async fn receive(
    config: &MailersConfig,
    delivery: Delivery,
    body: Body,
) -> laravel::Result<Vec<Activity>> {
    let secret = secret(
        config.mailtrap_webhook_secret.as_deref(),
        "Mailtrap",
        "MAILTRAP_WEBHOOK_SECRET",
    )?;
    if delivery.head {
        return Ok(Vec::new());
    }
    let delivery = delivery.read(body, MAX_BODY).await?;
    let signature = delivery.header("mailtrap-signature").unwrap_or_default();
    if !signed_sha256_hex(secret, &delivery.body, signature) {
        return Err(rejected(
            "mailtrap",
            "the Mailtrap-Signature doesn't match: check MAILTRAP_WEBHOOK_SECRET is the webhook's signing secret",
        ));
    }

    Ok(events(&delivery)?.iter().filter_map(activity).collect())
}

fn events(delivery: &Delivery) -> laravel::Result<Vec<Value>> {
    if let Ok(Value::Object(mut body)) = serde_json::from_slice::<Value>(&delivery.body)
        && let Some(Value::Array(events)) = body.remove("events")
    {
        return Ok(events);
    }
    let text =
        std::str::from_utf8(&delivery.body).map_err(|_| malformed("the body isn't UTF-8"))?;
    text.lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| serde_json::from_str(line).map_err(|error| malformed(&error.to_string())))
        .collect()
}

fn activity(event: &Value) -> Option<Activity> {
    let name = event["event"].as_str()?;
    let kind = match name {
        "delivery" => Kind::Delivered,
        "bounce" | "soft bounce" => Kind::Bounced,
        "spam" => Kind::Complained,
        "open" => Kind::Opened,
        "click" => Kind::Clicked,
        "unsubscribe" => Kind::Unsubscribed,
        "reject" | "suspension" => Kind::Rejected,
        _ => return None,
    };
    let Some(event_id) = text(&event["event_id"]) else {
        return skip("mailtrap", name, "event id");
    };
    let Some(message_id) = text(&event["message_id"]) else {
        return skip("mailtrap", name, "message id");
    };
    let Some(recipient) = text(&event["email"]) else {
        return skip("mailtrap", name, "recipient");
    };

    Some(Activity {
        kind,
        service: Service::Mailtrap,
        event_id,
        message_id,
        recipient,
        at: event["timestamp"]
            .as_i64()
            .and_then(|timestamp| Timestamp::from_second(timestamp).ok())
            .unwrap_or_else(|| laravel::now().timestamp()),
        tags: text(&event["category"]).into_iter().collect(),
        metadata: strings(&event["custom_variables"]),
        reason: text(&event["reason"]).or_else(|| text(&event["response"])),
        hard: name == "bounce",
        url: text(&event["url"]),
        payload: event.clone(),
    })
}

#[cfg(test)]
mod tests {
    use laravel::axum::http::HeaderMap;

    use super::*;

    fn delivery(body: &str) -> Delivery {
        Delivery {
            head: false,
            headers: HeaderMap::new(),
            body: body.to_owned().into(),
        }
    }

    #[test]
    fn every_documented_event_becomes_its_activity() {
        let body = include_str!("../../tests/fixtures/mailtrap/events.json");
        let activities: Vec<Activity> = events(&delivery(body))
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
                (Kind::Opened, false),
                (Kind::Clicked, false),
                (Kind::Unsubscribed, false),
                (Kind::Complained, false),
                (Kind::Rejected, false),
                (Kind::Rejected, false),
            ]
        );
        let bounced = &activities[1];
        assert_eq!(bounced.event_id, "bede7236-2284-43d6-a953-1fdcafd0fdbc");
        assert_eq!(bounced.message_id, "1df37d17-0286-4d8b-8edf-bc4ec5be86e6");
        assert_eq!(bounced.recipient, "receiver@example.com");
        assert_eq!(
            bounced.reason.as_deref(),
            Some("[CS01] Message rejected due to local policy")
        );
        assert_eq!(bounced.tags, ["shipping"]);
        assert_eq!(bounced.metadata["order_id"], "42");
        assert_eq!(
            activities[4].url.as_deref(),
            Some("https://example.com/track")
        );
    }

    #[test]
    fn json_lines_are_read_one_event_a_line() {
        let lines = concat!(
            r#"{"event":"delivery","message_id":"m1","email":"a@example.com","timestamp":1728669700,"event_id":"e1"}"#,
            "\n",
            r#"{"event":"open","message_id":"m1","email":"a@example.com","timestamp":1728669800,"event_id":"e2"}"#,
            "\n"
        );
        let activities: Vec<Activity> = events(&delivery(lines))
            .unwrap()
            .iter()
            .filter_map(activity)
            .collect();

        assert_eq!(activities.len(), 2);
        assert_eq!(activities[1].event_id, "e2");
        assert!(events(&delivery("{not json")).is_err());
    }
}
