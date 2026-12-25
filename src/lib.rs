// The README's examples use every service, so it's the crate's documentation, and its doctests,
// with every feature on, as on docs.rs.
#![cfg_attr(
    all(
        feature = "mandrill",
        feature = "mailjet",
        feature = "mailersend",
        feature = "mailtrap",
        feature = "smtp"
    ),
    doc = include_str!("../README.md")
)]
#![cfg_attr(
    not(all(
        feature = "mandrill",
        feature = "mailjet",
        feature = "mailersend",
        feature = "mailtrap",
        feature = "smtp"
    )),
    doc = "Mandrill, Mailjet, MailerSend, Mailtrap and SMTP mail transports for Laravel Rust, each behind its feature, and the services' webhooks. The README, which these docs show with every feature on, is the guide."
)]

mod config;
mod console;
mod error;
mod events;
mod http;
mod jobs;
mod models;
mod service_provider;
pub mod testing;
mod transports;

#[cfg(feature = "mailersend")]
pub use config::MailerSend;
pub use config::MailersConfig;
#[cfg(feature = "mailjet")]
pub use config::Mailjet;
#[cfg(feature = "mailtrap")]
pub use config::Mailtrap;
#[cfg(feature = "mandrill")]
pub use config::Mandrill;
#[cfg(feature = "smtp")]
pub use config::{Encryption, Smtp};
pub use error::{Error, refused};
pub use events::{
    Bounced, Clicked, Complained, Deferred, Delivered, Opened, Rejected, Service, Unsubscribed,
};
pub use http::webhook::webhook;
pub use jobs::ProcessWebhook;
pub use service_provider::MailersServiceProvider;
#[cfg(feature = "mailersend")]
pub use transports::mailersend;
#[cfg(feature = "mailjet")]
pub use transports::mailjet;
#[cfg(feature = "mailtrap")]
pub use transports::mailtrap;
#[cfg(feature = "mandrill")]
pub use transports::mandrill;
pub use transports::{Category, Tracking};
