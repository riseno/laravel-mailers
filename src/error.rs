use laravel::errors::Status;

/// A mailer that can't send yet, with what to set. Keys never appear in it.
///
/// A service's refusal is the framework's own `Rejection`, as Resend's is, so a queued email
/// retries after a rate limit or an outage and stops after a refusal.
///
/// ```
/// let error = laravel_mailers::Error::NotConfigured { mailer: "mandrill".into(), variable: "MANDRILL_API_KEY" };
///
/// assert_eq!(error.to_string(), "the `mandrill` mailer can't send until MANDRILL_API_KEY is set");
/// ```
#[derive(Debug, thiserror::Error, Status)]
#[non_exhaustive]
pub enum Error {
    /// A mailer's key, the Mailtrap sandbox's inbox, or the sandbox switch for an inbox, isn't
    /// set: the mailer and the variable.
    #[error("the `{mailer}` mailer can't send until {variable} is set")]
    #[status(500)]
    NotConfigured {
        /// The mailer's name, as configured.
        mailer: String,
        /// The environment variable that sets what's missing.
        variable: &'static str,
    },
}
