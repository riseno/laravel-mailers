//! MailerSend: options that only the `mailersend` transport reads, and the transport, which
//! sends with `POST /v1/email`.
//!
//! ```
//! use laravel::mail::Message;
//! use laravel_mailers::mailersend;
//!
//! let welcome = Message::new()
//!     .subject("Welcome to Acme")
//!     .with(mailersend::Template::new("z86org8kz1zl4j7w").variable("first_name", "Ada"));
//! ```

use laravel::mail::{Email, SentMessage, Transport, TransportOption};
use laravel::time::Timestamp;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use super::{
    CLIENT, Tracking, address, addresses, category, files, one_reply_to, refused, rejection,
    screened, template_only,
};
use crate::MailerSend;

/// MailerSend's limit on an email's tags.
const MAX_TAGS: usize = 5;

/// A MailerSend template that supplies the email's body, with the variables its `{{ name }}`
/// placeholders read, for every `To` recipient (`personalization`).
///
/// ```
/// use laravel::mail::Message;
/// use laravel_mailers::mailersend::Template;
///
/// let message = Message::new().with(Template::new("z86org8kz1zl4j7w").variable("total", "$42.00"));
/// ```
///
/// A message with a template can't also set `html`, `text` or `view`. Without a subject, the
/// template's is used.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Template {
    id: String,
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    variables: Map<String, Value>,
}

impl Template {
    /// Use the template with this ID.
    ///
    /// ```
    /// let template = laravel_mailers::mailersend::Template::new("z86org8kz1zl4j7w");
    /// ```
    pub fn new(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            variables: Map::new(),
        }
    }

    /// Set a variable to a string, number or other JSON value. Its name can't contain `.`.
    ///
    /// ```
    /// let template = laravel_mailers::mailersend::Template::new("z86org8kz1zl4j7w").variable("first_name", "Ada");
    /// ```
    #[must_use]
    pub fn variable(mut self, name: impl Into<String>, value: impl Into<Value>) -> Self {
        self.variables.insert(name.into(), value.into());
        self
    }
}

impl TransportOption for Template {
    const NAME: &'static str = "mailersend.template";
}

/// When MailerSend sends the email, at most 72 hours ahead; MailerSend keeps it until then. To
/// send later through any service, queue the email with `delay`.
///
/// ```
/// use laravel::mail::Message;
/// use laravel::time::ToSpan;
/// use laravel_mailers::mailersend::SendAt;
///
/// # fn example() -> laravel::Result<()> {
/// let tonight = laravel::now().checked_add(8.hours())?.timestamp();
/// let message = Message::new().subject("Tonight's digest").with(SendAt::new(tonight));
/// # Ok(()) }
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SendAt(Timestamp);

impl SendAt {
    /// Send at this moment.
    ///
    /// ```
    /// use laravel::time::Timestamp;
    ///
    /// let at = laravel_mailers::mailersend::SendAt::new(Timestamp::from_second(1_798_761_600).unwrap());
    /// ```
    #[must_use]
    pub const fn new(at: Timestamp) -> Self {
        Self(at)
    }
}

impl TransportOption for SendAt {
    const NAME: &'static str = "mailersend.send_at";
}

/// Sends email through MailerSend's email API.
pub(crate) struct MailerSendTransport {
    mailer: String,
    settings: MailerSend,
}

impl MailerSendTransport {
    pub(crate) fn new(mailer: &str, settings: MailerSend) -> Self {
        Self {
            mailer: mailer.to_owned(),
            settings,
        }
    }
}

impl Transport for MailerSendTransport {
    async fn send(&self, email: &Email) -> laravel::Result<SentMessage> {
        super::require(&self.settings.key, &self.mailer, "MAILERSEND_API_KEY")?;
        let body = payload(email).await?;

        let response = CLIENT
            .post(format!(
                "{}/v1/email",
                self.settings.endpoint.trim_end_matches('/')
            ))
            .token(&self.settings.key)
            .json(body)
            .send()
            .await
            .map_err(|error| super::unreachable("MailerSend", error))?;
        let response = screened("MailerSend", response, &[&self.settings.key])?;
        let result = response.json::<Value>().unwrap_or_default();
        if !response.successful() {
            // `{"message": "The given data was invalid.", "errors": {"from.email": ["..."]}}`
            let mut message = result["message"]
                .as_str()
                .map_or_else(|| super::text(&response), str::to_owned);
            if let Some(errors) = result["errors"].as_object() {
                for (field, reasons) in errors {
                    for reason in reasons
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                    {
                        message.push_str(&format!(" {field}: {reason}"));
                    }
                }
            }
            return Err(rejection("MailerSend", response, message, false));
        }

        match response.header("x-message-id") {
            Some(id) => Ok(SentMessage::new(id)),
            // Every recipient is on a suppression list: `ALL_SUPPRESSED`, and no message.
            None if result["warnings"][0]["type"] == "ALL_SUPPRESSED" => Err(refused(format!(
                "MailerSend suppressed every recipient ({}): remove them from its suppression lists to send to them",
                suppressed(&result)
            ))),
            None => Ok(SentMessage::default()),
        }
    }
}

/// The suppressed recipients and why, as `a@example.com: hard_bounced`.
fn suppressed(result: &Value) -> String {
    let recipients = result["warnings"][0]["recipients"].as_array();
    recipients
        .into_iter()
        .flatten()
        .map(|recipient| {
            let reasons: Vec<&str> = recipient["reasons"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect();
            format!(
                "{}: {}",
                recipient["email"].as_str().unwrap_or_default(),
                reasons.join(", ")
            )
        })
        .collect::<Vec<_>>()
        .join("; ")
}

async fn payload(email: &Email) -> laravel::Result<Value> {
    let mut body = json!({
        "from": address(email.from()),
        "to": addresses(email.to()),
    });
    let fields = body.as_object_mut().expect("the body is an object");
    for (field, list) in [("cc", email.cc()), ("bcc", email.bcc())] {
        if !list.is_empty() {
            fields.insert(field.into(), addresses(list));
        }
    }
    if let Some(reply_to) = one_reply_to(email, "MailerSend")? {
        fields.insert("reply_to".into(), address(reply_to));
    }
    if !email.subject().is_empty() {
        fields.insert("subject".into(), email.subject().into());
    }
    if let Some(text) = email.text() {
        fields.insert("text".into(), text.into());
    }
    if let Some(html) = email.html() {
        fields.insert("html".into(), html.into());
    }
    if !email.headers().is_empty() {
        let headers: Vec<Value> = email
            .headers()
            .iter()
            .map(|(name, value)| json!({ "name": name, "value": value }))
            .collect();
        fields.insert("headers".into(), headers.into());
    }

    // MailerSend keeps tags but no metadata, so Laravel's tags go as `name:value` tags, which
    // the webhook reads back as metadata. A category with a `:` would come back as metadata too.
    let mut tags: Vec<String> = category(email)?
        .map(|category| category.name().to_owned())
        .into_iter()
        .collect();
    if tags.first().is_some_and(|category| category.contains(':')) {
        return Err(refused(format!(
            "a MailerSend category can't contain `:`, which its webhook reads as a `tag`'s name and value: rename `{}`",
            tags[0]
        )));
    }
    tags.extend(
        email
            .tags()
            .iter()
            .map(|(name, value)| format!("{name}:{value}")),
    );
    if tags.len() > MAX_TAGS {
        return Err(refused(format!(
            "MailerSend takes at most {MAX_TAGS} tags, and the email has {}: the category and each `tag` count as one",
            tags.len()
        )));
    }
    if !tags.is_empty() {
        fields.insert("tags".into(), tags.into());
    }
    if let Some(tracking) = email.option::<Tracking>()? {
        let mut settings = Map::new();
        if let Some(opens) = tracking.opens {
            settings.insert("track_opens".into(), opens.into());
        }
        if let Some(clicks) = tracking.clicks {
            settings.insert("track_clicks".into(), clicks.into());
        }
        if !settings.is_empty() {
            fields.insert("settings".into(), settings.into());
        }
    }

    let mut attachments = Vec::new();
    for file in files(email).await? {
        let mut entry = json!({ "content": file.content, "filename": file.name });
        if let Some(content_id) = file.content_id {
            entry["disposition"] = "inline".into();
            entry["id"] = content_id.into();
        }
        attachments.push(entry);
    }
    if !attachments.is_empty() {
        fields.insert("attachments".into(), attachments.into());
    }

    if let Some(template) = email.option::<Template>()? {
        template_only(email, "MailerSend")?;
        fields.insert("template_id".into(), template.id.into());
        if !template.variables.is_empty() {
            let personalization: Vec<Value> = email
                .to()
                .iter()
                .map(|recipient| json!({ "email": recipient.email(), "data": template.variables }))
                .collect();
            fields.insert("personalization".into(), personalization.into());
        }
    }
    if let Some(SendAt(at)) = email.option::<SendAt>()? {
        fields.insert("send_at".into(), at.as_second().into());
    }

    Ok(body)
}
