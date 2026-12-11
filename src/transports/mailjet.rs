//! Mailjet: the option that only the `mailjet` transport reads, and the transport, which sends
//! with the Send API v3.1.
//!
//! ```
//! use laravel::mail::Message;
//! use laravel_mailers::mailjet;
//!
//! let welcome = Message::new()
//!     .subject("Welcome to Acme")
//!     .with(mailjet::Template::new(4_321_987).variable("first_name", "Ada"));
//! ```

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use laravel::mail::{Email, SentMessage, Transport, TransportOption};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use super::{
    Clients, Tracking, category, headers, metadata, one_reply_to, refused, rejection, screened,
    template_only,
};
use crate::Mailjet;

/// A Mailjet template that supplies the email's body, with its variables, as
/// `{{var:first_name}}` reads them. Mailjet's template language is turned on.
///
/// ```
/// use laravel::mail::Message;
/// use laravel_mailers::mailjet::Template;
///
/// let message = Message::new().with(Template::new(4_321_987).variable("total", "$42.00"));
/// ```
///
/// A message with a template can't also set `html`, `text` or `view`. The message's subject, when
/// it sets one, replaces the template's.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Template {
    id: u64,
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    variables: Map<String, Value>,
}

impl Template {
    /// Use the template with this ID, the number on its page in Mailjet.
    ///
    /// ```
    /// let template = laravel_mailers::mailjet::Template::new(4_321_987);
    /// ```
    #[must_use]
    pub fn new(id: u64) -> Self {
        Self {
            id,
            variables: Map::new(),
        }
    }

    /// Set a variable to a string, number or other JSON value.
    ///
    /// ```
    /// let template = laravel_mailers::mailjet::Template::new(4_321_987).variable("first_name", "Ada");
    /// ```
    #[must_use]
    pub fn variable(mut self, name: impl Into<String>, value: impl Into<Value>) -> Self {
        self.variables.insert(name.into(), value.into());
        self
    }

    /// The template's ID.
    ///
    /// ```
    /// assert_eq!(laravel_mailers::mailjet::Template::new(4_321_987).id(), 4_321_987);
    /// ```
    #[must_use]
    pub const fn id(&self) -> u64 {
        self.id
    }

    /// The variables, by name.
    ///
    /// ```
    /// let template = laravel_mailers::mailjet::Template::new(4_321_987).variable("first_name", "Ada");
    /// assert_eq!(template.variables()["first_name"], "Ada");
    /// ```
    #[must_use]
    pub const fn variables(&self) -> &Map<String, Value> {
        &self.variables
    }
}

impl TransportOption for Template {
    const NAME: &'static str = "mailjet.template";
}

/// Sends email through Mailjet's Send API v3.1.
pub(crate) struct MailjetTransport {
    mailer: String,
    settings: Mailjet,
    clients: Clients,
}

impl MailjetTransport {
    pub(crate) fn new(mailer: &str, settings: Mailjet) -> Self {
        Self {
            mailer: mailer.to_owned(),
            settings,
            clients: Clients::new(),
        }
    }
}

impl Transport for MailjetTransport {
    async fn send(&self, email: &Email) -> laravel::Result<SentMessage> {
        super::require(&self.settings.key, &self.mailer, "MAILJET_API_KEY")?;
        super::require(&self.settings.secret, &self.mailer, "MAILJET_SECRET_KEY")?;
        let body = json!({ "Messages": [message(email, &self.clients).await?] });

        let response = self
            .clients
            .api
            .post(format!(
                "{}/v3.1/send",
                self.settings.endpoint.trim_end_matches('/')
            ))
            .basic_auth(&self.settings.key, &self.settings.secret)
            .json(body)
            .send()
            .await
            .map_err(|error| super::unreachable("Mailjet", error))?;
        let basic = STANDARD.encode(format!("{}:{}", self.settings.key, self.settings.secret));
        let response = screened("Mailjet", response, &[&self.settings.secret, &basic])?;
        let result = response.json::<Value>().unwrap_or_default();
        let sent = &result["Messages"][0];
        if !response.successful() {
            let message = first_error(sent)
                .or_else(|| result["ErrorMessage"].as_str())
                .map_or_else(|| super::text(&response), str::to_owned);
            return Err(rejection("Mailjet", response, message, false));
        }
        if sent["Status"] != "success" {
            let error = first_error(sent).unwrap_or("no reason given");
            return Err(refused(format!("Mailjet didn't send the email: {error}")));
        }

        // A number too large for JavaScript, which Mailjet's events repeat as `MessageID`.
        match &sent["To"][0]["MessageID"] {
            Value::Number(id) => Ok(SentMessage::new(id.to_string())),
            Value::String(id) => Ok(SentMessage::new(id)),
            _ => Ok(SentMessage::default()),
        }
    }
}

fn first_error(message: &Value) -> Option<&str> {
    message["Errors"][0]["ErrorMessage"].as_str()
}

/// An address as Mailjet writes one, `{"Email", "Name"}`.
fn address(address: &laravel::mail::Address) -> Value {
    let mut entry = json!({ "Email": address.email() });
    if let Some(name) = address.name() {
        entry["Name"] = name.into();
    }

    entry
}

async fn message(email: &Email, clients: &Clients) -> laravel::Result<Value> {
    let list = |addresses: &[laravel::mail::Address]| -> Vec<Value> {
        addresses.iter().map(address).collect()
    };
    let mut message = json!({
        "From": address(email.from()),
        "To": list(email.to()),
    });
    let fields = message.as_object_mut().expect("the message is an object");
    for (field, addresses) in [("Cc", email.cc()), ("Bcc", email.bcc())] {
        if !addresses.is_empty() {
            fields.insert(field.into(), list(addresses).into());
        }
    }
    if let Some(reply_to) = one_reply_to(email, "Mailjet")? {
        fields.insert("ReplyTo".into(), address(reply_to));
    }
    if !email.subject().is_empty() {
        fields.insert("Subject".into(), email.subject().into());
    }
    if let Some(text) = email.text() {
        fields.insert("TextPart".into(), text.into());
    }
    if let Some(html) = email.html() {
        fields.insert("HTMLPart".into(), html.into());
    }
    let headers = headers(email);
    if !headers.is_empty() {
        fields.insert("Headers".into(), headers.into());
    }
    if let Some(category) = category(email)? {
        fields.insert("CustomCampaign".into(), category.name().into());
    }
    // Mailjet keeps one string with the email and sends it back as each event's `Payload`.
    let metadata = metadata(email);
    if !metadata.is_empty() {
        fields.insert(
            "EventPayload".into(),
            Value::Object(metadata).to_string().into(),
        );
    }
    if let Some(tracking) = email.option::<Tracking>()? {
        let setting = |track: bool| if track { "enabled" } else { "disabled" };
        if let Some(opens) = tracking.opens {
            fields.insert("TrackOpens".into(), setting(opens).into());
        }
        if let Some(clicks) = tracking.clicks {
            fields.insert("TrackClicks".into(), setting(clicks).into());
        }
    }

    let (mut attachments, mut inline) = (Vec::new(), Vec::new());
    for file in clients.files(email).await? {
        let mut entry = json!({ "ContentType": file.mime, "Filename": file.name, "Base64Content": file.content });
        match file.content_id {
            Some(content_id) => {
                entry["ContentID"] = content_id.into();
                inline.push(entry);
            }
            None => attachments.push(entry),
        }
    }
    if !attachments.is_empty() {
        fields.insert("Attachments".into(), attachments.into());
    }
    if !inline.is_empty() {
        fields.insert("InlinedAttachments".into(), inline.into());
    }

    if let Some(template) = email.option::<Template>()? {
        template_only(email, "Mailjet")?;
        fields.insert("TemplateID".into(), template.id.into());
        fields.insert("TemplateLanguage".into(), true.into());
        if !template.variables.is_empty() {
            fields.insert("Variables".into(), template.variables.into());
        }
    }

    Ok(message)
}
