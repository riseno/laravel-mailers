//! Helpers for an application's tests.

use laravel::Application;
use laravel::testing::{MakesHttpRequests as _, TestRequest};
use serde_json::Value;

use crate::{MailersConfig, Service};

/// A webhook delivery of `payload` from `service`, signed as the service signs it with the
/// application's secret, to send to the application in a test:
///
/// ```no_run
/// use laravel_mailers::{Service, testing};
/// use serde_json::json;
///
/// # async fn test(app: laravel::Application) {
/// let bounce = json!({ "events": [{
///     "event": "bounce", "event_id": "b-1", "message_id": "m-1",
///     "email": "ada@example.com", "timestamp": 1_765_440_000,
/// }] });
///
/// testing::webhook(&app, Service::Mailtrap, bounce).await.assert_ok();
/// # }
/// ```
///
/// `payload` is the JSON the service sends: Mandrill's list of events, which goes in its form's
/// `mandrill_events`; Mailjet's event, or list of events; MailerSend's event; Mailtrap's
/// `{"events": [..]}`.
///
/// # Panics
///
/// Panics when the service's feature is off or its webhook secret isn't set, as its route then
/// answers 404.
#[track_caller]
pub fn webhook(app: &Application, service: Service, payload: Value) -> TestRequest {
    let config = app.config().section::<MailersConfig>();
    let request = app.post(format!(
        "{}/{service}",
        config.webhook_path.trim_end_matches('/')
    ));
    let secret = |secret: &Option<String>, variable: &str| -> String {
        secret
            .clone()
            .filter(|secret| !secret.is_empty())
            .unwrap_or_else(|| {
                panic!("set {variable} in the test's environment to sign a {service} webhook")
            })
    };
    let body = payload.to_string();
    #[allow(
        unreachable_patterns,
        reason = "a service whose feature is off has no secret to sign with"
    )]
    match service {
        #[cfg(feature = "mandrill")]
        Service::Mandrill => {
            let key = secret(&config.mandrill_webhook_key, "MANDRILL_WEBHOOK_KEY");
            let fields = [("mandrill_events".to_owned(), body)];
            let url = crate::http::mandrill::url(config, &app.config().app.url);
            request
                .header(
                    "x-mandrill-signature",
                    crate::http::mandrill::sign(&key, &url, &fields),
                )
                .form(fields)
        }
        #[cfg(feature = "mailjet")]
        Service::Mailjet => {
            use base64::Engine as _;
            use base64::engine::general_purpose::STANDARD;

            let password = secret(&config.mailjet_webhook_secret, "MAILJET_WEBHOOK_SECRET");
            request
                .header(
                    "authorization",
                    format!("Basic {}", STANDARD.encode(format!("mailjet:{password}"))),
                )
                .header("content-type", "application/json")
                .body(body)
        }
        #[cfg(feature = "mailersend")]
        Service::MailerSend => {
            let key = secret(
                &config.mailersend_webhook_secret,
                "MAILERSEND_WEBHOOK_SECRET",
            );
            request
                .header(
                    "signature",
                    crate::http::webhook::sign_sha256_hex(&key, body.as_bytes()),
                )
                .header("content-type", "application/json")
                .body(body)
        }
        #[cfg(feature = "mailtrap")]
        Service::Mailtrap => {
            let key = secret(&config.mailtrap_webhook_secret, "MAILTRAP_WEBHOOK_SECRET");
            request
                .header(
                    "mailtrap-signature",
                    crate::http::webhook::sign_sha256_hex(&key, body.as_bytes()),
                )
                .header("content-type", "application/json")
                .body(body)
        }
        _ => {
            let _ = (request, secret, body);
            panic!("turn on laravel-mailers' `{service}` feature to receive its webhooks")
        }
    }
}
