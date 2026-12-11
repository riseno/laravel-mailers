//! Mailjet's webhook: one JSON event, or a list of them when "group events" is on. Mailjet signs
//! nothing, so the URL carries the secret as its basic auth password, which isn't logged.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use laravel::axum::body::Body;
use laravel::time::Timestamp;
use ring::digest;
use serde_json::Value;
use subtle::ConstantTimeEq;

use super::webhook::{Delivery, MAX_BODY, hash, secret, skip, strings, text};
use crate::events::{Activity, Kind};
use crate::{MailersConfig, Service};

pub(crate) async fn receive(
    config: &MailersConfig,
    delivery: Delivery,
    body: Body,
) -> laravel::Result<Vec<Activity>> {
    let secret = secret(
        config.mailjet_webhook_secret.as_deref(),
        "Mailjet",
        "MAILJET_WEBHOOK_SECRET",
    )?;
    authorize(secret, &delivery)?;
    if delivery.head {
        return Ok(Vec::new());
    }
    let delivery = delivery.read(body, MAX_BODY).await?;
    let events = match delivery.json()? {
        Value::Array(events) => events,
        event => vec![event],
    };

    Ok(events.iter().filter_map(activity).collect())
}

/// Checks the secret as the basic auth password, with any user name.
fn authorize(secret: &str, delivery: &Delivery) -> laravel::Result<()> {
    let password = delivery
        .header("authorization")
        .and_then(|value| value.strip_prefix("Basic "))
        .and_then(|encoded| STANDARD.decode(encoded.trim()).ok())
        .and_then(|decoded| String::from_utf8(decoded).ok())
        .and_then(|credentials| {
            credentials
                .split_once(':')
                .map(|(_, password)| password.to_owned())
        });
    if password.is_some_and(|password| same(&password, secret)) {
        return Ok(());
    }
    tracing::warn!(
        service = "mailjet",
        "Refused a mail webhook without MAILJET_WEBHOOK_SECRET as its basic auth password"
    );

    Err(laravel::abort(401).with_header("www-authenticate", "Basic realm=\"mailjet\""))
}

/// Compared as SHA-256 digests in constant time, so not even the secret's length shows.
fn same(sent: &str, expected: &str) -> bool {
    let digest = |text: &str| digest::digest(&digest::SHA256, text.as_bytes());
    digest(sent)
        .as_ref()
        .ct_eq(digest(expected).as_ref())
        .into()
}

fn activity(event: &Value) -> Option<Activity> {
    let name = event["event"].as_str()?;
    let kind = match name {
        "sent" => Kind::Delivered,
        "bounce" => Kind::Bounced,
        "spam" => Kind::Complained,
        "open" => Kind::Opened,
        "click" => Kind::Clicked,
        "unsub" => Kind::Unsubscribed,
        "blocked" => Kind::Rejected,
        _ => return None,
    };
    let Some(message_id) = text(&event["MessageID"]).or_else(|| text(&event["mj_message_id"]))
    else {
        return skip("mailjet", name, "message id");
    };
    let Some(recipient) = text(&event["email"]) else {
        return skip("mailjet", name, "recipient");
    };
    // The transport sends the email's tags as a JSON object in `EventPayload`.
    let metadata = event["Payload"]
        .as_str()
        .and_then(|payload| serde_json::from_str::<Value>(payload).ok())
        .map(|payload| strings(&payload))
        .unwrap_or_default();

    Some(Activity {
        kind,
        service: Service::Mailjet,
        event_id: hash(event),
        message_id,
        recipient,
        at: event["time"]
            .as_i64()
            .and_then(|time| Timestamp::from_second(time).ok())
            .unwrap_or_else(|| laravel::now().timestamp()),
        tags: text(&event["customcampaign"]).into_iter().collect(),
        metadata,
        reason: text(&event["error"])
            .or_else(|| text(&event["source"]))
            .or_else(|| text(&event["comment"])),
        hard: event["hard_bounce"] == true,
        url: text(&event["url"]),
        payload: event.clone(),
    })
}

#[cfg(test)]
mod tests {
    use laravel::axum::http::HeaderMap;

    use super::*;

    fn delivery(authorization: Option<&str>) -> Delivery {
        let mut headers = HeaderMap::new();
        if let Some(authorization) = authorization {
            headers.insert("authorization", authorization.parse().unwrap());
        }
        Delivery {
            head: false,
            headers,
            body: Default::default(),
        }
    }

    fn status(result: laravel::Result<()>) -> u16 {
        result.map_or_else(|error| error.status().as_u16(), |()| 200)
    }

    #[test]
    fn the_secret_is_the_basic_auth_password_with_any_user_name() {
        // `mailjet:s3cret`, `anyone:s3cret`, `mailjet:wrong` and `mailjet:s3cre`
        for (authorization, status_code) in [
            (Some("Basic bWFpbGpldDpzM2NyZXQ="), 200),
            (Some("Basic YW55b25lOnMzY3JldA=="), 200),
            (Some("Basic bWFpbGpldDp3cm9uZw=="), 401),
            (Some("Basic bWFpbGpldDpzM2NyZQ=="), 401),
            (Some("Bearer s3cret"), 401),
            (None, 401),
        ] {
            assert_eq!(
                status(authorize("s3cret", &delivery(authorization))),
                status_code,
                "{authorization:?}"
            );
        }
    }

    #[test]
    fn every_documented_event_becomes_its_activity() {
        let fixture: Value =
            serde_json::from_str(include_str!("../../tests/fixtures/mailjet/events.json")).unwrap();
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
                (Kind::Opened, false),
                (Kind::Clicked, false),
                (Kind::Bounced, true),
                (Kind::Rejected, false),
                (Kind::Complained, false),
                (Kind::Unsubscribed, false),
            ]
        );
        let sent = &activities[0];
        assert_eq!(sent.message_id, "19421777835146490");
        assert_eq!(sent.recipient, "api@mailjet.com");
        assert_eq!(sent.tags, ["shipping"]);
        assert_eq!(sent.metadata["order_id"], "42");
        assert_eq!(activities[3].reason.as_deref(), Some("user unknown"));
        assert_eq!(activities[5].reason.as_deref(), Some("JMRPP"));
        assert_eq!(activities[2].url.as_deref(), Some("https://mailjet.com"));
    }
}
