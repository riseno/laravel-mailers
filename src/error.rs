use laravel::errors::Status;

/// A mailer that can't send yet, with what to set. Keys never appear in it.
///
/// A service's refusal is the framework's own `Rejection`, as Resend's is, so a queued email
/// retries after a rate limit or an outage and stops after a refusal; [`refused`] tells them
/// apart.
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
    #[error(
        "the `{mailer}` mailer can't send until {variable} is set{}",
        next_step(variable)
    )]
    #[status(500)]
    NotConfigured {
        /// The mailer's name, as configured.
        mailer: String,
        /// The environment variable that sets what's missing.
        variable: &'static str,
    },
}

/// What setting the Mailtrap sandbox's variables does, as their names don't say it.
fn next_step(variable: &str) -> &'static str {
    match variable {
        "MAILTRAP_SANDBOX" => {
            ": `true` sends to the inbox MAILTRAP_INBOX_ID names, and `false` sends for real"
        }
        "MAILTRAP_INBOX_ID" => {
            " to the sandbox inbox's ID, the number in its URL (or MAILTRAP_SANDBOX to `false`, to send for real)"
        }
        _ => "",
    }
}

/// Whether sending the email again can't deliver it: the service refused it or every recipient,
/// or it has an option the service can't take. A queued email stops at such an error; any other,
/// such as a rate limit, an outage or a mailer that isn't configured yet, is retried.
///
/// ```no_run
/// use laravel::mail::{self, Message};
///
/// # async fn example() -> laravel::Result<()> {
/// if let Err(error) = mail::to("ada@example.com").send(Message::new().text("Hi")).await {
///     if laravel_mailers::refused(&error) {
///         // Change the email or the address: sending it again won't help.
///     }
/// }
/// # Ok(()) }
/// ```
#[must_use]
pub fn refused(error: &laravel::Error) -> bool {
    laravel_queue::queue::delivery::refused(error)
}
