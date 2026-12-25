use laravel::axum::http::Method;
use laravel::config::{Config, Env};
use laravel::container::{Container, Registrar};
use laravel::foundation::ServiceProvider;
use laravel::http::middleware::LimitBody;

use crate::console::Prune;
use crate::http::webhook::MAX_BODY;
use crate::{MailersConfig, webhook};

laravel::db::migrations!(fn migrations = "database/migrations");

/// Registers a mailer for each service whose feature is on (`mandrill`, `mailjet`, `mailersend`,
/// `mailtrap`, `smtp`), the webhook route `{MAILERS_WEBHOOK_PATH}/{service}` outside the `web` group, the
/// `mailers_webhook_events` migration, the webhook job, and `mailers:prune`, daily on one server.
///
/// ```
/// use laravel::Application;
/// use laravel_mailers::MailersServiceProvider;
///
/// let app = Application::configure().with_providers(|providers| {
///     providers.add(MailersServiceProvider::new());
/// });
/// # let _ = app;
/// ```
///
/// Then pick the mailer and give its key in `.env`, as `MAIL_MAILER=mandrill` and
/// `MANDRILL_API_KEY=md-...`.
#[derive(Debug, Clone, Default)]
pub struct MailersServiceProvider {
    _private: (),
}

impl MailersServiceProvider {
    /// The provider.
    ///
    /// ```
    /// let provider = laravel_mailers::MailersServiceProvider::new();
    /// ```
    #[must_use]
    pub const fn new() -> Self {
        Self { _private: () }
    }
}

impl ServiceProvider for MailersServiceProvider {
    fn config(&self, config: &mut Config, env: &Env) {
        config.discover(env!("CARGO_CRATE_NAME"), env);
        #[cfg(feature = "mandrill")]
        config
            .mail
            .add_mailer("mandrill", crate::Mandrill::from_env(env));
        #[cfg(feature = "mailjet")]
        config
            .mail
            .add_mailer("mailjet", crate::Mailjet::from_env(env));
        #[cfg(feature = "mailersend")]
        config
            .mail
            .add_mailer("mailersend", crate::MailerSend::from_env(env));
        #[cfg(feature = "mailtrap")]
        config
            .mail
            .add_mailer("mailtrap", crate::Mailtrap::from_env(env));
        #[cfg(feature = "smtp")]
        config.mail.add_mailer("smtp", crate::Smtp::from_env(env));
    }

    fn register(&self, app: &mut Registrar) {
        #[cfg(feature = "mandrill")]
        app.mail().extend("mandrill", async |_, mailer| {
            let settings = mailer.settings::<crate::Mandrill>()?.clone();
            Ok(crate::transports::mandrill::MandrillTransport::new(
                mailer.name(),
                settings,
            ))
        });
        #[cfg(feature = "mailjet")]
        app.mail().extend("mailjet", async |_, mailer| {
            let settings = mailer.settings::<crate::Mailjet>()?.clone();
            Ok(crate::transports::mailjet::MailjetTransport::new(
                mailer.name(),
                settings,
            ))
        });
        #[cfg(feature = "mailersend")]
        app.mail().extend("mailersend", async |_, mailer| {
            let settings = mailer.settings::<crate::MailerSend>()?.clone();
            Ok(crate::transports::mailersend::MailerSendTransport::new(
                mailer.name(),
                settings,
            ))
        });
        #[cfg(feature = "mailtrap")]
        app.mail().extend("mailtrap", async |_, mailer| {
            let settings = mailer.settings::<crate::Mailtrap>()?.clone();
            Ok(crate::transports::mailtrap::MailtrapTransport::new(
                mailer.name(),
                settings,
            ))
        });
        #[cfg(feature = "smtp")]
        app.mail().extend("smtp", async |_, mailer| {
            let settings = mailer.settings::<crate::Smtp>()?.clone();
            crate::transports::smtp::SmtpTransport::new(mailer.name(), settings)
        });

        app.migrations().add(migrations());
        let path = app
            .config()
            .section::<MailersConfig>()
            .webhook_path
            .trim_end_matches('/')
            .to_owned();
        app.routing().routes(move |route| {
            route
                .prefix(&path)
                .middleware(LimitBody::bytes(MAX_BODY))
                .group(|route| {
                    route.on(&[Method::HEAD, Method::POST], "/{service}", webhook);
                });
        });
        app.commands().add::<Prune>();
        app.schedule()
            .command("mailers:prune")
            .daily()
            .on_one_runner();
        app.discover(env!("CARGO_CRATE_NAME"));
    }

    async fn boot(&self, app: &Container) -> laravel::Result<()> {
        app.config().section::<MailersConfig>().check()
    }
}
