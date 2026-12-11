//! Mandrill (Mailchimp Transactional): options that only the `mandrill` transport reads, and the
//! transport, which sends with `messages/send` or `messages/send-template`.
//!
//! ```
//! use laravel::mail::Message;
//! use laravel_mailers::mandrill;
//!
//! let welcome = Message::new()
//!     .subject("Welcome to Acme")
//!     .with(mandrill::Template::new("welcome").variable("first_name", "Ada"));
//! ```

use laravel::mail::{Email, SentMessage, Transport, TransportOption};
use laravel::time::Timestamp;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use super::{
    CLIENT, Tracking, category, files, headers, metadata, refused, rejection, screened,
    template_only,
};
use crate::Mandrill;

/// A Mandrill template that supplies the email's body, with its merge variables
/// (`global_merge_vars`), sent with `messages/send-template`.
///
/// ```
/// use laravel::mail::Message;
/// use laravel_mailers::mandrill::Template;
///
/// let message = Message::new()
///     .subject("Your receipt")
///     .with(Template::new("receipt").variable("total", "$42.00").variable("items", 3));
/// ```
///
/// A message with a template can't also set `html`, `text` or `view`. The message's subject, when
/// it sets one, replaces the template's.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Template {
    name: String,
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    variables: Map<String, Value>,
}

impl Template {
    /// Use the template with this slug or name.
    ///
    /// ```
    /// let template = laravel_mailers::mandrill::Template::new("password-reset");
    /// ```
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            variables: Map::new(),
        }
    }

    /// Set a merge variable to a string, number or other JSON value, such as `*|FIRST_NAME|*` in
    /// a Mailchimp-language template or `{{first_name}}` in a Handlebars one.
    ///
    /// ```
    /// let template = laravel_mailers::mandrill::Template::new("welcome").variable("first_name", "Ada");
    /// ```
    #[must_use]
    pub fn variable(mut self, name: impl Into<String>, value: impl Into<Value>) -> Self {
        self.variables.insert(name.into(), value.into());
        self
    }
}

impl TransportOption for Template {
    const NAME: &'static str = "mandrill.template";
}

/// When Mandrill sends the email, at most a year ahead; Mandrill keeps it until then and lists it
/// under scheduled messages. To send later through any service, queue the email with `delay`.
///
/// ```
/// use laravel::mail::Message;
/// use laravel::time::ToSpan;
/// use laravel_mailers::mandrill::SendAt;
///
/// # fn example() -> laravel::Result<()> {
/// let tomorrow = laravel::now().checked_add(1.day())?.timestamp();
/// let message = Message::new().subject("Your trial ends tomorrow").with(SendAt::new(tomorrow));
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
    /// let at = laravel_mailers::mandrill::SendAt::new(Timestamp::from_second(1_798_761_600).unwrap());
    /// ```
    #[must_use]
    pub const fn new(at: Timestamp) -> Self {
        Self(at)
    }
}

impl TransportOption for SendAt {
    const NAME: &'static str = "mandrill.send_at";
}

/// Sends email through Mandrill's API.
pub(crate) struct MandrillTransport {
    mailer: String,
    settings: Mandrill,
}

impl MandrillTransport {
    pub(crate) fn new(mailer: &str, settings: Mandrill) -> Self {
        Self {
            mailer: mailer.to_owned(),
            settings,
        }
    }
}

impl Transport for MandrillTransport {
    async fn send(&self, email: &Email) -> laravel::Result<SentMessage> {
        super::require(&self.settings.key, &self.mailer, "MANDRILL_API_KEY")?;
        let (path, mut body) = payload(email).await?;
        body["key"] = self.settings.key.clone().into();

        let response = CLIENT
            .post(format!(
                "{}/{path}",
                self.settings.endpoint.trim_end_matches('/')
            ))
            .json(body)
            .send()
            .await
            .map_err(|error| super::unreachable("Mandrill", error))?;
        let response = screened("Mandrill", response, &[&self.settings.key])?;
        if !response.successful() {
            return Err(failure(response));
        }

        #[derive(Deserialize)]
        struct Recipient {
            email: String,
            status: String,
            #[serde(rename = "_id")]
            id: String,
            reject_reason: Option<String>,
        }
        let recipients: Vec<Recipient> = response.json()?;
        if let Some(sent) = recipients
            .iter()
            .find(|recipient| matches!(recipient.status.as_str(), "sent" | "queued" | "scheduled"))
        {
            return Ok(SentMessage::new(&sent.id));
        }
        let reasons: Vec<String> = recipients
            .iter()
            .map(|recipient| {
                let reason = recipient
                    .reject_reason
                    .as_deref()
                    .unwrap_or(&recipient.status);
                format!("{} ({reason})", recipient.email)
            })
            .collect();

        Err(refused(format!(
            "Mandrill refused every recipient: {}. Check Mandrill's denylist and the sender's domain",
            reasons.join(", ")
        )))
    }
}

/// The endpoint and the request, without the key.
async fn payload(email: &Email) -> laravel::Result<(&'static str, Value)> {
    let mut to = Vec::new();
    for (kind, list) in [("to", email.to()), ("cc", email.cc()), ("bcc", email.bcc())] {
        for recipient in list {
            let mut entry = super::address(recipient);
            entry["type"] = kind.into();
            to.push(entry);
        }
    }
    let mut message = json!({
        "from_email": email.from().email(),
        "to": to,
    });
    let fields = message.as_object_mut().expect("the message is an object");
    if let Some(name) = email.from().name() {
        fields.insert("from_name".into(), name.into());
    }
    if !email.subject().is_empty() {
        fields.insert("subject".into(), email.subject().into());
    }
    if let Some(html) = email.html() {
        fields.insert("html".into(), html.into());
    }
    if let Some(text) = email.text() {
        fields.insert("text".into(), text.into());
    }
    // Mandrill sends each recipient a copy of their own unless it's told to show them all, as
    // the email's `To` and `Cc` say.
    if email.to().len() + email.cc().len() > 1 {
        fields.insert("preserve_recipients".into(), true.into());
    }

    let mut headers = headers(email);
    if !email.reply_to().is_empty() {
        let reply_to: Vec<String> = email.reply_to().iter().map(ToString::to_string).collect();
        headers.insert("Reply-To".into(), reply_to.join(", ").into());
    }
    if !headers.is_empty() {
        fields.insert("headers".into(), headers.into());
    }
    if let Some(category) = category(email)? {
        fields.insert("tags".into(), json!([category.name()]));
    }
    let metadata = metadata(email);
    if !metadata.is_empty() {
        fields.insert("metadata".into(), metadata.into());
    }
    if let Some(tracking) = email.option::<Tracking>()? {
        if let Some(opens) = tracking.opens {
            fields.insert("track_opens".into(), opens.into());
        }
        if let Some(clicks) = tracking.clicks {
            fields.insert("track_clicks".into(), clicks.into());
        }
    }

    let (mut attachments, mut images) = (Vec::new(), Vec::new());
    for file in files(email).await? {
        match file.content_id {
            Some(content_id) => {
                images.push(
                    json!({ "type": file.mime, "name": content_id, "content": file.content }),
                );
            }
            None => {
                attachments
                    .push(json!({ "type": file.mime, "name": file.name, "content": file.content }));
            }
        }
    }
    if !attachments.is_empty() {
        fields.insert("attachments".into(), attachments.into());
    }
    if !images.is_empty() {
        fields.insert("images".into(), images.into());
    }

    let mut body = json!({ "message": message });
    let mut path = "messages/send.json";
    if let Some(template) = email.option::<Template>()? {
        template_only(email, "Mandrill")?;
        path = "messages/send-template.json";
        body["template_name"] = template.name.into();
        body["template_content"] = json!([]);
        if !template.variables.is_empty() {
            let variables: Vec<Value> = template
                .variables
                .into_iter()
                .map(|(name, content)| json!({ "name": name, "content": content }))
                .collect();
            body["message"]["global_merge_vars"] = variables.into();
        }
    }
    if let Some(SendAt(at)) = email.option::<SendAt>()? {
        body["send_at"] = at.strftime("%Y-%m-%d %H:%M:%S").to_string().into();
    }

    Ok((path, body))
}

/// Mandrill's error. It answers most errors with `500` and a `name`, so on a `5xx` any name but a
/// general error or an outage is a refusal that sending again won't change.
fn failure(response: laravel::http::client::Response) -> laravel::Error {
    #[derive(Deserialize)]
    struct Failure {
        name: String,
        message: String,
    }
    let failure = response.json::<Failure>().ok();
    let refused = response.status().is_server_error()
        && failure.as_ref().is_some_and(|failure| {
            !matches!(failure.name.as_str(), "GeneralError" | "ServiceUnavailable")
        });
    let message = failure.map_or_else(|| super::text(&response), |failure| failure.message);

    rejection("Mandrill", response, message, refused)
}
