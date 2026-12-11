//! Each transport's request, built from the service's documented request examples, its message
//! ID, and its errors: which a queued email retries and which it stops at. The HTTP client's
//! fake answers with the service's documented responses.

#![cfg(any(
    feature = "mandrill",
    feature = "mailjet",
    feature = "mailersend",
    feature = "mailtrap"
))]

mod common;

use laravel::http::client;
use laravel::mail::{self, Attachment, Message, SentMessage};
use laravel_mailers::{Category, Tracking, refused};
use serde_json::{Value, json};

/// A message with every field a transport maps.
fn full_message() -> Message {
    Message::new()
        .from(("shop@example.com", "Acme Shop"))
        .reply_to(("support@example.com", "Support"))
        .subject("Your order shipped")
        .html(r#"<p>Order 1042 is on its way.</p><img src="cid:logo">"#)
        .text("Order 1042 is on its way.")
        .attach(Attachment::from_bytes(b"%PDF-1.4".to_vec(), "invoice.pdf"))
        .embed(
            "logo",
            Attachment::from_bytes(b"\x89PNG".to_vec(), "logo.png"),
        )
        .header("X-Order", "1042")
        .tag("order_id", "1042")
        .with(Category::new("shipping"))
        .with(Tracking::new().opens(false).clicks(true))
}

/// Sends `message` through `mailer` to Ada, cc Charles, bcc the audit address, with the service
/// answering `response`; returns what the send returned and the one request it made.
async fn send(
    mailer: &str,
    message: Message,
    response: client::FakeResponse,
) -> (laravel::Result<SentMessage>, Option<client::Request>) {
    let http = client::fake().with("*", response).prevent_stray_requests();
    let sent = mail::mailer(mailer)
        .to(("ada@example.com", "Ada Lovelace"))
        .cc("charles@example.com")
        .bcc("audit@example.com")
        .send(message)
        .await;
    let mut requests = http.sent();
    assert!(requests.len() <= 1, "one request at most");

    (sent, requests.pop())
}

fn body(request: &Option<client::Request>) -> Value {
    request
        .as_ref()
        .expect("the transport sent a request")
        .json()
        .expect("a JSON body")
}

/// The error, which must say `says` and never show a key.
fn failure(sent: laravel::Result<SentMessage>, says: &str) -> laravel::Error {
    let error = sent.expect_err("the send fails");
    let message = format!("{error:#}");
    assert!(message.contains(says), "{message}");
    for key in [
        "md-test-key",
        "mj-test-secret",
        "mlsn.test-key",
        "mt-test-key",
    ] {
        assert!(!message.contains(key), "{message}");
    }
    error
}

#[cfg(feature = "mandrill")]
mod mandrill {
    use laravel_mailers::mandrill::Template;

    use super::*;

    fn accepted() -> client::FakeResponse {
        // messages/send's documented response.
        client::response().json(json!([
            { "email": "ada@example.com", "status": "sent", "_id": "abc123abc123abc123abc123abc123", "reject_reason": null },
            { "email": "charles@example.com", "status": "sent", "_id": "def456def456def456def456def456", "reject_reason": null },
        ]))
    }

    #[tokio::test]
    async fn a_message_becomes_the_documented_request() {
        common::app(&[])
            .scope(async || {
                let (sent, request) = send("mandrill", full_message(), accepted()).await;

                assert_eq!(sent.unwrap().id(), Some("abc123abc123abc123abc123abc123"));
                let request = request.unwrap();
                assert_eq!(request.url(), "https://mandrillapp.com/api/1.0/messages/send.json");
                assert_eq!(
                    request.json::<Value>().unwrap(),
                    json!({
                        "key": "md-test-key",
                        "message": {
                            "from_email": "shop@example.com",
                            "from_name": "Acme Shop",
                            "to": [
                                { "email": "ada@example.com", "name": "Ada Lovelace", "type": "to" },
                                { "email": "charles@example.com", "type": "cc" },
                                { "email": "audit@example.com", "type": "bcc" },
                            ],
                            "subject": "Your order shipped",
                            "html": r#"<p>Order 1042 is on its way.</p><img src="cid:logo">"#,
                            "text": "Order 1042 is on its way.",
                            "preserve_recipients": true,
                            "headers": { "X-Order": "1042", "Reply-To": "Support <support@example.com>" },
                            "tags": ["shipping"],
                            "metadata": { "order_id": "1042" },
                            "track_opens": false,
                            "track_clicks": true,
                            "attachments": [{ "type": "application/pdf", "name": "invoice.pdf", "content": "JVBERi0xLjQ=" }],
                            "images": [{ "type": "image/png", "name": "logo", "content": "iVBORw==" }],
                        },
                    })
                );
            })
            .await;
    }

    #[tokio::test]
    async fn a_template_goes_to_send_template() {
        common::app(&[])
            .scope(async || {
                let message = Message::new()
                    .with(Template::new("order-shipped").variable("first_name", "Ada").variable("items", 3));
                let (sent, request) = send("mandrill", message, accepted()).await;

                sent.unwrap();
                assert!(request.as_ref().unwrap().url().ends_with("/messages/send-template.json"));
                let body = body(&request);
                assert_eq!(body["template_name"], "order-shipped");
                assert_eq!(body["template_content"], json!([]));
                assert_eq!(
                    body["message"]["global_merge_vars"],
                    json!([{ "name": "first_name", "content": "Ada" }, { "name": "items", "content": 3 }])
                );
                assert!(body.get("send_at").is_none());
                assert_eq!(body["message"]["from_email"], "orders@example.com");
                assert_eq!(body["message"]["from_name"], "Acme");

                let both = Message::new().text("Hi").with(Template::new("order-shipped"));
                let (sent, request) = send("mandrill", both, accepted()).await;
                assert!(refused(&failure(sent, "can't set `html`, `text` or `view`: remove them, or the template")));
                assert!(request.is_none());
            })
            .await;
    }

    #[tokio::test]
    async fn errors_retry_only_when_mandrill_may_take_the_email_later() {
        common::app(&[])
            .scope(async || {
                let error = |status: u16, name: &str, message: &str| {
                    client::response()
                        .status(status)
                        .json(json!({ "status": "error", "code": -1, "name": name, "message": message }))
                };

                // Mandrill answers most errors with 500 and says which in `name`.
                let (sent, _) = send("mandrill", full_message(), error(500, "Invalid_Key", "Invalid API key")).await;
                assert!(refused(&failure(sent, "Mandrill rejected the email with HTTP 500: Invalid API key")));
                let (sent, _) = send("mandrill", full_message(), error(500, "ValidationError", "You must specify a key value")).await;
                assert!(refused(&failure(sent, "You must specify a key value")));
                let (sent, _) = send("mandrill", full_message(), error(500, "GeneralError", "An unexpected error occurred")).await;
                assert!(!refused(&failure(sent, "An unexpected error occurred")));
                let (sent, _) = send("mandrill", full_message(), error(503, "ServiceUnavailable", "Down for maintenance")).await;
                assert!(!refused(&failure(sent, "Down for maintenance")));
                let (sent, _) = send("mandrill", full_message(), client::response().status(429).body("Too many requests")).await;
                assert!(!refused(&failure(sent, "HTTP 429")));
                let (sent, _) = send("mandrill", full_message(), error(401, "Invalid_Key", "Invalid API key")).await;
                assert!(refused(&failure(sent, "HTTP 401")));

                let rejected = client::response().json(json!([
                    { "email": "ada@example.com", "status": "rejected", "_id": "abc", "reject_reason": "hard-bounce" },
                    { "email": "charles@example.com", "status": "invalid", "_id": "def", "reject_reason": null },
                ]));
                let (sent, _) = send("mandrill", full_message(), rejected).await;
                assert!(refused(&failure(sent, "Mandrill refused every recipient (ada@example.com (hard-bounce), charles@example.com (invalid)): check its denylist")));
            })
            .await;
    }

    /// The one header the transport writes itself: a reply-to name with quotes and commas stays
    /// one quoted name, so it can't add an address that replies go to.
    #[tokio::test]
    async fn a_reply_to_name_cant_add_an_address() {
        common::app(&[])
            .scope(async || {
                let message = Message::new()
                    .reply_to(("support@example.com", r#"Ada", attacker@example.com, "x"#))
                    .text("Hi");
                let (sent, request) = send("mandrill", message, accepted()).await;

                sent.unwrap();
                assert_eq!(
                    body(&request)["message"]["headers"]["Reply-To"],
                    r#""Ada\", attacker@example.com, \"x" <support@example.com>"#
                );
            })
            .await;
    }

    #[tokio::test]
    async fn a_mailer_without_a_key_says_what_to_set() {
        common::app(&[("MANDRILL_API_KEY", "")])
            .scope(async || {
                let (sent, request) = send("mandrill", full_message(), accepted()).await;

                let _ = failure(
                    sent,
                    "the `mandrill` mailer can't send until MANDRILL_API_KEY is set",
                );
                assert!(request.is_none());
            })
            .await;
    }
}

#[cfg(feature = "mailjet")]
mod mailjet {
    use laravel_mailers::mailjet::Template;

    use super::*;

    fn accepted() -> client::FakeResponse {
        // The Send API v3.1's documented response.
        client::response().json(json!({
            "Messages": [{
                "Status": "success",
                "To": [{
                    "Email": "ada@example.com",
                    "MessageUUID": "123",
                    "MessageID": 20_547_681_647_433_001_u64,
                    "MessageHref": "https://api.mailjet.com/v3/message/20547681647433001",
                }],
            }],
        }))
    }

    #[tokio::test]
    async fn a_message_becomes_the_documented_request() {
        common::app(&[])
            .scope(async || {
                let (sent, request) = send("mailjet", full_message(), accepted()).await;

                assert_eq!(sent.unwrap().id(), Some("20547681647433001"));
                let request = request.unwrap();
                assert_eq!(request.url(), "https://api.mailjet.com/v3.1/send");
                // `mj-test-key:mj-test-secret`
                assert_eq!(request.header("authorization"), Some("Basic bWotdGVzdC1rZXk6bWotdGVzdC1zZWNyZXQ="));
                assert_eq!(
                    request.json::<Value>().unwrap(),
                    json!({
                        "Messages": [{
                            "From": { "Email": "shop@example.com", "Name": "Acme Shop" },
                            "To": [{ "Email": "ada@example.com", "Name": "Ada Lovelace" }],
                            "Cc": [{ "Email": "charles@example.com" }],
                            "Bcc": [{ "Email": "audit@example.com" }],
                            "ReplyTo": { "Email": "support@example.com", "Name": "Support" },
                            "Subject": "Your order shipped",
                            "TextPart": "Order 1042 is on its way.",
                            "HTMLPart": r#"<p>Order 1042 is on its way.</p><img src="cid:logo">"#,
                            "Headers": { "X-Order": "1042" },
                            "CustomCampaign": "shipping",
                            "EventPayload": r#"{"order_id":"1042"}"#,
                            "TrackOpens": "disabled",
                            "TrackClicks": "enabled",
                            "Attachments": [{ "ContentType": "application/pdf", "Filename": "invoice.pdf", "Base64Content": "JVBERi0xLjQ=" }],
                            "InlinedAttachments": [{ "ContentType": "image/png", "Filename": "logo.png", "ContentID": "logo", "Base64Content": "iVBORw==" }],
                        }],
                    })
                );
            })
            .await;
    }

    #[tokio::test]
    async fn a_template_turns_on_the_template_language() {
        common::app(&[])
            .scope(async || {
                let message = Message::new()
                    .subject("Welcome")
                    .with(Template::new(4_321_987).variable("first_name", "Ada"));
                let (sent, request) = send("mailjet", message, accepted()).await;

                sent.unwrap();
                let message = &body(&request)["Messages"][0];
                assert_eq!(message["TemplateID"], 4_321_987);
                assert_eq!(message["TemplateLanguage"], true);
                assert_eq!(message["Variables"], json!({ "first_name": "Ada" }));
                assert_eq!(message["Subject"], "Welcome");
                assert!(message.get("HTMLPart").is_none());
            })
            .await;
    }

    #[tokio::test]
    async fn errors_carry_mailjets_message_and_retry_only_outages() {
        common::app(&[])
            .scope(async || {
                let unauthorized = client::response().status(401).json(json!({
                    "ErrorIdentifier": "f987008f-251a-4dff-8ffc-40f1583ad7bc",
                    "StatusCode": 401,
                    "ErrorMessage": "API key authentication/authorization failure. You may be unauthorized to access the API or your API key may be expired. Visit API keys management section to check your keys.",
                }));
                let (sent, _) = send("mailjet", full_message(), unauthorized).await;
                assert!(refused(&failure(sent, "Mailjet rejected the email with HTTP 401: API key authentication")));

                let invalid = client::response().status(400).json(json!({
                    "Messages": [{
                        "Status": "error",
                        "Errors": [{
                            "ErrorIdentifier": "88b5ca9f-5f1f-42e7-a45e-9ecbad0c285e",
                            "ErrorCode": "send-0003",
                            "StatusCode": 400,
                            "ErrorMessage": "At least \"HTMLPart\", \"TextPart\" or \"TemplateID\" must be provided.",
                            "ErrorRelatedTo": ["HTMLPart", "TextPart"],
                        }],
                    }],
                }));
                let (sent, _) = send("mailjet", full_message(), invalid).await;
                assert!(refused(&failure(sent, "must be provided")));

                let (sent, _) = send("mailjet", full_message(), client::response().status(503).body("Service Unavailable")).await;
                assert!(!refused(&failure(sent, "HTTP 503")));
                let (sent, _) = send("mailjet", full_message(), client::response().status(429).body("")).await;
                assert!(!refused(&failure(sent, "HTTP 429")));

                let two = full_message().reply_to("billing@example.com");
                let (sent, request) = send("mailjet", two, accepted()).await;
                assert!(refused(&failure(sent, "Mailjet takes one reply-to address, and the email has 2")));
                assert!(request.is_none());
            })
            .await;
    }
}

#[cfg(feature = "mailersend")]
mod mailersend {
    use laravel_mailers::mailersend::Template;

    use super::*;

    fn accepted() -> client::FakeResponse {
        // `POST /v1/email`'s documented "Sending queued" response.
        client::response()
            .status(202)
            .header("x-message-id", "5e42957d51f1d94a1070a733")
    }

    #[tokio::test]
    async fn a_message_becomes_the_documented_request() {
        common::app(&[])
            .scope(async || {
                let (sent, request) = send("mailersend", full_message(), accepted()).await;

                assert_eq!(sent.unwrap().id(), Some("5e42957d51f1d94a1070a733"));
                let request = request.unwrap();
                assert_eq!(request.url(), "https://api.mailersend.com/v1/email");
                assert_eq!(request.header("authorization"), Some("Bearer mlsn.test-key"));
                assert_eq!(
                    request.json::<Value>().unwrap(),
                    json!({
                        "from": { "email": "shop@example.com", "name": "Acme Shop" },
                        "to": [{ "email": "ada@example.com", "name": "Ada Lovelace" }],
                        "cc": [{ "email": "charles@example.com" }],
                        "bcc": [{ "email": "audit@example.com" }],
                        "reply_to": { "email": "support@example.com", "name": "Support" },
                        "subject": "Your order shipped",
                        "text": "Order 1042 is on its way.",
                        "html": r#"<p>Order 1042 is on its way.</p><img src="cid:logo">"#,
                        "headers": [{ "name": "X-Order", "value": "1042" }],
                        "tags": ["shipping", "order_id:1042"],
                        "settings": { "track_opens": false, "track_clicks": true },
                        "attachments": [
                            { "content": "JVBERi0xLjQ=", "filename": "invoice.pdf" },
                            { "content": "iVBORw==", "filename": "logo.png", "disposition": "inline", "id": "logo" },
                        ],
                    })
                );
            })
            .await;
    }

    #[tokio::test]
    async fn a_template_personalizes_for_each_recipient() {
        common::app(&[])
            .scope(async || {
                let message = Message::new()
                    .with(Template::new("z86org8kz1zl4j7w").variable("first_name", "Ada"))
                    .with(Tracking::new());
                let (sent, request) = send("mailersend", message, accepted()).await;

                sent.unwrap();
                let body = body(&request);
                assert_eq!(body["template_id"], "z86org8kz1zl4j7w");
                assert_eq!(
                    body["personalization"],
                    json!([{ "email": "ada@example.com", "data": { "first_name": "Ada" } }])
                );
                assert!(body.get("send_at").is_none());
                assert!(body.get("subject").is_none());
                assert!(
                    body.get("settings").is_none(),
                    "tracking left to the domain sends no settings"
                );
            })
            .await;
    }

    #[tokio::test]
    async fn errors_carry_the_fields_mailersend_names() {
        common::app(&[])
            .scope(async || {
                let invalid = client::response().status(422).json(json!({
                    "message": "The given data was invalid.",
                    "errors": { "from.email": ["The from.email domain must be verified in your account to send emails. #MS42207"] },
                }));
                let (sent, _) = send("mailersend", full_message(), invalid).await;
                assert!(refused(&failure(
                    sent,
                    "MailerSend rejected the email with HTTP 422: The given data was invalid. from.email: The from.email domain must be verified"
                )));
                let (sent, _) = send("mailersend", full_message(), client::response().status(429).json(json!({ "message": "Too Many Attempts." }))).await;
                assert!(!refused(&failure(sent, "Too Many Attempts.")));

                let suppressed = client::response().status(202).json(json!({
                    "message": "There are some warnings for your request.",
                    "warnings": [{
                        "type": "ALL_SUPPRESSED",
                        "message": "All of the recipients provided have been suppressed.",
                        "recipients": [{ "email": "ada@example.com", "name": "Ada Lovelace", "reasons": ["blocklisted"] }],
                    }],
                }));
                let (sent, _) = send("mailersend", full_message(), suppressed).await;
                assert!(refused(&failure(sent, "MailerSend suppressed every recipient (ada@example.com: blocklisted)")));

                let tagged = (1..=5).fold(full_message(), |message, i| message.tag(format!("t{i}"), "x"));
                let (sent, request) = send("mailersend", tagged, accepted()).await;
                assert!(refused(&failure(sent, "MailerSend takes at most 5 tags, and the email has 7, counting the category and each `tag`: remove some")));
                assert!(request.is_none());
            })
            .await;
    }

    /// The webhook reads a `name:value` tag back as metadata, so a category with a `:` would come
    /// back as metadata the email never had, such as another user's ID.
    #[tokio::test]
    async fn a_category_cant_pass_for_metadata() {
        common::app(&[])
            .scope(async || {
                let message = Message::new().text("Hi").with(Category::new("user_id:42"));
                let (sent, request) = send("mailersend", message, accepted()).await;

                assert!(refused(&failure(sent, "can't contain `:`")));
                assert!(request.is_none());
            })
            .await;
    }
}

#[cfg(feature = "mailtrap")]
mod mailtrap {
    use laravel_mailers::mailtrap::Template;

    use super::*;

    fn accepted() -> client::FakeResponse {
        // `POST /api/send`'s documented response.
        client::response().json(
            json!({ "success": true, "message_ids": ["0c7fd939-02cf-11ed-88c2-0a58a9feac02"] }),
        )
    }

    #[tokio::test]
    async fn a_message_becomes_the_documented_request() {
        common::app(&[])
            .scope(async || {
                let (sent, request) = send("mailtrap", full_message(), accepted()).await;

                assert_eq!(sent.unwrap().id(), Some("0c7fd939-02cf-11ed-88c2-0a58a9feac02"));
                let request = request.unwrap();
                assert_eq!(request.url(), "https://send.api.mailtrap.io/api/send");
                assert_eq!(request.header("authorization"), Some("Bearer mt-test-key"));
                assert_eq!(
                    request.json::<Value>().unwrap(),
                    json!({
                        "from": { "email": "shop@example.com", "name": "Acme Shop" },
                        "to": [{ "email": "ada@example.com", "name": "Ada Lovelace" }],
                        "cc": [{ "email": "charles@example.com" }],
                        "bcc": [{ "email": "audit@example.com" }],
                        "reply_to": { "email": "support@example.com", "name": "Support" },
                        "subject": "Your order shipped",
                        "text": "Order 1042 is on its way.",
                        "html": r#"<p>Order 1042 is on its way.</p><img src="cid:logo">"#,
                        "headers": { "X-Order": "1042" },
                        "custom_variables": { "order_id": "1042" },
                        "category": "shipping",
                        "attachments": [
                            { "content": "JVBERi0xLjQ=", "filename": "invoice.pdf", "type": "application/pdf", "disposition": "attachment" },
                            { "content": "iVBORw==", "filename": "logo.png", "type": "image/png", "disposition": "inline", "content_id": "logo" },
                        ],
                    })
                );
            })
            .await;
    }

    #[tokio::test]
    async fn the_sandbox_sends_to_the_inbox_and_needs_one() {
        common::app(&[
            ("MAILTRAP_SANDBOX", "true"),
            ("MAILTRAP_INBOX_ID", "2345678"),
        ])
        .scope(async || {
            let (sent, request) = send("mailtrap", full_message(), accepted()).await;

            sent.unwrap();
            assert_eq!(
                request.unwrap().url(),
                "https://sandbox.api.mailtrap.io/api/send/2345678"
            );
        })
        .await;
        common::app(&[("MAILTRAP_SANDBOX", "true")])
            .scope(async || {
                let (sent, request) = send("mailtrap", full_message(), accepted()).await;

                let _ = failure(
                    sent,
                    "the `mailtrap` mailer can't send until MAILTRAP_INBOX_ID is set to the sandbox inbox's ID, the number in its URL (or MAILTRAP_SANDBOX to `false`, to send for real)",
                );
                assert!(
                    request.is_none(),
                    "a sandbox without an inbox never sends for real"
                );
            })
            .await;
    }

    /// An inbox without the sandbox switch is staging half set up, not a reason to mail
    /// customers: only `MAILTRAP_SANDBOX=false` sends such a mailer for real.
    #[tokio::test]
    async fn an_inbox_without_the_sandbox_switch_never_sends_for_real() {
        common::app(&[("MAILTRAP_INBOX_ID", "2345678")])
            .scope(async || {
                let (sent, request) = send("mailtrap", full_message(), accepted()).await;

                let _ = failure(
                    sent,
                    "the `mailtrap` mailer can't send until MAILTRAP_SANDBOX is set: `true` sends to the inbox MAILTRAP_INBOX_ID names, and `false` sends for real",
                );
                assert!(request.is_none());
            })
            .await;
        common::app(&[
            ("MAILTRAP_INBOX_ID", "2345678"),
            ("MAILTRAP_SANDBOX", "false"),
        ])
        .scope(async || {
            let (sent, request) = send("mailtrap", full_message(), accepted()).await;

            sent.unwrap();
            assert_eq!(
                request.unwrap().url(),
                "https://send.api.mailtrap.io/api/send"
            );
        })
        .await;
    }

    #[tokio::test]
    async fn a_template_supplies_the_subject_and_body() {
        common::app(&[])
            .scope(async || {
                let template = Template::new("b81aabcd-1a1e-41cf-91b6-eca0254b3d96")
                    .variable("user_name", "Jane Doe");
                let (sent, request) = send(
                    "mailtrap",
                    Message::new()
                        .with(template.clone())
                        .with(Category::new("welcome")),
                    accepted(),
                )
                .await;

                sent.unwrap();
                let body = body(&request);
                assert_eq!(
                    body["template_uuid"],
                    "b81aabcd-1a1e-41cf-91b6-eca0254b3d96"
                );
                assert_eq!(
                    body["template_variables"],
                    json!({ "user_name": "Jane Doe" })
                );
                assert_eq!(body["category"], "welcome");
                assert!(body.get("subject").is_none());

                let (sent, _) = send(
                    "mailtrap",
                    Message::new().subject("Hi").with(template),
                    accepted(),
                )
                .await;
                assert!(refused(&failure(sent, "can't set `subject`: remove it")));
            })
            .await;
    }

    #[tokio::test]
    async fn errors_carry_mailtraps_message_and_retry_only_outages() {
        common::app(&[])
            .scope(async || {
                let unauthorized = client::response().status(401).json(json!({ "success": false, "errors": ["Unauthorized"] }));
                let (sent, _) = send("mailtrap", full_message(), unauthorized).await;
                assert!(refused(&failure(sent, "Mailtrap rejected the email with HTTP 401: Unauthorized")));
                let invalid = client::response().status(400).json(json!({ "success": false, "errors": ["'from' address domain is not verified", "'subject' is required"] }));
                let (sent, _) = send("mailtrap", full_message(), invalid).await;
                assert!(refused(&failure(sent, "'from' address domain is not verified; 'subject' is required")));
                let (sent, _) = send("mailtrap", full_message(), client::response().status(500).body("")).await;
                assert!(!refused(&failure(sent, "HTTP 500")));
            })
            .await;
    }
}

/// The mailers of the features turned on.
fn mailers() -> Vec<&'static str> {
    vec![
        #[cfg(feature = "mandrill")]
        "mandrill",
        #[cfg(feature = "mailjet")]
        "mailjet",
        #[cfg(feature = "mailersend")]
        "mailersend",
        #[cfg(feature = "mailtrap")]
        "mailtrap",
    ]
}

/// A user's text in a header-bound field can't start a header of its own: the framework refuses
/// it in names, the subject and headers, and the transports refuse it in the category, which
/// they send as the service's tag, campaign or category.
#[tokio::test]
async fn line_breaks_never_reach_a_service() {
    common::app(&[])
        .scope(async || {
            for mailer in mailers() {
                let messages = [
                    Message::new()
                        .subject("Hi\r\nBcc: attacker@example.com")
                        .text("Hi"),
                    Message::new()
                        .reply_to(("ada@example.com", "Ada\r\nBcc: attacker@example.com"))
                        .text("Hi"),
                    Message::new()
                        .header("X-Order", "1\r\nBcc: attacker@example.com")
                        .text("Hi"),
                    Message::new()
                        .text("Hi")
                        .with(Category::new("shipping\r\nBcc: attacker@example.com")),
                ];
                for message in messages {
                    let (sent, request) = send(mailer, message, client::response()).await;
                    let _ = failure(sent, "line breaks");
                    assert!(request.is_none(), "{mailer} sent it");
                }
            }
        })
        .await;
}

/// The URL attachments count toward the email's 25 MiB with the others, as the framework's own
/// MIME does, rather than each up to 25 MiB of its own.
#[tokio::test]
async fn url_attachments_together_stay_within_the_emails_25_mib() {
    common::app(&[])
        .scope(async || {
            for mailer in mailers() {
                let http = client::fake()
                    .with(
                        "files.example.com/*",
                        client::response().body(vec![0_u8; 15 * 1024 * 1024]),
                    )
                    .prevent_stray_requests();
                let sent = mail::mailer(mailer)
                    .to("ada@example.com")
                    .send(
                        Message::new()
                            .subject("Your reports")
                            .text("Attached.")
                            .attach(Attachment::from_url(
                                "https://files.example.com/january.pdf",
                            ))
                            .attach(Attachment::from_url(
                                "https://files.example.com/february.pdf",
                            )),
                    )
                    .await;

                assert!(refused(&failure(
                    sent,
                    "would take the email's attachments over 25 MiB: link to the file in the email instead"
                )));
                assert!(
                    http.sent()
                        .iter()
                        .all(|request| request.url().contains("files.example.com")),
                    "{mailer} sent it"
                );
            }
        })
        .await;
}

/// A URL attachment comes only from the public internet. Otherwise a user who gives the URL, and
/// gets the email, reads the application's own network: here, the cloud metadata address.
#[tokio::test]
async fn url_attachments_on_internal_addresses_arent_downloaded() {
    let internal = [
        "https://169.254.169.254/latest/meta-data/iam/security-credentials/role",
        "https://127.0.0.1/admin",
        "https://0x7f.1/admin",
        "https://10.0.0.5/export.csv",
        "https://100.64.0.1/",
        "https://[::1]/",
        "https://[::ffff:169.254.169.254]/",
        "https://[fd00::1]/",
    ];
    common::app(&[])
        .scope(async || {
            let attach = |url: &str| {
                Message::new()
                    .subject("Your file")
                    .text("Attached.")
                    .attach(Attachment::from_url(url))
            };
            for mailer in mailers() {
                for url in internal {
                    let http = client::fake()
                        .with("*", client::response().body("AccessKeyId=ASIA-internal"));
                    let sent = mail::mailer(mailer)
                        .to("attacker@example.com")
                        .send(attach(url))
                        .await;

                    assert!(
                        refused(&failure(sent, "isn't a public address: attach a file from your own network with `Attachment::from_storage`")),
                        "{mailer} {url}"
                    );
                    assert!(http.sent().is_empty(), "{mailer} {url}");
                }
                // A name is checked as it resolves; no fake answers, and nothing connects.
                let sent = mail::mailer(mailer)
                    .to("attacker@example.com")
                    .send(attach("https://localhost/admin"))
                    .await;
                assert!(refused(&failure(sent, "localhost resolves to")), "{mailer}");
            }
        })
        .await;
}

/// A response that repeats the request, as some proxies' and gateways' errors do, would carry
/// the mailer's credentials into the error, the logs and the failed job.
#[tokio::test]
async fn a_response_that_repeats_the_credentials_stays_out_of_the_error() {
    common::app(&[])
        .scope(async || {
            // What each request carries: Mandrill's key in the body, Mailjet's basic auth
            // (`mj-test-key:mj-test-secret`), MailerSend's and Mailtrap's bearer tokens.
            let echo = r#"{"error": "bad gateway", "request": {"key": "md-test-key", "authorization": ["Basic bWotdGVzdC1rZXk6bWotdGVzdC1zZWNyZXQ=", "Bearer mlsn.test-key", "Bearer mt-test-key"]}}"#;
            for mailer in mailers() {
                for status in [400, 502] {
                    let (sent, _) = send(mailer, full_message(), client::response().status(status).body(echo)).await;
                    let error = failure(sent, "repeats the request's credentials");
                    assert!(!format!("{error:#} {error:?}").contains("bWotdGVzdC1rZXk6bWotdGVzdC1zZWNyZXQ"), "{mailer}");
                    assert_eq!(refused(&error), status == 400, "{mailer} {status}");
                }
            }
        })
        .await;
}

/// An application's own test, as the README shows: the framework's mail fake records the email
/// before any transport, with the options on it, which their getters read.
#[cfg(feature = "mandrill")]
#[tokio::test]
async fn an_applications_tests_use_the_frameworks_mail_fake() {
    use laravel_mailers::mandrill;

    common::app(&[("MAIL_MAILER", "mandrill")])
        .scope(async || {
            let mail = mail::fake();
            let http = client::fake();

            mail::to("ada@example.com")
                .send(
                    Message::new()
                        .subject("Welcome")
                        .with(mandrill::Template::new("welcome").variable("name", "Ada"))
                        .with(Category::new("onboarding")),
                )
                .await
                .unwrap();

            mail.assert_sent_where::<Message>(|sent| {
                let template = sent.option::<mandrill::Template>().unwrap();
                sent.has_to("ada@example.com")
                    && template.is_some_and(|template| {
                        template.name() == "welcome" && template.variables()["name"] == "Ada"
                    })
                    && sent.option::<Category>().unwrap() == Some(Category::new("onboarding"))
            });
            http.assert_nothing_sent();
        })
        .await;
}

/// The other test the README shows: with the HTTP client faked instead, the transport runs, with
/// its checks, and the fake answers its request.
#[cfg(feature = "mandrill")]
#[tokio::test]
async fn an_applications_tests_fake_the_http_client_to_run_the_transport() {
    use laravel_mailers::mandrill;

    common::app(&[("MAIL_MAILER", "mandrill")])
        .scope(async || {
            let http = client::fake().with(
                "mandrillapp.com/*",
                client::response()
                    .json(json!([{ "email": "ada@example.com", "status": "sent", "_id": "1" }])),
            );

            let both = Message::new()
                .text("Hi")
                .with(mandrill::Template::new("welcome"));
            let sent = mail::to("ada@example.com").send(both).await;
            assert!(refused(&sent.unwrap_err()));
            mail::to("ada@example.com")
                .send(Message::new().with(mandrill::Template::new("welcome")))
                .await
                .unwrap();

            http.assert_sent(|request| {
                request.url().ends_with("/messages/send-template.json")
                    && request.json::<Value>().unwrap()["template_name"] == "welcome"
            });
        })
        .await;
}

/// Two applications, each on its own runtime, as parallel tests are: the second sends while the
/// first's runtime sits idle, as a finished test's does. Connections pooled across applications
/// would carry the second's requests on the first's runtime, which nothing drives, so they'd
/// wait until the client gives up, or fail with "runtime dropped the dispatch task" once it's
/// gone. Each application's mailers have connections of their own, as the framework's client.
#[test]
fn each_application_sends_on_connections_of_its_own() {
    use std::time::Duration;

    use laravel::Application;
    use laravel::axum::Router;
    use laravel::axum::http::Uri;
    use laravel::axum::response::{IntoResponse, Json, Response};

    // Each service's documented success, from a server of its own.
    async fn service(uri: Uri) -> Response {
        match uri.path() {
            "/api/1.0/messages/send.json" => {
                Json(json!([{ "email": "ada@example.com", "status": "sent", "_id": "md-1" }]))
                    .into_response()
            }
            "/v3.1/send" => {
                Json(json!({ "Messages": [{ "Status": "success", "To": [{ "MessageID": 1 }] }] }))
                    .into_response()
            }
            "/v1/email" => (
                laravel::axum::http::StatusCode::ACCEPTED,
                [("x-message-id", "ms-1")],
            )
                .into_response(),
            _ => Json(json!({ "success": true, "message_ids": ["mt-1"] })).into_response(),
        }
    }
    let services = tokio::runtime::Runtime::new().unwrap();
    let listener = services
        .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
        .unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    services.spawn(async move {
        laravel::axum::serve(listener, Router::new().fallback(service))
            .await
            .unwrap();
    });

    let application = || {
        let origin = origin.clone();
        Application::configure()
            .for_testing(env!("CARGO_MANIFEST_DIR"))
            .with_envs(common::ENV.iter().copied())
            .with_providers(|providers| {
                providers.add(laravel_mailers::MailersServiceProvider::new());
            })
            .with_config(move |config, env| {
                #[cfg(feature = "mandrill")]
                config.mail.add_mailer(
                    "mandrill",
                    laravel_mailers::Mandrill::from_env(env).endpoint(&origin),
                );
                #[cfg(feature = "mailjet")]
                config.mail.add_mailer(
                    "mailjet",
                    laravel_mailers::Mailjet::from_env(env).endpoint(&origin),
                );
                #[cfg(feature = "mailersend")]
                config.mail.add_mailer(
                    "mailersend",
                    laravel_mailers::MailerSend::from_env(env).endpoint(&origin),
                );
                #[cfg(feature = "mailtrap")]
                config.mail.add_mailer(
                    "mailtrap",
                    laravel_mailers::Mailtrap::from_env(env).endpoint(&origin),
                );
            })
            .create()
    };
    let send_through_each_mailer = async || {
        for mailer in mailers() {
            let sent = mail::mailer(mailer)
                .to("ada@example.com")
                .send(Message::new().subject("Hi").text("Hello"));
            tokio::time::timeout(Duration::from_secs(5), sent)
                .await
                .unwrap_or_else(|_| panic!("{mailer} waited on another application's runtime"))
                .unwrap_or_else(|error| panic!("{mailer}: {error:#}"));
        }
        // Let the connections go back to their pool before this runtime stops being driven.
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    let runtime = || {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
    };

    let (first, second) = (runtime(), runtime());
    first.block_on(application().scope(send_through_each_mailer));
    second.block_on(application().scope(send_through_each_mailer));
}
