//! The Laravel events the services' webhooks become. Each is dispatched once per webhook event,
//! from the transaction that marks the event processed, so its listeners run once that's
//! committed. A listener that must not be lost should be queued (`#[listener(queued)]`) or run
//! in that transaction (`#[listener(at_dispatch)]`, which rolls the mark back when it fails): a
//! failing listener that's neither is reported, and the event isn't delivered again.

use std::collections::BTreeMap;
use std::fmt;

use laravel::event::Event;
use laravel::queue::Queueable;
use laravel::time::Timestamp;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The service a webhook event came from.
///
/// ```
/// use laravel_mailers::Service;
///
/// assert_eq!(Service::MailerSend.to_string(), "mailersend");
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[non_exhaustive]
pub enum Service {
    /// Mandrill (Mailchimp Transactional).
    Mandrill,
    /// Mailjet.
    Mailjet,
    /// MailerSend.
    MailerSend,
    /// Mailtrap.
    Mailtrap,
}

impl Service {
    /// The service's name in the webhook's path and the mailer's name, such as `mailersend`.
    ///
    /// ```
    /// assert_eq!(laravel_mailers::Service::Mandrill.as_str(), "mandrill");
    /// ```
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Mandrill => "mandrill",
            Self::Mailjet => "mailjet",
            Self::MailerSend => "mailersend",
            Self::Mailtrap => "mailtrap",
        }
    }
}

impl fmt::Display for Service {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Which Laravel event a webhook event becomes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Kind {
    Delivered,
    Bounced,
    Complained,
    Opened,
    Clicked,
    Unsubscribed,
    Deferred,
    Rejected,
}

impl Kind {
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Delivered => "delivered",
            Self::Bounced => "bounced",
            Self::Complained => "complained",
            Self::Opened => "opened",
            Self::Clicked => "clicked",
            Self::Unsubscribed => "unsubscribed",
            Self::Deferred => "deferred",
            Self::Rejected => "rejected",
        }
    }
}

/// A webhook event as every service's becomes, which the store keeps and the job dispatches.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Activity {
    pub(crate) kind: Kind,
    pub(crate) service: Service,
    pub(crate) event_id: String,
    pub(crate) message_id: String,
    pub(crate) recipient: String,
    pub(crate) at: Timestamp,
    pub(crate) tags: Vec<String>,
    pub(crate) metadata: BTreeMap<String, String>,
    pub(crate) reason: Option<String>,
    pub(crate) hard: bool,
    pub(crate) url: Option<String>,
    pub(crate) payload: Value,
}

impl Activity {
    /// The key the store keeps the event under, `{service}:{event_id}`.
    pub(crate) fn key(&self) -> String {
        format!("{}:{}", self.service, self.event_id)
    }

    /// Dispatch the Laravel event this is.
    pub(crate) async fn dispatch(self) -> laravel::Result<()> {
        match self.kind {
            Kind::Delivered => Delivered::from(self).dispatch().await,
            Kind::Bounced => Bounced::from(self).dispatch().await,
            Kind::Complained => Complained::from(self).dispatch().await,
            Kind::Opened => Opened::from(self).dispatch().await,
            Kind::Clicked => Clicked::from(self).dispatch().await,
            Kind::Unsubscribed => Unsubscribed::from(self).dispatch().await,
            Kind::Deferred => Deferred::from(self).dispatch().await,
            Kind::Rejected => Rejected::from(self).dispatch().await,
        }
    }
}

/// Defines each event with the fields every event has, and its own.
macro_rules! events {
    ($(
        $(#[$meta:meta])*
        $name:ident { $($(#[$field_meta:meta])* $field:ident: $type:ty),* $(,)? }
    )*) => {$(
        $(#[$meta])*
        #[derive(Debug, Clone, PartialEq, Event, Queueable, Serialize, Deserialize)]
        pub struct $name {
            /// The service that sent the webhook.
            pub service: Service,
            /// The service's ID for the event, or a SHA-256 of it where the service gives none
            /// (Mandrill, Mailjet). Each is dispatched once.
            pub event_id: String,
            /// The service's ID for the message, which a send through the mailer returned for
            /// its first recipient. Mandrill and Mailjet give each recipient their own.
            pub message_id: String,
            /// The recipient's address, to suppress or follow up on.
            pub recipient: String,
            /// When it happened, as the service says.
            pub at: Timestamp,
            /// The service's tags, which hold the email's `Category`.
            pub tags: Vec<String>,
            /// The email's `tag` names and values, as the service kept them.
            pub metadata: BTreeMap<String, String>,
            /// Why, as the service puts it, when it says: a bounce's SMTP reply, a rejection's
            /// reason, a complaint's source.
            pub reason: Option<String>,
            $($(#[$field_meta])* pub $field: $type,)*
            /// The service's event, as it sent it.
            pub payload: Value,
        }

        impl From<Activity> for $name {
            fn from(activity: Activity) -> Self {
                Self {
                    service: activity.service,
                    event_id: activity.event_id,
                    message_id: activity.message_id,
                    recipient: activity.recipient,
                    at: activity.at,
                    tags: activity.tags,
                    metadata: activity.metadata,
                    reason: activity.reason,
                    $($field: activity.$field,)*
                    payload: activity.payload,
                }
            }
        }
    )*};
}

events! {
    /// The recipient's mail server accepted the email.
    ///
    /// ```no_run
    /// use laravel::event::{Event, listener};
    ///
    /// #[listener]
    /// pub async fn delivered(event: Event<laravel_mailers::Delivered>) {
    ///     tracing::info!(message = event.message_id, "delivered");
    /// }
    /// ```
    Delivered {}

    /// The email bounced: for good (`hard`), so stop sending to the address, or for now.
    ///
    /// ```no_run
    /// use laravel::event::{Event, listener};
    ///
    /// #[listener]
    /// pub async fn bounced(event: Event<laravel_mailers::Bounced>) {
    ///     if event.hard {
    ///         tracing::warn!(recipient = event.recipient, reason = ?event.reason, "suppress this address");
    ///     }
    /// }
    /// ```
    Bounced {
        /// Whether the address can't receive email (a hard bounce), rather than not right now.
        hard: bool,
    }

    /// The recipient marked the email as spam. Stop sending to the address.
    ///
    /// ```no_run
    /// use laravel::event::{Event, listener};
    ///
    /// #[listener]
    /// pub async fn complained(event: Event<laravel_mailers::Complained>) {
    ///     tracing::warn!(recipient = event.recipient, "suppress this address");
    /// }
    /// ```
    Complained {}

    /// The recipient opened the email, as its tracking pixel tells.
    ///
    /// ```no_run
    /// use laravel::event::{Event, listener};
    ///
    /// #[listener]
    /// pub async fn opened(event: Event<laravel_mailers::Opened>) {
    ///     tracing::info!(message = event.message_id, at = %event.at, "opened");
    /// }
    /// ```
    Opened {}

    /// The recipient clicked a tracked link.
    ///
    /// ```no_run
    /// use laravel::event::{Event, listener};
    ///
    /// #[listener]
    /// pub async fn clicked(event: Event<laravel_mailers::Clicked>) {
    ///     tracing::info!(url = ?event.url, "clicked");
    /// }
    /// ```
    Clicked {
        /// The link clicked.
        url: Option<String>,
    }

    /// The recipient unsubscribed through the service's link. Stop sending them this kind of
    /// email.
    ///
    /// ```no_run
    /// use laravel::event::{Event, listener};
    ///
    /// #[listener]
    /// pub async fn unsubscribed(event: Event<laravel_mailers::Unsubscribed>) {
    ///     tracing::info!(recipient = event.recipient, "unsubscribed");
    /// }
    /// ```
    Unsubscribed {}

    /// The recipient's server put off the email, and the service tries again (Mandrill and
    /// MailerSend report it).
    ///
    /// ```no_run
    /// use laravel::event::{Event, listener};
    ///
    /// #[listener]
    /// pub async fn deferred(event: Event<laravel_mailers::Deferred>) {
    ///     tracing::info!(reason = ?event.reason, "deferred");
    /// }
    /// ```
    Deferred {}

    /// The service didn't send the email to the recipient, such as an address on its
    /// suppression list or blocked by its policy.
    ///
    /// ```no_run
    /// use laravel::event::{Event, listener};
    ///
    /// #[listener]
    /// pub async fn rejected(event: Event<laravel_mailers::Rejected>) {
    ///     tracing::warn!(recipient = event.recipient, reason = ?event.reason, "not sent");
    /// }
    /// ```
    Rejected {}
}
