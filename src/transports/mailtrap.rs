//! Mailtrap: the option that only the `mailtrap` transport reads, and the transport, which sends
//! with the Email Sending API or into a sandbox (testing inbox).
//!
//! ```
//! use laravel::mail::Message;
//! use laravel_mailers::mailtrap;
//!
//! let welcome = Message::new()
//!     .with(mailtrap::Template::new("b81aabcd-1a1e-41cf-91b6-eca0254b3d96").variable("first_name", "Ada"));
//! ```

use laravel::mail::{Email, SentMessage, Transport, TransportOption};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use super::{
    Clients, address, addresses, category, headers, metadata, one_reply_to, refused, rejection,
    screened, template_only,
};
use crate::config::MAILTRAP_SANDBOX_ORIGIN;
use crate::{Error, Mailtrap};

/// A Mailtrap template that supplies the email's subject and body, with its variables
/// (`template_variables`).
///
/// ```
/// use laravel::mail::Message;
/// use laravel_mailers::mailtrap::Template;
///
/// let message = Message::new()
///     .with(Template::new("b81aabcd-1a1e-41cf-91b6-eca0254b3d96").variable("total", "$42.00"));
/// ```
///
/// Mailtrap takes no subject or body with a template, so the message sets neither.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Template {
    uuid: String,
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    variables: Map<String, Value>,
}

impl Template {
    /// Use the template with this UUID, from its page in Mailtrap.
    ///
    /// ```
    /// let template = laravel_mailers::mailtrap::Template::new("b81aabcd-1a1e-41cf-91b6-eca0254b3d96");
    /// ```
    pub fn new(uuid: impl Into<String>) -> Self {
        Self {
            uuid: uuid.into(),
            variables: Map::new(),
        }
    }

    /// Set a variable to a string, number or other JSON value, as `{{first_name}}` reads it.
    ///
    /// ```
    /// let template = laravel_mailers::mailtrap::Template::new("b81aabcd-1a1e-41cf-91b6-eca0254b3d96").variable("first_name", "Ada");
    /// ```
    #[must_use]
    pub fn variable(mut self, name: impl Into<String>, value: impl Into<Value>) -> Self {
        self.variables.insert(name.into(), value.into());
        self
    }

    /// The template's UUID.
    ///
    /// ```
    /// let template = laravel_mailers::mailtrap::Template::new("b81aabcd-1a1e-41cf-91b6-eca0254b3d96");
    /// assert_eq!(template.uuid(), "b81aabcd-1a1e-41cf-91b6-eca0254b3d96");
    /// ```
    #[must_use]
    pub fn uuid(&self) -> &str {
        &self.uuid
    }

    /// The variables, by name.
    ///
    /// ```
    /// let template = laravel_mailers::mailtrap::Template::new("b81aabcd-1a1e-41cf-91b6-eca0254b3d96").variable("first_name", "Ada");
    /// assert_eq!(template.variables()["first_name"], "Ada");
    /// ```
    #[must_use]
    pub const fn variables(&self) -> &Map<String, Value> {
        &self.variables
    }
}

impl TransportOption for Template {
    const NAME: &'static str = "mailtrap.template";
}

/// Sends email through Mailtrap's Email Sending API, or into a sandbox inbox.
pub(crate) struct MailtrapTransport {
    mailer: String,
    settings: Mailtrap,
    clients: Clients,
}

impl MailtrapTransport {
    pub(crate) fn new(mailer: &str, settings: Mailtrap) -> Self {
        Self {
            mailer: mailer.to_owned(),
            settings,
            clients: Clients::new(),
        }
    }

    /// The URL to send to: the sandbox inbox's, or the sending API's.
    fn url(&self) -> laravel::Result<String> {
        let endpoint = self.settings.endpoint.trim_end_matches('/');
        if !self.settings.sandbox {
            // An inbox means the sandbox was meant, so it never sends for real.
            if self.settings.inbox_id.is_some() {
                return Err(Error::NotConfigured {
                    mailer: self.mailer.clone(),
                    variable: "MAILTRAP_SANDBOX",
                }
                .into());
            }
            return Ok(format!("{endpoint}/api/send"));
        }
        let Some(inbox) = self.settings.inbox_id else {
            return Err(Error::NotConfigured {
                mailer: self.mailer.clone(),
                variable: "MAILTRAP_INBOX_ID",
            }
            .into());
        };
        // A sandbox never sends for real, even with the sending streams' origin by mistake.
        let sending = url::Url::parse(endpoint).is_ok_and(|url| {
            matches!(
                url.host_str(),
                Some("send.api.mailtrap.io" | "bulk.api.mailtrap.io")
            )
        });
        if sending {
            return Err(refused(format!(
                "the `{}` mailer sends to a sandbox, so its endpoint can't be the sending API's {endpoint}: remove its `endpoint`, or set it to {MAILTRAP_SANDBOX_ORIGIN}",
                self.mailer
            )));
        }

        Ok(format!("{endpoint}/api/send/{inbox}"))
    }
}

impl Transport for MailtrapTransport {
    async fn send(&self, email: &Email) -> laravel::Result<SentMessage> {
        super::require(&self.settings.key, &self.mailer, "MAILTRAP_API_KEY")?;
        let url = self.url()?;
        let body = payload(email, &self.clients).await?;

        let response = self
            .clients
            .api
            .post(url)
            .token(&self.settings.key)
            .json(body)
            .send()
            .await
            .map_err(|error| super::unreachable("Mailtrap", error))?;
        let response = screened("Mailtrap", response, &[&self.settings.key])?;
        let result = response.json::<Value>().unwrap_or_default();
        if !response.successful() {
            // `{"success": false, "errors": ["..."]}`, or field errors as an object.
            let errors: Vec<String> = match &result["errors"] {
                Value::Array(errors) => errors
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect(),
                Value::Object(fields) => fields
                    .iter()
                    .map(|(field, reasons)| format!("{field}: {reasons}"))
                    .collect(),
                Value::String(error) => vec![error.clone()],
                _ => Vec::new(),
            };
            let message = if errors.is_empty() {
                super::text(&response)
            } else {
                errors.join("; ")
            };
            return Err(rejection("Mailtrap", response, message, false));
        }

        // `message_ids` has one per recipient, To first.
        let id = result["message_ids"][0]
            .as_str()
            .or_else(|| result["message_id"].as_str());
        Ok(id.map_or_else(SentMessage::default, SentMessage::new))
    }
}

async fn payload(email: &Email, clients: &Clients) -> laravel::Result<Value> {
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
    if let Some(reply_to) = one_reply_to(email, "Mailtrap")? {
        fields.insert("reply_to".into(), address(reply_to));
    }
    if let Some(text) = email.text() {
        fields.insert("text".into(), text.into());
    }
    if let Some(html) = email.html() {
        fields.insert("html".into(), html.into());
    }
    let headers = headers(email);
    if !headers.is_empty() {
        fields.insert("headers".into(), headers.into());
    }
    let metadata = metadata(email);
    if !metadata.is_empty() {
        fields.insert("custom_variables".into(), metadata.into());
    }
    if let Some(category) = category(email)? {
        fields.insert("category".into(), category.name().into());
    }

    let mut attachments = Vec::new();
    for file in clients.files(email).await? {
        let mut entry =
            json!({ "content": file.content, "filename": file.name, "type": file.mime });
        match file.content_id {
            Some(content_id) => {
                entry["disposition"] = "inline".into();
                entry["content_id"] = content_id.into();
            }
            None => entry["disposition"] = "attachment".into(),
        }
        attachments.push(entry);
    }
    if !attachments.is_empty() {
        fields.insert("attachments".into(), attachments.into());
    }

    if let Some(template) = email.option::<Template>()? {
        template_only(email, "Mailtrap")?;
        if !email.subject().is_empty() {
            return Err(refused(
                "a Mailtrap template supplies the email's subject, so the message can't set `subject`: remove it".to_owned(),
            ));
        }
        fields.insert("template_uuid".into(), template.uuid.into());
        if !template.variables.is_empty() {
            fields.insert("template_variables".into(), template.variables.into());
        }
    } else {
        fields.insert("subject".into(), email.subject().into());
    }

    Ok(body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sandbox_never_sends_through_the_sending_apis() {
        let url = |settings: Mailtrap| MailtrapTransport::new("mailtrap", settings).url();

        assert_eq!(
            url(Mailtrap::new("token").sandbox(42)).unwrap(),
            "https://sandbox.api.mailtrap.io/api/send/42"
        );
        assert_eq!(
            url(Mailtrap::new("token")
                .sandbox(42)
                .endpoint("https://mailtrap.proxy.test/"))
            .unwrap(),
            "https://mailtrap.proxy.test/api/send/42"
        );
        for sending in [
            "https://send.api.mailtrap.io",
            "https://BULK.api.mailtrap.io/",
        ] {
            let error = url(Mailtrap::new("token").sandbox(42).endpoint(sending)).unwrap_err();
            assert!(
                error.to_string().contains(
                    "remove its `endpoint`, or set it to https://sandbox.api.mailtrap.io"
                ),
                "{error}"
            );
        }
        // An origin set before the sandbox stays, whichever it is.
        assert_eq!(
            url(Mailtrap::new("token")
                .endpoint("https://mailtrap.proxy.test")
                .sandbox(42))
            .unwrap(),
            "https://mailtrap.proxy.test/api/send/42"
        );
        assert!(
            url(Mailtrap::new("token")
                .endpoint("https://bulk.api.mailtrap.io")
                .sandbox(42))
            .is_err()
        );
    }
}
