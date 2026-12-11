//! The webhooks' settings, and the settings of each service's mailers.

use std::fmt;

use laravel::config::Section;
#[cfg(any(
    feature = "mandrill",
    feature = "mailjet",
    feature = "mailersend",
    feature = "mailtrap"
))]
use laravel::config::{Env, mail::MailerConfig};
use laravel::time::{Timestamp, ToSpan};

/// Where the webhooks are, the secrets that prove each service sent them, and how long their
/// events are kept.
///
/// A service's webhook answers `404` until its secret is set.
///
/// ```
/// use laravel::config::Env;
/// use laravel_mailers::MailersConfig;
///
/// let config = MailersConfig::from_env(&Env::from_iter([("MAILERS_WEBHOOK_PATH", "/webhooks/mail")]));
///
/// assert_eq!(config.webhook_path, "/webhooks/mail");
/// assert_eq!(config.webhook_retention_days, 7);
/// ```
#[derive(Clone, Section)]
pub struct MailersConfig {
    /// The prefix of the webhook routes, which are `{webhook_path}/{service}`.
    #[env("MAILERS_WEBHOOK_PATH", default = "/laravel-mailers")]
    pub webhook_path: String,
    /// How many days `mailers:prune` keeps processed webhook events for, and how old an event the
    /// webhooks take. Each event is stored to recognize a retry, and every service stops retrying
    /// within three days (MailerSend's limit), so keep it longer than that. An older event could
    /// only be a captured delivery replayed after its events were pruned.
    #[env("MAILERS_WEBHOOK_RETENTION_DAYS", default = 7)]
    pub webhook_retention_days: u32,
    /// The key of the Mandrill webhook, from Settings → Webhooks.
    #[cfg(feature = "mandrill")]
    #[env("MANDRILL_WEBHOOK_KEY")]
    pub mandrill_webhook_key: Option<String>,
    /// The webhook's URL exactly as Mandrill has it, which Mandrill signs. Without it, the URL is
    /// `APP_URL` and the route's path.
    #[cfg(feature = "mandrill")]
    #[env("MANDRILL_WEBHOOK_URL")]
    pub mandrill_webhook_url: Option<String>,
    /// The basic auth password in the Mailjet webhook's URL, `https://mailjet:{secret}@example.com/..`:
    /// a long random string, as anyone with it can post events.
    #[cfg(feature = "mailjet")]
    #[env("MAILJET_WEBHOOK_SECRET")]
    pub mailjet_webhook_secret: Option<String>,
    /// The MailerSend webhook's signing secret.
    #[cfg(feature = "mailersend")]
    #[env("MAILERSEND_WEBHOOK_SECRET")]
    pub mailersend_webhook_secret: Option<String>,
    /// The Mailtrap webhook's signing secret.
    #[cfg(feature = "mailtrap")]
    #[env("MAILTRAP_WEBHOOK_SECRET")]
    pub mailtrap_webhook_secret: Option<String>,
}

impl MailersConfig {
    /// The start of the retention: processed events received before it are pruned, and events
    /// that happened before it are refused.
    pub(crate) fn retained_since(&self) -> laravel::Result<Timestamp> {
        Ok(laravel::now()
            .checked_sub(i64::from(self.webhook_retention_days).days())?
            .timestamp())
    }
}

impl fmt::Debug for MailersConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut debug = f.debug_struct("MailersConfig");
        debug
            .field("webhook_path", &self.webhook_path)
            .field("webhook_retention_days", &self.webhook_retention_days);
        #[cfg(feature = "mandrill")]
        debug
            .field(
                "mandrill_webhook_key",
                &redacted(&self.mandrill_webhook_key),
            )
            .field("mandrill_webhook_url", &self.mandrill_webhook_url);
        #[cfg(feature = "mailjet")]
        debug.field(
            "mailjet_webhook_secret",
            &redacted(&self.mailjet_webhook_secret),
        );
        #[cfg(feature = "mailersend")]
        debug.field(
            "mailersend_webhook_secret",
            &redacted(&self.mailersend_webhook_secret),
        );
        #[cfg(feature = "mailtrap")]
        debug.field(
            "mailtrap_webhook_secret",
            &redacted(&self.mailtrap_webhook_secret),
        );
        debug.finish()
    }
}

#[cfg(any(
    feature = "mandrill",
    feature = "mailjet",
    feature = "mailersend",
    feature = "mailtrap"
))]
fn redacted(secret: &Option<String>) -> Option<&'static str> {
    secret.as_ref().map(|_| "[redacted]")
}

/// A mailer that sends through Mandrill (Mailchimp Transactional), with the `mandrill` feature.
///
/// The provider defines the `mandrill` mailer from `MANDRILL_API_KEY`. Add another for a second
/// account, as with `laravel::config::mail::Resend`:
///
/// ```
/// use laravel::config::mail::Mail;
/// use laravel_mailers::Mandrill;
///
/// let mut mail = Mail::default();
/// mail.add_mailer("marketing", Mandrill::new("md-marketing-key"));
/// ```
#[cfg(feature = "mandrill")]
#[derive(Clone)]
pub struct Mandrill {
    /// The API key. `Debug` never shows it.
    pub key: String,
    /// The API's base URL, `https://mandrillapp.com/api/1.0`. Change it for a proxy.
    pub endpoint: String,
}

#[cfg(feature = "mandrill")]
impl Mandrill {
    /// A mailer with this API key.
    ///
    /// ```
    /// let mandrill = laravel_mailers::Mandrill::new("md-key");
    /// ```
    pub fn new(key: impl Into<String>) -> Self {
        Self {
            key: key.into(),
            endpoint: "https://mandrillapp.com/api/1.0".into(),
        }
    }

    /// A mailer with the key in `MANDRILL_API_KEY`, or `MANDRILL_SECRET` as
    /// therobfonz/laravel-mandrill-driver names it. Sending without a key fails.
    ///
    /// ```
    /// use laravel::config::Env;
    ///
    /// let mandrill = laravel_mailers::Mandrill::from_env(&Env::from_iter([("MANDRILL_SECRET", "md-key")]));
    /// assert_eq!(mandrill.key, "md-key");
    /// ```
    pub fn from_env(env: &Env) -> Self {
        Self::new(any(env, &["MANDRILL_API_KEY", "MANDRILL_SECRET"]))
    }

    /// Send requests to another base URL, such as a proxy.
    ///
    /// ```
    /// let mandrill = laravel_mailers::Mandrill::new("md-key").endpoint("https://mandrill.proxy.test/api/1.0");
    /// ```
    #[must_use]
    pub fn endpoint(mut self, endpoint: impl Into<String>) -> Self {
        self.endpoint = endpoint.into();
        self
    }
}

#[cfg(feature = "mandrill")]
impl fmt::Debug for Mandrill {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Mandrill")
            .field("key", &"[redacted]")
            .field("endpoint", &self.endpoint)
            .finish()
    }
}

#[cfg(feature = "mandrill")]
impl From<Mandrill> for MailerConfig {
    fn from(mailer: Mandrill) -> Self {
        Self::custom("mandrill").settings(mailer).into()
    }
}

/// A mailer that sends through Mailjet's Send API v3.1, with the `mailjet` feature.
///
/// The provider defines the `mailjet` mailer from `MAILJET_API_KEY` and `MAILJET_SECRET_KEY`.
///
/// ```
/// use laravel::config::mail::Mail;
/// use laravel_mailers::Mailjet;
///
/// let mut mail = Mail::default();
/// mail.add_mailer("newsletters", Mailjet::new("api-key", "secret-key"));
/// ```
#[cfg(feature = "mailjet")]
#[derive(Clone)]
pub struct Mailjet {
    /// The API key, Mailjet's user name for the API.
    pub key: String,
    /// The secret key. `Debug` never shows it.
    pub secret: String,
    /// The API's origin, `https://api.mailjet.com`. Change it for a proxy.
    pub endpoint: String,
}

#[cfg(feature = "mailjet")]
impl Mailjet {
    /// A mailer with this API key and secret key.
    ///
    /// ```
    /// let mailjet = laravel_mailers::Mailjet::new("api-key", "secret-key");
    /// ```
    pub fn new(key: impl Into<String>, secret: impl Into<String>) -> Self {
        Self {
            key: key.into(),
            secret: secret.into(),
            endpoint: "https://api.mailjet.com".into(),
        }
    }

    /// A mailer with the keys in `MAILJET_API_KEY` and `MAILJET_SECRET_KEY`, or `MAILJET_APIKEY`
    /// and `MAILJET_APISECRET` as mailjet/laravel-mailjet names them.
    ///
    /// ```
    /// use laravel::config::Env;
    ///
    /// let env = Env::from_iter([("MAILJET_APIKEY", "api-key"), ("MAILJET_APISECRET", "secret-key")]);
    /// assert_eq!(laravel_mailers::Mailjet::from_env(&env).key, "api-key");
    /// ```
    pub fn from_env(env: &Env) -> Self {
        Self::new(
            any(env, &["MAILJET_API_KEY", "MAILJET_APIKEY"]),
            any(env, &["MAILJET_SECRET_KEY", "MAILJET_APISECRET"]),
        )
    }

    /// Send requests to another origin, such as a proxy.
    ///
    /// ```
    /// let mailjet = laravel_mailers::Mailjet::new("api-key", "secret-key").endpoint("https://mailjet.proxy.test");
    /// ```
    #[must_use]
    pub fn endpoint(mut self, endpoint: impl Into<String>) -> Self {
        self.endpoint = endpoint.into();
        self
    }
}

#[cfg(feature = "mailjet")]
impl fmt::Debug for Mailjet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Mailjet")
            .field("key", &self.key)
            .field("secret", &"[redacted]")
            .field("endpoint", &self.endpoint)
            .finish()
    }
}

#[cfg(feature = "mailjet")]
impl From<Mailjet> for MailerConfig {
    fn from(mailer: Mailjet) -> Self {
        Self::custom("mailjet").settings(mailer).into()
    }
}

/// A mailer that sends through MailerSend's email API, with the `mailersend` feature.
///
/// The provider defines the `mailersend` mailer from `MAILERSEND_API_KEY`.
///
/// ```
/// use laravel::config::mail::Mail;
/// use laravel_mailers::MailerSend;
///
/// let mut mail = Mail::default();
/// mail.add_mailer("billing", MailerSend::new("mlsn.billing-key"));
/// ```
#[cfg(feature = "mailersend")]
#[derive(Clone)]
pub struct MailerSend {
    /// The API token. `Debug` never shows it.
    pub key: String,
    /// The API's origin, `https://api.mailersend.com`. Change it for a proxy.
    pub endpoint: String,
}

#[cfg(feature = "mailersend")]
impl MailerSend {
    /// A mailer with this API token.
    ///
    /// ```
    /// let mailersend = laravel_mailers::MailerSend::new("mlsn.key");
    /// ```
    pub fn new(key: impl Into<String>) -> Self {
        Self {
            key: key.into(),
            endpoint: "https://api.mailersend.com".into(),
        }
    }

    /// A mailer with the token in `MAILERSEND_API_KEY`.
    ///
    /// ```
    /// use laravel::config::Env;
    ///
    /// let env = Env::from_iter([("MAILERSEND_API_KEY", "mlsn.key")]);
    /// assert_eq!(laravel_mailers::MailerSend::from_env(&env).key, "mlsn.key");
    /// ```
    pub fn from_env(env: &Env) -> Self {
        Self::new(any(env, &["MAILERSEND_API_KEY"]))
    }

    /// Send requests to another origin, such as a proxy.
    ///
    /// ```
    /// let mailersend = laravel_mailers::MailerSend::new("mlsn.key").endpoint("https://mailersend.proxy.test");
    /// ```
    #[must_use]
    pub fn endpoint(mut self, endpoint: impl Into<String>) -> Self {
        self.endpoint = endpoint.into();
        self
    }
}

#[cfg(feature = "mailersend")]
impl fmt::Debug for MailerSend {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MailerSend")
            .field("key", &"[redacted]")
            .field("endpoint", &self.endpoint)
            .finish()
    }
}

#[cfg(feature = "mailersend")]
impl From<MailerSend> for MailerConfig {
    fn from(mailer: MailerSend) -> Self {
        Self::custom("mailersend").settings(mailer).into()
    }
}

/// A mailer that sends through Mailtrap's Email Sending API, or into a Mailtrap sandbox (testing
/// inbox), with the `mailtrap` feature.
///
/// The provider defines the `mailtrap` mailer from `MAILTRAP_API_KEY`; `MAILTRAP_SANDBOX=true`
/// sends to the inbox `MAILTRAP_INBOX_ID` instead.
///
/// ```
/// use laravel::config::mail::Mail;
/// use laravel_mailers::Mailtrap;
///
/// let mut mail = Mail::default();
/// mail.add_mailer("staging", Mailtrap::new("mailtrap-token").sandbox(2_345_678));
/// ```
#[cfg(feature = "mailtrap")]
#[derive(Clone)]
pub struct Mailtrap {
    /// The API token. `Debug` never shows it.
    pub key: String,
    /// Whether email goes to the sandbox inbox `inbox_id` instead of its recipients.
    pub sandbox: bool,
    /// The sandbox inbox, the number in its URL. With `sandbox` false, an inbox fails the send:
    /// it means the sandbox was meant.
    pub inbox_id: Option<u64>,
    /// Another origin, such as `https://bulk.api.mailtrap.io` for the bulk stream. `None` is
    /// `https://send.api.mailtrap.io`, or `https://sandbox.api.mailtrap.io` for the sandbox.
    pub endpoint: Option<String>,
}

#[cfg(feature = "mailtrap")]
impl Mailtrap {
    /// A mailer that sends through the Email Sending API with this token.
    ///
    /// ```
    /// let mailtrap = laravel_mailers::Mailtrap::new("mailtrap-token");
    /// ```
    pub fn new(key: impl Into<String>) -> Self {
        Self {
            key: key.into(),
            sandbox: false,
            inbox_id: None,
            endpoint: None,
        }
    }

    /// A mailer with the token in `MAILTRAP_API_KEY`, sending to the sandbox inbox
    /// `MAILTRAP_INBOX_ID` when `MAILTRAP_SANDBOX` is true. A sandbox without an inbox, and an
    /// inbox without `MAILTRAP_SANDBOX`, fail to send rather than send for real;
    /// `MAILTRAP_SANDBOX=false` sends for real whatever the inbox.
    ///
    /// ```
    /// use laravel::config::Env;
    ///
    /// let env = Env::from_iter([("MAILTRAP_API_KEY", "token"), ("MAILTRAP_SANDBOX", "true"), ("MAILTRAP_INBOX_ID", "42")]);
    /// let mailtrap = laravel_mailers::Mailtrap::from_env(&env);
    /// assert!(mailtrap.sandbox && mailtrap.inbox_id == Some(42));
    /// ```
    pub fn from_env(env: &Env) -> Self {
        let sandbox = env.get("MAILTRAP_SANDBOX");
        Self {
            sandbox: sandbox.unwrap_or(false),
            // An inbox with `sandbox` false fails the send, unless the switch says false.
            inbox_id: env
                .get("MAILTRAP_INBOX_ID")
                .filter(|_| sandbox != Some(false)),
            ..Self::new(any(env, &["MAILTRAP_API_KEY"]))
        }
    }

    /// Send to this sandbox inbox instead of the recipients.
    ///
    /// ```
    /// let mailtrap = laravel_mailers::Mailtrap::new("mailtrap-token").sandbox(2_345_678);
    /// ```
    #[must_use]
    pub const fn sandbox(mut self, inbox_id: u64) -> Self {
        self.sandbox = true;
        self.inbox_id = Some(inbox_id);
        self
    }

    /// Send requests to another origin, such as Mailtrap's bulk stream or a proxy.
    ///
    /// ```
    /// let mailtrap = laravel_mailers::Mailtrap::new("mailtrap-token").endpoint("https://bulk.api.mailtrap.io");
    /// ```
    #[must_use]
    pub fn endpoint(mut self, endpoint: impl Into<String>) -> Self {
        self.endpoint = Some(endpoint.into());
        self
    }
}

#[cfg(feature = "mailtrap")]
impl fmt::Debug for Mailtrap {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Mailtrap")
            .field("key", &"[redacted]")
            .field("sandbox", &self.sandbox)
            .field("inbox_id", &self.inbox_id)
            .field("endpoint", &self.endpoint)
            .finish()
    }
}

#[cfg(feature = "mailtrap")]
impl From<Mailtrap> for MailerConfig {
    fn from(mailer: Mailtrap) -> Self {
        Self::custom("mailtrap").settings(mailer).into()
    }
}

/// The first of these variables that's set, or an empty string.
#[cfg(any(
    feature = "mandrill",
    feature = "mailjet",
    feature = "mailersend",
    feature = "mailtrap"
))]
fn any(env: &Env, names: &[&str]) -> String {
    names
        .iter()
        .find_map(|name| env.get::<String>(name))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use laravel::config::Env;

    use super::*;

    #[test]
    fn keys_and_secrets_stay_out_of_debug_output() {
        let env = Env::from_iter([
            ("MANDRILL_API_KEY", "md-secret-1"),
            ("MAILJET_API_KEY", "mj-public"),
            ("MAILJET_SECRET_KEY", "mj-secret-2"),
            ("MAILERSEND_API_KEY", "mlsn.secret-3"),
            ("MAILTRAP_API_KEY", "mt-secret-4"),
            ("MANDRILL_WEBHOOK_KEY", "hook-secret-5"),
            ("MAILJET_WEBHOOK_SECRET", "hook-secret-6"),
            ("MAILERSEND_WEBHOOK_SECRET", "hook-secret-7"),
            ("MAILTRAP_WEBHOOK_SECRET", "hook-secret-8"),
        ]);
        #[allow(unused_mut, reason = "each feature adds its mailer's settings")]
        let mut debug = format!("{:?}", MailersConfig::from_env(&env));
        #[cfg(feature = "mandrill")]
        debug.push_str(&format!("{:?}", Mandrill::from_env(&env)));
        #[cfg(feature = "mailjet")]
        debug.push_str(&format!("{:?}", Mailjet::from_env(&env)));
        #[cfg(feature = "mailersend")]
        debug.push_str(&format!("{:?}", MailerSend::from_env(&env)));
        #[cfg(feature = "mailtrap")]
        debug.push_str(&format!("{:?}", Mailtrap::from_env(&env)));

        for n in 1..=8 {
            assert!(!debug.contains(&format!("secret-{n}")), "{debug}");
        }
    }

    /// A typo in the sandbox switch can't send staging's email for real: the framework refuses
    /// to start with a variable that doesn't parse.
    #[cfg(feature = "mailtrap")]
    #[test]
    fn a_sandbox_switch_that_isnt_a_boolean_stops_the_application() {
        for (value, sandbox) in [("true", true), ("1", true), ("yes", true), ("off", false)] {
            let env = Env::from_iter([("MAILTRAP_SANDBOX", value)]);
            assert_eq!(Mailtrap::from_env(&env).sandbox, sandbox, "{value}");
            assert!(env.validate().is_ok());
        }
        let env = Env::from_iter([("MAILTRAP_SANDBOX", "ture")]);
        let _ = Mailtrap::from_env(&env);
        assert!(env.validate().is_err());
    }
}
