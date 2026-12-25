//! SMTP: the transport, which sends the email's MIME over connections it keeps open for the next
//! send.

use std::borrow::Cow;
use std::error::Error as _;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use laravel::axum::body::Bytes;
use laravel::mail::{Address, Attachment, Email, SentMessage, Transport};
use lettre::address::Envelope;
use lettre::transport::smtp::Error as SmtpError;
use lettre::transport::smtp::authentication::{Credentials, Mechanism};
use lettre::transport::smtp::client::{AsyncSmtpConnection, Tls, TlsParameters};
use lettre::transport::smtp::extension::ClientId;
use mail_builder::MessageBuilder;
use mail_builder::headers::address::Address as MimeAddress;
use mail_builder::headers::date::Date;
use mail_builder::headers::message_id::MessageId;
use mail_builder::headers::text::Text;
use mail_builder::mime::{BodyPart, MimePart};

use super::{Downloads, refused};
use crate::{Encryption, Smtp};

/// How long a connection waits for the next send. Servers close idle connections after a few
/// minutes, and a NAT can drop one without a word, which a send would wait on.
const IDLE: Duration = Duration::from_secs(60);

/// The most connections kept open between sends. A send that finds none opens another, so as
/// many sends go at once as the application makes.
// ponytail: no cap on connections at once; a server's 421 for too many is retried. Add a
// semaphore if a server's limit makes that common.
const KEPT: usize = 10;

/// How long a kept connection has to answer `NOOP` before a send opens a new one.
const CHECK: Duration = Duration::from_secs(5);

/// The logins with a password, which every server that takes one offers.
const MECHANISMS: &[Mechanism] = &[Mechanism::Plain, Mechanism::Login];

/// Sends email to an SMTP server. Connections are this application's own, as the other
/// transports' HTTP clients are, and are dropped without a task of their own, so an application
/// dropped outside its runtime doesn't panic, as lettre's pool would.
pub(crate) struct SmtpTransport {
    mailer: String,
    settings: Smtp,
    port: u16,
    /// `host:port`, as errors name the server.
    server: String,
    tls: Tls,
    /// The password, alone and in base64 as the logins send it, which errors leave out.
    secrets: Vec<String>,
    downloads: Downloads,
    /// Connections that finished a send, and when.
    idle: Mutex<Vec<(AsyncSmtpConnection, Instant)>>,
}

impl SmtpTransport {
    pub(crate) fn new(mailer: &str, settings: Smtp) -> laravel::Result<Self> {
        let port = settings.port.unwrap_or(settings.encryption.port());
        let server = format!("{}:{port}", settings.host);
        let parameters = || {
            TlsParameters::new(settings.host.clone()).map_err(|error| {
                laravel::Error::msg(format!("couldn't set up TLS for {server}: {error}"))
            })
        };
        let tls = match settings.encryption {
            Encryption::Tls => Tls::Wrapper(parameters()?),
            Encryption::StartTls => Tls::Required(parameters()?),
            Encryption::None => Tls::None,
        };
        let secrets = match (&settings.username, &settings.password) {
            (Some(username), Some(password)) if !password.is_empty() => vec![
                password.clone(),
                STANDARD.encode(password),
                STANDARD.encode(format!("\0{username}\0{password}")),
            ],
            _ => Vec::new(),
        };

        Ok(Self {
            mailer: mailer.to_owned(),
            settings,
            port,
            server,
            tls,
            secrets,
            downloads: Downloads::new(),
            idle: Mutex::new(Vec::new()),
        })
    }

    /// Sends on a kept connection, or a new one, and keeps it for the next send.
    async fn deliver(&self, envelope: &Envelope, message: &[u8]) -> laravel::Result<()> {
        let mut connection = match self.kept().await {
            Some(connection) => connection,
            None => self.connect().await?,
        };
        // On an error, lettre closes the connection.
        connection
            .send(envelope, message)
            .await
            .map_err(|error| self.failure(&error))?;
        self.keep(connection);

        Ok(())
    }

    /// The last kept connection that still answers. The others it tries are closed.
    async fn kept(&self) -> Option<AsyncSmtpConnection> {
        loop {
            let (mut connection, since) = self
                .idle
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .pop()?;
            if since.elapsed() < IDLE
                && tokio::time::timeout(CHECK, connection.test_connected())
                    .await
                    .unwrap_or(false)
            {
                return Some(connection);
            }
        }
    }

    fn keep(&self, connection: AsyncSmtpConnection) {
        let mut idle = self.idle.lock().unwrap_or_else(PoisonError::into_inner);
        idle.retain(|(_, since)| since.elapsed() < IDLE);
        if idle.len() < KEPT {
            idle.push((connection, Instant::now()));
        }
    }

    /// Connects, encrypts and logs in, as the settings say.
    async fn connect(&self) -> laravel::Result<AsyncSmtpConnection> {
        let failure = |error| self.failure(&error);
        let hello = ClientId::default();
        let wrapper = match &self.tls {
            Tls::Wrapper(parameters) => Some(parameters.clone()),
            _ => None,
        };
        let mut connection = AsyncSmtpConnection::connect_tokio1(
            (self.settings.host.as_str(), self.port),
            None,
            &hello,
            wrapper,
            None,
        )
        .await
        .map_err(failure)?;
        if let Tls::Required(parameters) = &self.tls {
            if !connection.can_starttls() {
                return Err(laravel::Error::msg(format!(
                    "{} doesn't offer STARTTLS: for a local server such as Mailpit, set MAIL_ENCRYPTION=none, or for TLS from the start (usually port 465), MAIL_ENCRYPTION=tls",
                    self.server
                )));
            }
            connection
                .starttls(parameters.clone(), &hello)
                .await
                .map_err(failure)?;
        }
        if let Some(username) = &self.settings.username {
            if connection
                .server_info()
                .get_auth_mechanism(MECHANISMS)
                .is_none()
            {
                let over_tls = if self.settings.encryption == Encryption::None {
                    ", which servers often offer only over TLS: try MAIL_ENCRYPTION=starttls, or"
                } else {
                    ":"
                };
                return Err(laravel::Error::msg(format!(
                    "{} doesn't offer a login with a password (AUTH PLAIN or LOGIN){over_tls} if it takes email without one, leave MAIL_USERNAME unset",
                    self.server
                )));
            }
            let credentials = Credentials::new(
                username.clone(),
                self.settings.password.clone().unwrap_or_default(),
            );
            connection
                .auth(MECHANISMS, &credentials)
                .await
                .map_err(failure)?;
        }

        Ok(connection)
    }

    /// What went wrong, and what to do about it, in words that leave the password out. A `5xx`
    /// reply is a refusal, which a queued email stops at; it retries anything else.
    fn failure(&self, error: &SmtpError) -> laravel::Error {
        let server = &self.server;
        // The innermost cause: the server's reply, or the network's or TLS's error.
        let mut cause: &dyn std::error::Error = error;
        while let Some(source) = cause.source() {
            cause = source;
        }
        let detail = self.screened(cause.to_string());
        if let Some(code) = error.status() {
            let reply = format!("{code} {detail}");
            return match code.to_string().as_str() {
                "530" if detail.to_ascii_lowercase().contains("starttls") => refused(format!(
                    "{server} takes email only over STARTTLS ({reply}): set MAIL_ENCRYPTION=starttls"
                )),
                "530" => refused(format!(
                    "{server} takes email only after a login ({reply}): set MAIL_USERNAME and MAIL_PASSWORD"
                )),
                "534" | "535" | "538" => refused(format!(
                    "{server} refused the login ({reply}): check MAIL_USERNAME and MAIL_PASSWORD"
                )),
                "552" => refused(format!(
                    "{server} refused the email as too large ({reply}): link to large files in the email instead of attaching them"
                )),
                _ if error.is_permanent() => refused(format!(
                    "{server} refused the email ({reply}): check its recipients, and that the server lets this login send from its sender"
                )),
                _ => laravel::Error::msg(format!(
                    "{server} can't take the email now ({reply}): try again later, as a queued email does"
                )),
            };
        }
        match tls_error(error) {
            Some(rustls::Error::InvalidCertificate(_)) => laravel::Error::msg(format!(
                "the certificate of {} isn't trusted ({detail}): set MAIL_HOST to a name on the server's certificate, or have this machine trust the authority that signed it",
                self.settings.host
            )),
            Some(_) if self.settings.encryption == Encryption::Tls => laravel::Error::msg(format!(
                "{server} didn't answer with TLS ({detail}): if it starts in plain text (usually port 587 or 25), set MAIL_ENCRYPTION=starttls, or none for a local server such as Mailpit"
            )),
            _ if error.is_response() => laravel::Error::msg(format!(
                "{server} doesn't answer as an SMTP server ({detail}): check MAIL_PORT and MAIL_ENCRYPTION"
            )),
            _ if error.is_client() => refused(format!("{server} can't take this email: {detail}")),
            _ => laravel::Error::msg(format!(
                "couldn't reach {server} ({detail}): check MAIL_HOST and MAIL_PORT, and that this machine may connect to the server"
            )),
        }
    }

    fn timed_out(&self) -> laravel::Error {
        let tls = if self.settings.encryption == Encryption::Tls {
            ""
        } else {
            "if it expects TLS from the start (usually port 465), set MAIL_ENCRYPTION=tls; otherwise "
        };
        laravel::Error::msg(format!(
            "{} didn't finish the send within {}: {tls}check MAIL_HOST and MAIL_PORT, or give it longer with MAIL_TIMEOUT, in seconds",
            self.server, self.settings.timeout
        ))
    }

    /// The server's words, unless they repeat the password, as a server or proxy that echoes
    /// the login could.
    fn screened(&self, text: String) -> String {
        if self
            .secrets
            .iter()
            .any(|secret| text.contains(secret.as_str()))
        {
            "its answer repeats the password, so it's left out".into()
        } else {
            text
        }
    }
}

impl Transport for SmtpTransport {
    async fn send(&self, email: &Email) -> laravel::Result<SentMessage> {
        super::require(&self.settings.host, &self.mailer, "MAIL_HOST")?;
        let envelope = envelope(email)?;
        let (id, message) = mime(email, &self.downloads).await?;

        match tokio::time::timeout(*self.settings.timeout, self.deliver(&envelope, &message)).await
        {
            Ok(delivered) => delivered.map(|()| SentMessage::new(id)),
            Err(_) => Err(self.timed_out()),
        }
    }
}

/// The TLS library's error, which lettre carries inside an I/O error.
fn tls_error(error: &SmtpError) -> Option<&rustls::Error> {
    let mut source = error.source();
    while let Some(error) = source {
        let tls = error.downcast_ref::<rustls::Error>().or_else(|| {
            error
                .downcast_ref::<std::io::Error>()
                .and_then(std::io::Error::get_ref)
                .and_then(|inner| inner.downcast_ref::<rustls::Error>())
        });
        if tls.is_some() {
            return tls;
        }
        source = error.source();
    }

    None
}

/// The sender and every recipient, Bcc included, which the message's headers leave out.
fn envelope(email: &Email) -> laravel::Result<Envelope> {
    let address = |address: &Address| {
        address.email().parse::<lettre::Address>().map_err(|error| {
            refused(format!(
                "SMTP can't take the address `{}` ({error}): correct it",
                address.email()
            ))
        })
    };
    let recipients = email
        .to()
        .iter()
        .chain(email.cc())
        .chain(email.bcc())
        .map(address)
        .collect::<laravel::Result<_>>()?;

    Envelope::new(Some(address(email.from())?), recipients).map_err(|_| {
        refused("the email has no recipients: add one with `to`, `cc` or `bcc`".into())
    })
}

/// The email's ID at the sender's domain, its `Message-ID`, which stays the same across retries,
/// and the email as the framework's `Email::to_mime` writes it, but for URL attachments:
/// `to_mime` downloads them from any address, and these come from public ones only.
async fn mime(email: &Email, downloads: &Downloads) -> laravel::Result<(String, Vec<u8>)> {
    let contents = downloads.contents(email).await?;
    let domain = email
        .from()
        .email()
        .rsplit_once('@')
        .map_or("localhost", |(_, domain)| domain);
    let id = format!("{}@{domain}", email.id());

    let mut builder = MessageBuilder::new()
        .message_id(MessageId::new(id.as_str()))
        .date(Date::new(laravel::now().timestamp().as_second()))
        .from(mime_address(email.from()))
        .subject(Text::new(email.subject()));
    if !email.to().is_empty() {
        builder = builder.to(mime_addresses(email.to()));
    }
    if !email.cc().is_empty() {
        builder = builder.cc(mime_addresses(email.cc()));
    }
    if !email.reply_to().is_empty() {
        builder = builder.reply_to(mime_addresses(email.reply_to()));
    }
    for (name, value) in email.headers() {
        builder = builder.header(name.as_str(), Text::new(value.as_str()));
    }

    // Inline images go with the HTML; without HTML they're attachments.
    let (inline, attached): (Vec<_>, Vec<_>) = email
        .attachments()
        .iter()
        .zip(&contents)
        .partition(|(attachment, _)| email.html().is_some() && attachment.content_id().is_some());
    let html = email.html().map(|html| {
        let html = MimePart::new("text/html", BodyPart::Text(Cow::Borrowed(html)));
        if inline.is_empty() {
            return html;
        }
        let mut parts = vec![html];
        parts.extend(inline.iter().map(|(attachment, contents)| {
            part(attachment, contents)
                .inline()
                .cid(attachment.content_id().unwrap_or_default())
        }));
        MimePart::new("multipart/related", parts)
    });
    let text = email
        .text()
        .map(|text| MimePart::new("text/plain", BodyPart::Text(Cow::Borrowed(text))));
    let mut body = match (text, html) {
        (Some(text), Some(html)) => MimePart::new("multipart/alternative", vec![text, html]),
        (Some(part), None) | (None, Some(part)) => part,
        (None, None) => MimePart::new("text/plain", BodyPart::Text(Cow::Borrowed(""))),
    };
    if !attached.is_empty() {
        let mut parts = vec![body];
        parts.extend(attached.into_iter().map(|(attachment, contents)| {
            part(attachment, contents).attachment(attachment.file_name())
        }));
        body = MimePart::new("multipart/mixed", parts);
    }
    let message = builder
        .body(body)
        .write_to_vec()
        .map_err(|error| laravel::Error::new(500, error))?;

    Ok((id, message))
}

fn part<'a>(attachment: &'a Attachment, contents: &'a Bytes) -> MimePart<'a> {
    MimePart::new(
        attachment.mime_type(),
        BodyPart::Binary(Cow::Borrowed(contents)),
    )
}

fn mime_address(address: &Address) -> MimeAddress<'_> {
    MimeAddress::new_address(address.name(), address.email())
}

fn mime_addresses(addresses: &[Address]) -> MimeAddress<'_> {
    MimeAddress::new_list(addresses.iter().map(mime_address).collect())
}
