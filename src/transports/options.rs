//! The options every transport of this crate reads, so a mailable keeps them across services.

use laravel::mail::TransportOption;
use serde::{Deserialize, Serialize};

/// The kind of email, which the service files it under for its statistics and sends back with
/// its webhook events: Mandrill's and MailerSend's tag, Mailjet's campaign, Mailtrap's category.
///
/// ```
/// use laravel::mail::Message;
/// use laravel_mailers::Category;
///
/// let message = Message::new().subject("Your order shipped").with(Category::new("shipping"));
/// ```
///
/// One per email, as Mailjet and Mailtrap take one. Webhook events list it in `tags`. Other
/// transports, such as Resend, ignore it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Category(String);

impl Category {
    /// The category with this name, such as `password-reset`.
    ///
    /// ```
    /// let category = laravel_mailers::Category::new("password-reset");
    /// assert_eq!(category.name(), "password-reset");
    /// ```
    pub fn new(name: impl Into<String>) -> Self {
        Self(name.into())
    }

    /// The category's name.
    ///
    /// ```
    /// assert_eq!(laravel_mailers::Category::new("receipts").name(), "receipts");
    /// ```
    #[must_use]
    pub fn name(&self) -> &str {
        &self.0
    }
}

impl TransportOption for Category {
    const NAME: &'static str = "mailers.category";
}

/// Whether the service tracks this email's opens and clicks, instead of the account's or
/// domain's setting.
///
/// ```
/// use laravel::mail::Message;
/// use laravel_mailers::Tracking;
///
/// // A password reset: no tracking pixel, and links left as they are.
/// let message = Message::new().subject("Reset your password").with(Tracking::new().opens(false).clicks(false));
/// ```
///
/// Mandrill, Mailjet and MailerSend read it. Mailtrap only tracks per sending domain, in its
/// dashboard, so it ignores it, as other transports do.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tracking {
    pub(crate) opens: Option<bool>,
    pub(crate) clicks: Option<bool>,
}

impl Tracking {
    /// Leave both to the account's setting, until `opens` or `clicks` says otherwise.
    ///
    /// ```
    /// let tracking = laravel_mailers::Tracking::new().clicks(true);
    /// ```
    #[must_use]
    pub const fn new() -> Self {
        Self {
            opens: None,
            clicks: None,
        }
    }

    /// Track opens, with a pixel, or not.
    ///
    /// ```
    /// let tracking = laravel_mailers::Tracking::new().opens(false);
    /// ```
    #[must_use]
    pub const fn opens(mut self, track: bool) -> Self {
        self.opens = Some(track);
        self
    }

    /// Track clicks, by rewriting links, or not.
    ///
    /// ```
    /// let tracking = laravel_mailers::Tracking::new().clicks(false);
    /// ```
    #[must_use]
    pub const fn clicks(mut self, track: bool) -> Self {
        self.clicks = Some(track);
        self
    }
}

impl TransportOption for Tracking {
    const NAME: &'static str = "mailers.tracking";
}
