//! The webhooks' settings, and the settings of each service's mailers.

use std::fmt;
use std::str::FromStr;

#[cfg(any(
    feature = "mandrill",
    feature = "mailjet",
    feature = "mailersend",
    feature = "mailtrap",
    feature = "smtp"
))]
use laravel::config::mail::MailerConfig;
use laravel::config::{Env, Section};
#[cfg(feature = "smtp")]
use laravel::time::ExactDuration;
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
    /// within three days (MailerSend's limit), so the application refuses to start with
    /// `MAILERS_WEBHOOK_RETENTION_DAYS` under 4: a shorter retention would drop the services'
    /// retries. An older event could only be a captured delivery replayed after its events were
    /// pruned.
    #[env(with = retention_days, default = 7)]
    pub webhook_retention_days: u32,
    /// The key of the Mandrill webhook, from Settings → Webhooks.
    #[cfg(feature = "mandrill")]
    #[env("MANDRILL_WEBHOOK_KEY")]
    pub mandrill_webhook_key: Option<String>,
    /// The webhook's URL exactly as Mandrill has it, which Mandrill signs. Without it, the URL is
    /// `APP_URL` and the route's path. The application refuses to start with a
    /// `MANDRILL_WEBHOOK_URL` that isn't an `http` or `https` URL.
    #[cfg(feature = "mandrill")]
    #[env(with = mandrill_webhook_url)]
    pub mandrill_webhook_url: Option<String>,
    /// The basic auth password in the Mailjet webhook's URL, `https://mailjet:{secret}@example.com/..`:
    /// a random string of at least 32 characters, as anyone with it can post events. The
    /// application refuses to boot with a shorter one.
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

    /// Refuse a Mailjet secret short enough to guess, as it's the webhook's only check. The
    /// message leaves the secret out, which a problem in the environment would show.
    pub(crate) fn check(&self) -> laravel::Result<()> {
        #[cfg(feature = "mailjet")]
        if self
            .mailjet_webhook_secret
            .as_ref()
            .is_some_and(|secret| secret.chars().count() < MAILJET_SECRET_LENGTH)
        {
            return Err(laravel::Error::msg(format!(
                "MAILJET_WEBHOOK_SECRET is shorter than {MAILJET_SECRET_LENGTH} characters, and anyone who guesses it can post Mailjet events: set it to a random one, such as `openssl rand -hex 32` gives, in .env and in Mailjet's event URLs"
            )));
        }

        Ok(())
    }
}

/// The shortest retention that outlasts every service's retries: MailerSend's, three days.
const RETENTION_DAYS: u32 = 4;

/// The shortest Mailjet webhook secret: 128 bits, in hex.
#[cfg(feature = "mailjet")]
const MAILJET_SECRET_LENGTH: usize = 32;

/// `MAILERS_WEBHOOK_RETENTION_DAYS`, which can't be under `RETENTION_DAYS`.
fn retention_days(env: &Env) -> Option<u32> {
    env.get::<RetentionDays>("MAILERS_WEBHOOK_RETENTION_DAYS")
        .map(|days| days.0)
}

struct RetentionDays(u32);

impl FromStr for RetentionDays {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, String> {
        let days = value.parse::<u32>().map_err(|error| error.to_string())?;
        if days < RETENTION_DAYS {
            return Err(format!(
                "keep events at least {RETENTION_DAYS} days, as MailerSend retries a webhook for 3 and an event older than the retention is dropped as a replay"
            ));
        }

        Ok(Self(days))
    }
}

/// `MANDRILL_WEBHOOK_URL`, which must be a URL, kept exactly as written: it's what Mandrill signs.
#[cfg(feature = "mandrill")]
fn mandrill_webhook_url(env: &Env) -> Option<String> {
    env.get::<WebhookUrl>("MANDRILL_WEBHOOK_URL")
        .map(|url| url.0)
}

#[cfg(feature = "mandrill")]
struct WebhookUrl(String);

#[cfg(feature = "mandrill")]
impl FromStr for WebhookUrl {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, String> {
        match url::Url::parse(value) {
            Ok(url) if matches!(url.scheme(), "http" | "https") => Ok(Self(value.to_owned())),
            _ => Err(
                "set it to the webhook's URL exactly as Mandrill has it, such as https://example.com/laravel-mailers/mandrill"
                    .into(),
            ),
        }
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
    feature = "mailtrap",
    feature = "smtp"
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
    /// The API's origin, `https://mandrillapp.com`. Change it for a proxy or a test's server.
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
            endpoint: "https://mandrillapp.com".into(),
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

    /// Send requests to another origin, such as a proxy.
    ///
    /// ```
    /// let mandrill = laravel_mailers::Mandrill::new("md-key").endpoint("https://mandrill.proxy.test");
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
    /// The API's origin, `https://api.mailjet.com`. Change it for a proxy or a test's server.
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
    /// The API's origin, `https://api.mailersend.com`. Change it for a proxy or a test's server.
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
/// sends to the inbox `MAILTRAP_INBOX_ID` instead (see [`from_env`](Self::from_env)).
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
    /// The sandbox inbox, the number in its URL. An inbox while `sandbox` is false fails the
    /// send rather than send for real, as `from_env` has it when `MAILTRAP_SANDBOX` isn't set.
    pub inbox_id: Option<u64>,
    /// The API's origin: `https://send.api.mailtrap.io`, or `https://sandbox.api.mailtrap.io` for
    /// the sandbox. Change it for the bulk stream, `https://bulk.api.mailtrap.io`, a proxy or a
    /// test's server.
    pub endpoint: String,
}

/// The Email Sending API's origin.
#[cfg(feature = "mailtrap")]
const MAILTRAP_SENDING_ORIGIN: &str = "https://send.api.mailtrap.io";

/// The sandbox API's origin.
#[cfg(feature = "mailtrap")]
pub(crate) const MAILTRAP_SANDBOX_ORIGIN: &str = "https://sandbox.api.mailtrap.io";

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
            endpoint: MAILTRAP_SENDING_ORIGIN.into(),
        }
    }

    /// A mailer with the token in `MAILTRAP_API_KEY`. `MAILTRAP_SANDBOX=true` sends to the
    /// sandbox inbox `MAILTRAP_INBOX_ID`, and fails without one; `MAILTRAP_SANDBOX=false` sends
    /// for real, whatever the inbox. An inbox without `MAILTRAP_SANDBOX` fails to send rather
    /// than guess which was meant.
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
        let mut mailtrap = Self::new(any(env, &["MAILTRAP_API_KEY"]));
        // An inbox with `sandbox` false fails the send, unless the switch says false.
        mailtrap.inbox_id = env
            .get("MAILTRAP_INBOX_ID")
            .filter(|_| sandbox != Some(false));
        if sandbox == Some(true) {
            mailtrap.sandbox = true;
            mailtrap.endpoint = MAILTRAP_SANDBOX_ORIGIN.into();
        }

        mailtrap
    }

    /// Send to this sandbox inbox instead of the recipients, through the sandbox API unless
    /// `endpoint` says another origin.
    ///
    /// ```
    /// let mailtrap = laravel_mailers::Mailtrap::new("mailtrap-token").sandbox(2_345_678);
    /// assert_eq!(mailtrap.endpoint, "https://sandbox.api.mailtrap.io");
    /// ```
    #[must_use]
    pub fn sandbox(mut self, inbox_id: u64) -> Self {
        self.sandbox = true;
        self.inbox_id = Some(inbox_id);
        if self.endpoint == MAILTRAP_SENDING_ORIGIN {
            self.endpoint = MAILTRAP_SANDBOX_ORIGIN.into();
        }
        self
    }

    /// Send requests to another origin, such as Mailtrap's bulk stream or a proxy.
    ///
    /// ```
    /// let mailtrap = laravel_mailers::Mailtrap::new("mailtrap-token").endpoint("https://bulk.api.mailtrap.io");
    /// ```
    #[must_use]
    pub fn endpoint(mut self, endpoint: impl Into<String>) -> Self {
        self.endpoint = endpoint.into();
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

/// A mailer that sends over SMTP, with the `smtp` feature: to a self-hosted server, a provider's
/// relay, or Mailpit in development.
///
/// The provider defines the `smtp` mailer from `MAIL_HOST`, `MAIL_PORT`, `MAIL_USERNAME`,
/// `MAIL_PASSWORD`, `MAIL_ENCRYPTION` and `MAIL_TIMEOUT` (see [`from_env`](Self::from_env)). Add
/// another for a second server:
///
/// ```
/// use laravel::config::mail::Mail;
/// use laravel_mailers::{Encryption, Smtp};
///
/// let mut mail = Mail::default();
/// mail.add_mailer("relay", Smtp::new("smtp.example.com").encryption(Encryption::Tls).credentials("apps", "secret"));
/// ```
#[cfg(feature = "smtp")]
#[derive(Clone)]
pub struct Smtp {
    /// The server's host name or IP address. Over TLS, its certificate must name it.
    pub host: String,
    /// The port. `None` takes the encryption's: 465 for `Tls`, 587 for `StartTls`, 25 for `None`.
    pub port: Option<u16>,
    /// How the connection is encrypted.
    pub encryption: Encryption,
    /// The login's user name. Without one, the mailer sends without logging in.
    pub username: Option<String>,
    /// The login's password. `Debug` never shows it, nor does an error.
    pub password: Option<String>,
    /// How long one send may take, connecting included.
    pub timeout: ExactDuration,
}

#[cfg(feature = "smtp")]
impl Smtp {
    /// A mailer for this server, with STARTTLS on port 587, no login, and 60 seconds a send.
    ///
    /// ```
    /// let smtp = laravel_mailers::Smtp::new("smtp.example.com");
    /// ```
    pub fn new(host: impl Into<String>) -> Self {
        Self {
            host: host.into(),
            port: None,
            encryption: Encryption::StartTls,
            username: None,
            password: None,
            timeout: std::time::Duration::from_secs(60).into(),
        }
    }

    /// A mailer from Laravel's variables: `MAIL_HOST`, `MAIL_PORT`, `MAIL_USERNAME`,
    /// `MAIL_PASSWORD`, `MAIL_ENCRYPTION` (`tls`, `starttls` or `none`; `tls` unset on port 465,
    /// and `starttls` on any other) and `MAIL_TIMEOUT`, in seconds. Sending without a host fails;
    /// a value that doesn't parse stops the application.
    ///
    /// ```
    /// use laravel::config::Env;
    /// use laravel_mailers::{Encryption, Smtp};
    ///
    /// let smtp = Smtp::from_env(&Env::from_iter([("MAIL_HOST", "smtp.example.com"), ("MAIL_PORT", "465")]));
    /// assert_eq!(smtp.encryption, Encryption::Tls);
    /// ```
    pub fn from_env(env: &Env) -> Self {
        let port = env.get("MAIL_PORT");
        let mut smtp = Self::new(env.get::<String>("MAIL_HOST").unwrap_or_default());
        smtp.port = port;
        smtp.encryption = env.get("MAIL_ENCRYPTION").unwrap_or(if port == Some(465) {
            Encryption::Tls
        } else {
            Encryption::StartTls
        });
        smtp.username = env.get("MAIL_USERNAME");
        smtp.password = env.get("MAIL_PASSWORD");
        if let Some(seconds) = env.get("MAIL_TIMEOUT") {
            smtp.timeout = std::time::Duration::from_secs(seconds).into();
        }

        smtp
    }

    /// Connect to this port instead of the encryption's.
    ///
    /// ```
    /// let mailpit = laravel_mailers::Smtp::new("127.0.0.1").port(1025);
    /// ```
    #[must_use]
    pub const fn port(mut self, port: u16) -> Self {
        self.port = Some(port);
        self
    }

    /// Encrypt the connection this way.
    ///
    /// ```
    /// use laravel_mailers::{Encryption, Smtp};
    ///
    /// let smtp = Smtp::new("smtp.example.com").encryption(Encryption::Tls);
    /// ```
    #[must_use]
    pub const fn encryption(mut self, encryption: Encryption) -> Self {
        self.encryption = encryption;
        self
    }

    /// Log in with this user name and password, with `AUTH PLAIN` or `LOGIN`.
    ///
    /// ```
    /// let smtp = laravel_mailers::Smtp::new("smtp.example.com").credentials("apps", "secret");
    /// ```
    #[must_use]
    pub fn credentials(mut self, username: impl Into<String>, password: impl Into<String>) -> Self {
        self.username = Some(username.into());
        self.password = Some(password.into());
        self
    }

    /// Give each send this long, connecting included.
    ///
    /// ```
    /// use laravel::time::ToSpan;
    ///
    /// let smtp = laravel_mailers::Smtp::new("smtp.example.com").timeout(10.seconds());
    /// ```
    #[must_use]
    pub fn timeout(mut self, timeout: impl Into<ExactDuration>) -> Self {
        self.timeout = timeout.into();
        self
    }
}

#[cfg(feature = "smtp")]
impl fmt::Debug for Smtp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Smtp")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("encryption", &self.encryption)
            .field("username", &self.username)
            .field("password", &redacted(&self.password))
            .field("timeout", &self.timeout)
            .finish()
    }
}

#[cfg(feature = "smtp")]
impl From<Smtp> for MailerConfig {
    fn from(mailer: Smtp) -> Self {
        Self::custom("smtp").settings(mailer).into()
    }
}

/// How an SMTP mailer encrypts its connection, as `MAIL_ENCRYPTION` names it.
///
/// ```
/// use laravel_mailers::Encryption;
///
/// assert_eq!("starttls".parse::<Encryption>(), Ok(Encryption::StartTls));
/// ```
#[cfg(feature = "smtp")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Encryption {
    /// TLS from the first byte, `tls` (or `ssl`): usually port 465.
    Tls,
    /// Plain text until STARTTLS, which the server must offer, `starttls`: usually port 587.
    StartTls,
    /// None, `none`: for a server on the same machine or network, such as Mailpit. The password and
    /// the email travel as they are.
    None,
}

#[cfg(feature = "smtp")]
impl Encryption {
    /// The port its servers usually listen on.
    pub(crate) const fn port(self) -> u16 {
        match self {
            Self::Tls => 465,
            Self::StartTls => 587,
            Self::None => 25,
        }
    }
}

#[cfg(feature = "smtp")]
impl FromStr for Encryption {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, String> {
        match value.to_ascii_lowercase().as_str() {
            "tls" | "ssl" => Ok(Self::Tls),
            "starttls" => Ok(Self::StartTls),
            "none" => Ok(Self::None),
            _ => Err(
                "use `tls` (TLS from the start, usually port 465), `starttls` (usually port 587) or `none` (a local server such as Mailpit)"
                    .into(),
            ),
        }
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
            ("MAIL_PASSWORD", "smtp-secret-9"),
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
        #[cfg(feature = "smtp")]
        debug.push_str(&format!("{:?}", Smtp::from_env(&env)));

        for n in 1..=9 {
            assert!(!debug.contains(&format!("secret-{n}")), "{debug}");
        }
    }

    /// A retention shorter than MailerSend's three days of retries would drop them as replays,
    /// and 0 would drop every event: the application refuses to start, as with a value that
    /// isn't a number.
    #[test]
    fn a_retention_shorter_than_the_services_retries_stops_the_application() {
        for days in ["0", "1", "3"] {
            let env = Env::from_iter([("MAILERS_WEBHOOK_RETENTION_DAYS", days)]);
            let _ = MailersConfig::from_env(&env);
            let error = env.validate().unwrap_err().to_string();
            assert!(error.contains("keep events at least 4 days"), "{error}");
        }
        let env = Env::from_iter([("MAILERS_WEBHOOK_RETENTION_DAYS", "4")]);
        assert_eq!(MailersConfig::from_env(&env).webhook_retention_days, 4);
        assert!(env.validate().is_ok());
    }

    /// A Mandrill URL that isn't one would refuse every delivery as unsigned; a URL is kept as
    /// written, as Mandrill signs it.
    #[cfg(feature = "mandrill")]
    #[test]
    fn a_mandrill_webhook_url_that_isnt_one_stops_the_application() {
        for url in [
            "not a url",
            "example.com/laravel-mailers/mandrill",
            "ftp://example.com/",
        ] {
            let env = Env::from_iter([("MANDRILL_WEBHOOK_URL", url)]);
            let _ = MailersConfig::from_env(&env);
            let error = env.validate().unwrap_err().to_string();
            assert!(error.contains("exactly as Mandrill has it"), "{error}");
        }
        let url = "https://Example.com:443/laravel-mailers/mandrill";
        let env = Env::from_iter([("MANDRILL_WEBHOOK_URL", url)]);
        assert_eq!(
            MailersConfig::from_env(&env)
                .mandrill_webhook_url
                .as_deref(),
            Some(url)
        );
        assert!(env.validate().is_ok());
    }

    /// Mailjet's secret is its webhook's only check, so one short enough to guess stops the
    /// application, with a message that doesn't show it.
    #[cfg(feature = "mailjet")]
    #[test]
    fn a_short_mailjet_secret_is_refused_without_showing_it() {
        let config = |secret: &str| {
            MailersConfig::from_env(&Env::from_iter([("MAILJET_WEBHOOK_SECRET", secret)]))
        };

        let error = config("hunter2").check().unwrap_err().to_string();
        assert!(error.contains("shorter than 32 characters"), "{error}");
        assert!(!error.contains("hunter2"), "{error}");
        assert!(config(&"7".repeat(32)).check().is_ok());
        assert!(MailersConfig::from_env(&Env::default()).check().is_ok());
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

    /// The variables a Laravel PHP application's `.env` has, in any letter case for the
    /// encryption, and Sail's `null` for no value.
    #[cfg(feature = "smtp")]
    #[test]
    fn an_smtp_mailer_reads_laravels_variables() {
        let env = Env::from_iter([
            ("MAIL_HOST", "smtp.example.com"),
            ("MAIL_PORT", "2525"),
            ("MAIL_USERNAME", "apps"),
            ("MAIL_PASSWORD", "secret"),
            ("MAIL_ENCRYPTION", "STARTTLS"),
            ("MAIL_TIMEOUT", "5"),
        ]);
        let smtp = Smtp::from_env(&env);
        assert_eq!(smtp.host, "smtp.example.com");
        assert_eq!(smtp.port, Some(2525));
        assert_eq!(smtp.encryption, Encryption::StartTls);
        assert_eq!(smtp.username.as_deref(), Some("apps"));
        assert_eq!(smtp.password.as_deref(), Some("secret"));
        assert_eq!(smtp.timeout, 5.seconds());
        assert!(env.validate().is_ok());

        let mailpit = Smtp::from_env(&Env::from_iter([
            ("MAIL_HOST", "mailpit"),
            ("MAIL_PORT", "1025"),
            ("MAIL_USERNAME", "null"),
            ("MAIL_PASSWORD", "null"),
            ("MAIL_ENCRYPTION", "none"),
        ]));
        assert_eq!(mailpit.encryption, Encryption::None);
        assert_eq!((mailpit.username, mailpit.password), (None, None));
        assert_eq!(mailpit.timeout, 60.seconds());
    }

    /// Without `MAIL_ENCRYPTION`, the port decides, as in Laravel PHP: TLS on 465, STARTTLS on any
    /// other, never none. `ssl`, as Laravel PHP applications set it for 465, is `tls`.
    #[cfg(feature = "smtp")]
    #[test]
    fn an_smtp_mailers_encryption_follows_the_port_unless_set() {
        for (port, encryption) in [
            (None, Encryption::StartTls),
            (Some("465"), Encryption::Tls),
            (Some("587"), Encryption::StartTls),
            (Some("1025"), Encryption::StartTls),
        ] {
            let env = Env::from_iter(port.map(|port| ("MAIL_PORT", port)));
            assert_eq!(Smtp::from_env(&env).encryption, encryption, "{port:?}");
        }
        let env = Env::from_iter([("MAIL_ENCRYPTION", "ssl")]);
        assert_eq!(Smtp::from_env(&env).encryption, Encryption::Tls);
        assert_eq!(Smtp::from_env(&env).port, None);
        assert_eq!(Encryption::Tls.port(), 465);
    }

    /// A typo stops the application rather than send in plain text or to the wrong port, with
    /// what the variable takes.
    #[cfg(feature = "smtp")]
    #[test]
    fn an_smtp_variable_that_doesnt_parse_stops_the_application() {
        for (name, value, says) in [
            (
                "MAIL_ENCRYPTION",
                "tsl",
                "use `tls` (TLS from the start, usually port 465), `starttls` (usually port 587) or `none`",
            ),
            (
                "MAIL_PORT",
                "70000",
                "`MAIL_PORT` is set to `70000`, which is invalid",
            ),
            (
                "MAIL_TIMEOUT",
                "30s",
                "`MAIL_TIMEOUT` is set to `30s`, which is invalid",
            ),
        ] {
            let env = Env::from_iter([(name, value)]);
            let _ = Smtp::from_env(&env);
            let error = env.validate().unwrap_err().to_string();
            assert!(error.contains(says), "{error}");
        }
    }
}
