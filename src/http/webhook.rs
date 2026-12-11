#![cfg_attr(
    not(all(
        feature = "mandrill",
        feature = "mailjet",
        feature = "mailersend",
        feature = "mailtrap"
    )),
    allow(
        dead_code,
        reason = "the helpers serve the webhooks of the features turned on"
    )
)]

use laravel::axum::body::{Bytes, to_bytes};
use laravel::axum::extract::Request;
use laravel::axum::http::{HeaderMap, Method};
use laravel::config::Section;
use laravel::routing::Params;
use ring::{digest, hmac};
use serde_json::Value;

use crate::events::Activity;
use crate::models::webhook_event;
use crate::{MailersConfig, ProcessWebhook};

/// The largest delivery: Mandrill sends up to 1,000 events, each with its message's details.
pub(crate) const MAX_BODY: usize = 32 * 1024 * 1024;

/// `POST {MAILERS_WEBHOOK_PATH}/{service}`, outside the session and CSRF check: where a service
/// delivers its events. It checks the delivery's signature or credentials, stores each event once,
/// queues [`ProcessWebhook`] for them, and answers `200`. Set the URL in the service's dashboard:
///
/// ```no_run
/// let url = laravel::url::to("/laravel-mailers/mandrill"); // https://example.com/laravel-mailers/mandrill
/// ```
///
/// A Mailjet URL may end with the secret, `/laravel-mailers/mailjet/{secret}`. `HEAD` answers
/// `200` for a configured service, as Mandrill checks a new URL with it.
///
/// # Errors
///
/// Answers `404` for a service whose secret isn't set (or whose feature is off), `401` or `403`
/// for a delivery without the right credentials or signature, `400` for a body that isn't the
/// service's, `413` past 32 MiB, and `500` when the events can't be stored or queued, so the
/// service sends them again.
pub async fn webhook(
    Params((service, token)): Params<(String, Option<String>)>,
    config: Section<MailersConfig>,
    request: Request,
) -> laravel::Result<&'static str> {
    let (parts, body) = request.into_parts();
    let body = to_bytes(body, MAX_BODY)
        .await
        .map_err(|_| laravel::abort(413))?;
    let delivery = Delivery {
        head: parts.method == Method::HEAD,
        headers: parts.headers,
        token,
        body,
    };

    let activities = receive(&service, &config, &delivery)?;
    if !activities.is_empty() {
        let ids = webhook_event::store(&activities).await?;
        tracing::info!(service, events = ids.len(), "Received mail webhook events");
        ProcessWebhook { ids }.dispatch().await?;
    }

    Ok("OK")
}

/// Checks the delivery and reads its events, with the service's own rules.
fn receive(
    service: &str,
    config: &MailersConfig,
    delivery: &Delivery,
) -> laravel::Result<Vec<Activity>> {
    match service {
        #[cfg(feature = "mandrill")]
        "mandrill" => super::mandrill::receive(config, delivery),
        #[cfg(feature = "mailjet")]
        "mailjet" => super::mailjet::receive(config, delivery),
        #[cfg(feature = "mailersend")]
        "mailersend" => super::mailersend::receive(config, delivery),
        #[cfg(feature = "mailtrap")]
        "mailtrap" => super::mailtrap::receive(config, delivery),
        _ => {
            let _ = (config, delivery);
            Err(laravel::abort(404))
        }
    }
}

/// A delivery, read whole so a signature is checked against the bytes the service signed.
pub(crate) struct Delivery {
    pub(crate) head: bool,
    pub(crate) headers: HeaderMap,
    /// The URL's segment after the service.
    pub(crate) token: Option<String>,
    pub(crate) body: Bytes,
}

impl Delivery {
    pub(crate) fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name)?.to_str().ok()
    }

    pub(crate) fn json(&self) -> laravel::Result<Value> {
        serde_json::from_slice(&self.body).map_err(|error| malformed(&error.to_string()))
    }
}

/// The service's secret, or `404` while it isn't set: its webhook doesn't exist yet.
pub(crate) fn secret<'a>(
    secret: Option<&'a str>,
    service: &str,
    variable: &str,
) -> laravel::Result<&'a str> {
    secret.filter(|secret| !secret.is_empty()).ok_or_else(|| {
        tracing::warn!("The {service} mail webhook is off until {variable} is set");
        laravel::abort(404)
    })
}

/// The response to a delivery the service didn't sign. Nothing in it is processed.
pub(crate) fn rejected(service: &str, reason: &str) -> laravel::Error {
    tracing::warn!(service, reason, "Refused a mail webhook");
    laravel::abort(403)
}

/// The response to a body that isn't what the service sends.
pub(crate) fn malformed(reason: &str) -> laravel::Error {
    laravel::abort_with(400, format!("The webhook isn't the service's: {reason}"))
}

/// Whether `signature` is the hex HMAC-SHA256 of the body, keyed with the secret, as MailerSend
/// and Mailtrap sign. Compared in constant time.
pub(crate) fn signed_sha256_hex(secret: &str, body: &[u8], signature: &str) -> bool {
    let Some(tag) = hex(signature) else {
        return false;
    };
    let key = hmac::Key::new(hmac::HMAC_SHA256, secret.as_bytes());

    hmac::verify(&key, body, &tag).is_ok()
}

fn hex(text: &str) -> Option<Vec<u8>> {
    let text = text.trim();
    if !text.len().is_multiple_of(2) {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(text.get(i..i + 2)?, 16).ok())
        .collect()
}

/// A stable ID for an event the service gives none: the SHA-256 of its JSON with every object's
/// keys in order, so a retry of the same event has the same ID however it's laid out.
pub(crate) fn hash(event: &Value) -> String {
    fn write(value: &Value, out: &mut String) {
        match value {
            Value::Object(fields) => {
                let mut keys: Vec<&String> = fields.keys().collect();
                keys.sort();
                out.push('{');
                for (i, key) in keys.into_iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    out.push_str(&Value::from(key.as_str()).to_string());
                    out.push(':');
                    write(&fields[key], out);
                }
                out.push('}');
            }
            Value::Array(items) => {
                out.push('[');
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    write(item, out);
                }
                out.push(']');
            }
            scalar => out.push_str(&scalar.to_string()),
        }
    }
    let mut canonical = String::new();
    write(event, &mut canonical);

    digest::digest(&digest::SHA256, canonical.as_bytes())
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// A JSON value as text: strings as they are, numbers and booleans written out, `null` as none.
pub(crate) fn text(value: &Value) -> Option<String> {
    match value {
        Value::String(text) if !text.is_empty() => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        Value::Bool(boolean) => Some(boolean.to_string()),
        _ => None,
    }
}

/// An object's scalar fields as text, for metadata.
pub(crate) fn strings(value: &Value) -> std::collections::BTreeMap<String, String> {
    value
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(name, value)| Some((name.clone(), text(value)?)))
        .collect()
}

/// Leave out an event that lacks what every Laravel event carries, rather than refuse the whole
/// delivery, which the service would send again and again.
pub(crate) fn skip(service: &str, event: &str, missing: &str) -> Option<Activity> {
    tracing::warn!(
        service,
        event,
        missing,
        "Skipped a mail webhook event without its {missing}"
    );
    None
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn an_events_hash_ignores_how_its_keys_are_ordered() {
        let a =
            json!({ "event": "open", "ts": 1, "location": { "city": "Paris", "country": "FR" } });
        let b: Value = serde_json::from_str(
            r#"{"location":{"country":"FR","city":"Paris"},"ts":1,"event":"open"}"#,
        )
        .unwrap();

        assert_eq!(hash(&a), hash(&b));
        assert_ne!(hash(&a), hash(&json!({ "event": "open", "ts": 2 })));
        assert_eq!(hash(&a).len(), 64);
    }

    #[test]
    fn a_sha256_signature_is_checked_against_the_body_and_secret() {
        // `printf 'hello' | openssl dgst -sha256 -hmac secret`
        let signature = "88aab3ede8d3adf94d26ab90d3bafd4a2083070c3bcce9c014ee04a443847c0b";

        assert!(signed_sha256_hex("secret", b"hello", signature));
        assert!(signed_sha256_hex(
            "secret",
            b"hello",
            &signature.to_uppercase()
        ));
        assert!(!signed_sha256_hex("secret", b"hello!", signature));
        assert!(!signed_sha256_hex("other", b"hello", signature));
        assert!(!signed_sha256_hex("secret", b"hello", "zz"));
        assert!(!signed_sha256_hex("secret", b"hello", ""));
    }
}
