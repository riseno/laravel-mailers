#[cfg(feature = "mailersend")]
mod mailersend;
#[cfg(feature = "mailjet")]
mod mailjet;
#[cfg(feature = "mailtrap")]
mod mailtrap;
#[cfg(feature = "mandrill")]
mod mandrill;
pub(crate) mod webhook;
