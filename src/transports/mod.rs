//! The transports, one file per service, and what they share.

#![cfg_attr(
    not(all(
        feature = "mandrill",
        feature = "mailjet",
        feature = "mailersend",
        feature = "mailtrap"
    )),
    allow(
        dead_code,
        reason = "the helpers serve the transports of the features turned on"
    )
)]

#[cfg(feature = "mailersend")]
pub mod mailersend;
#[cfg(feature = "mailjet")]
pub mod mailjet;
#[cfg(feature = "mailtrap")]
pub mod mailtrap;
#[cfg(feature = "mandrill")]
pub mod mandrill;
mod options;

use std::sync::LazyLock;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use laravel::http::client::{self, Client};
use laravel::mail::{Address, Email};
use laravel_queue::queue::delivery::{Refused, Rejection};
use serde_json::{Map, Value, json};

pub use options::{Category, Tracking};

/// The client the framework's own transports use: no redirects, so a key only reaches the
/// service, and no retries of its own, so a queued email's tries are the only ones.
pub(crate) static CLIENT: LazyLock<Client> = LazyLock::new(Client::for_provider);

/// An attachment as the services take one.
pub(crate) struct File {
    pub(crate) name: String,
    pub(crate) mime: String,
    /// The content ID of an inline image, for an email with HTML to show it in.
    pub(crate) content_id: Option<String>,
    /// The contents, in base64.
    pub(crate) content: String,
}

/// The email's attachments and inline images. Without HTML nothing shows an inline image, so it
/// goes as an attachment, as `Email::to_mime` does it.
pub(crate) async fn files(email: &Email) -> laravel::Result<Vec<File>> {
    let mut files = Vec::with_capacity(email.attachments().len());
    for attachment in email.attachments() {
        // ponytail: a URL attachment is read here with its own 25 MiB limit, not the email's
        // total; none of the four services fetches a URL itself.
        let content = STANDARD.encode(attachment.bytes().await?);
        files.push(File {
            name: attachment.file_name().to_owned(),
            mime: attachment.mime_type().to_owned(),
            content_id: attachment
                .content_id()
                .filter(|_| email.html().is_some())
                .map(str::to_owned),
            content,
        });
    }

    Ok(files)
}

/// An address as `{"email", "name"}`, the name left out when there's none.
pub(crate) fn address(address: &Address) -> Value {
    let mut entry = json!({ "email": address.email() });
    if let Some(name) = address.name() {
        entry["name"] = name.into();
    }

    entry
}

/// Addresses as `[{"email", "name"}]`.
pub(crate) fn addresses(list: &[Address]) -> Value {
    list.iter().map(address).collect()
}

/// Fail the send while the mailer's credential `value` is empty, naming the variable that sets it.
pub(crate) fn require(value: &str, mailer: &str, variable: &'static str) -> laravel::Result<()> {
    if value.is_empty() {
        return Err(crate::Error::NotConfigured {
            mailer: mailer.to_owned(),
            variable,
        }
        .into());
    }

    Ok(())
}

/// The email's tags as a JSON object: Laravel's tags are names and values, which these
/// services call metadata.
pub(crate) fn metadata(email: &Email) -> Map<String, Value> {
    email
        .tags()
        .iter()
        .map(|(name, value)| (name.clone(), value.clone().into()))
        .collect()
}

/// The custom headers as a JSON object.
pub(crate) fn headers(email: &Email) -> Map<String, Value> {
    email
        .headers()
        .iter()
        .map(|(name, value)| (name.clone(), value.clone().into()))
        .collect()
}

/// The single reply-to address of a service that takes one.
pub(crate) fn one_reply_to<'a>(
    email: &'a Email,
    service: &str,
) -> laravel::Result<Option<&'a Address>> {
    match email.reply_to() {
        [] => Ok(None),
        [address] => Ok(Some(address)),
        many => Err(refused(format!(
            "{service} takes one reply-to address, and the email has {}: keep one `reply_to`",
            many.len()
        ))),
    }
}

/// Refuse a template email that also has a body, as Resend does.
pub(crate) fn template_only(email: &Email, service: &str) -> laravel::Result<()> {
    if email.html().is_some() || email.text().is_some() {
        return Err(refused(format!(
            "a {service} template supplies the email's body, so the message can't set `html`, `text` or `view`"
        )));
    }

    Ok(())
}

/// The service's error response, carrying the response so a queued email retries a rate limit
/// or an outage and stops after any other `4xx`; `refused` stops it whatever the status.
pub(crate) fn rejection(
    service: &'static str,
    response: client::Response,
    message: String,
    refused: bool,
) -> laravel::Error {
    let rejection = Rejection::new(service, "email", response, message);
    laravel::Error::new(
        500,
        if refused {
            rejection.refused()
        } else {
            rejection
        },
    )
}

/// A message that sending again can't deliver, such as one the service refused every recipient
/// of. A queued email fails without another attempt.
pub(crate) fn refused(message: String) -> laravel::Error {
    laravel::Error::new(500, Refused(message))
}

/// A request that got no response, which a queued email retries.
pub(crate) fn unreachable(service: &str, error: client::Error) -> laravel::Error {
    laravel::Error::from(error).context(format!("couldn't send the email to {service}"))
}

/// The response's text, for an error without the JSON the service documents.
pub(crate) fn text(response: &client::Response) -> String {
    response.text().trim().to_owned()
}
