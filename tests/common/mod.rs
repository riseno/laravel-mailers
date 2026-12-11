//! The tests' application: every service's mailer and webhook configured, and a listener for
//! each Laravel event that records it in `processed_events`. Several instances share one
//! database the way separate servers do: each `Application` has its own pool and container, and
//! the database is the only thing they share. Every test gets a database of its own, migrated
//! for real: SQLite in a file, or one on the server `TEST_DATABASE_URL` names, as CI's PostgreSQL
//! and MySQL jobs do, created for the test and dropped afterwards. No test reaches the network:
//! the HTTP client's fake answers for the services, and webhooks are signed here.

#![allow(dead_code, reason = "each test file uses some of these")]

use std::sync::atomic::{AtomicU64, Ordering};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use laravel::db::{self, values};
use laravel::event::Event;
use laravel::foundation::ApplicationBuilder;
use laravel::testing::prelude::*;
use laravel_mailers::MailersServiceProvider;
use ring::hmac;
use serde::Serialize;
use serde_json::Value;

laravel::db::migrations!(fn migrations = "tests/migrations");

pub const MANDRILL_WEBHOOK_KEY: &str = "mandrill-webhook-key";
/// At least 32 characters, or the application refuses to boot.
pub const MAILJET_WEBHOOK_SECRET: &str = "mailjet-webhook-secret-0123456789";
pub const MAILERSEND_WEBHOOK_SECRET: &str = "mailersend-webhook-secret";
pub const MAILTRAP_WEBHOOK_SECRET: &str = "mailtrap-webhook-secret";
/// The URL Mandrill signs, from `APP_URL`.
pub const MANDRILL_WEBHOOK_URL: &str = "https://example.com/laravel-mailers/mandrill";

/// The variables every instance reads: keys for each mailer and each webhook's secret.
pub const ENV: &[(&str, &str)] = &[
    ("APP_URL", "https://example.com"),
    ("MAIL_FROM_ADDRESS", "orders@example.com"),
    ("MAIL_FROM_NAME", "Acme"),
    ("MANDRILL_API_KEY", "md-test-key"),
    ("MAILJET_API_KEY", "mj-test-key"),
    ("MAILJET_SECRET_KEY", "mj-test-secret"),
    ("MAILERSEND_API_KEY", "mlsn.test-key"),
    ("MAILTRAP_API_KEY", "mt-test-key"),
    ("MANDRILL_WEBHOOK_KEY", MANDRILL_WEBHOOK_KEY),
    ("MAILJET_WEBHOOK_SECRET", MAILJET_WEBHOOK_SECRET),
    ("MAILERSEND_WEBHOOK_SECRET", MAILERSEND_WEBHOOK_SECRET),
    ("MAILTRAP_WEBHOOK_SECRET", MAILTRAP_WEBHOOK_SECRET),
    // The fixtures are dated as the services' documentation has them, years back, and an event
    // older than the retention is refused as a replay. The tests of that and of pruning set a week.
    ("MAILERS_WEBHOOK_RETENTION_DAYS", "36500"),
];

/// An instance with the tests' variables and `extra` on top, and no database, for tests that only
/// send.
pub fn app(extra: &[(&str, &str)]) -> Application {
    builder(extra).create()
}

/// The configuration of an instance with no database.
pub fn builder(extra: &[(&str, &str)]) -> ApplicationBuilder {
    Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_envs(ENV.iter().chain(extra).copied())
        .with_providers(|providers| {
            providers.add(MailersServiceProvider::new());
        })
}

/// Several instances of one application on one database.
pub struct Cluster {
    pub apps: Vec<Application>,
    database: Database,
}

enum Database {
    File(String),
    /// The server's URL and the database's name.
    Server(String, String),
}

impl Cluster {
    pub fn app(&self) -> &Application {
        &self.apps[0]
    }

    /// Runs `work` on the first instance.
    pub async fn run<T>(&self, work: impl AsyncFnOnce() -> T) -> T {
        self.apps[0].scope(work).await
    }

    /// The events the listeners recorded, as `(event, event_id, server)` in the order recorded.
    pub async fn processed(&self) -> Vec<(String, String, i64)> {
        self.run(async || {
            db::table("processed_events")
                .order_by("id")
                .select(["event", "event_id", "server"])
                .get()
                .await
                .expect("the processed events can be read")
        })
        .await
    }

    /// The Laravel events of the kind `event` the listeners recorded, as JSON.
    pub async fn events(&self, event: &str) -> Vec<Value> {
        let rows: Vec<String> = self
            .run(async || {
                db::table("processed_events")
                    .filter(db::col("event").eq(event))
                    .order_by("id")
                    .pluck("data")
                    .await
                    .expect("the processed events can be read")
            })
            .await;
        rows.iter()
            .map(|row| serde_json::from_str(row).expect("each event is JSON"))
            .collect()
    }

    /// How many rows `mailers_webhook_events` has.
    pub async fn stored(&self) -> u64 {
        self.run(async || {
            db::table("mailers_webhook_events")
                .count()
                .await
                .expect("the stored events can be counted")
        })
        .await
    }
}

impl Drop for Cluster {
    fn drop(&mut self) {
        match &self.database {
            Database::File(file) => {
                for suffix in ["", "-wal", "-shm"] {
                    let _ = std::fs::remove_file(format!("{file}{suffix}"));
                }
            }
            // On a runtime of its own, as `Drop` can't await, connected to the server's own
            // database, as a database can't be dropped from inside it.
            Database::Server(server, name) => {
                let (server, name) = (server.clone(), name.clone());
                let dropped = std::thread::spawn(move || {
                    let (maintenance, sql) = if server.starts_with("postgres") {
                        (
                            "postgres",
                            format!("DROP DATABASE IF EXISTS \"{name}\" WITH (FORCE)"),
                        )
                    } else {
                        ("mysql", format!("DROP DATABASE IF EXISTS `{name}`"))
                    };
                    let app = Application::configure()
                        .for_testing(env!("CARGO_MANIFEST_DIR"))
                        .with_env("DATABASE_URL", format!("{server}/{maintenance}"))
                        .create();
                    let runtime = tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()
                        .expect("a runtime to drop the database");
                    runtime.block_on(app.scope(async || {
                        db::default_connection()?
                            .query(db::AssertSqlSafe(sql))
                            .statement()
                            .await
                    }))
                });
                if let Ok(Err(error)) = dropped.join() {
                    eprintln!("couldn't drop the test database: {error}");
                }
            }
        }
    }
}

static DATABASES: AtomicU64 = AtomicU64::new(0);

/// A new database's URL: a file for SQLite, or a database on `TEST_DATABASE_URL`'s server.
fn new_database() -> (String, Database) {
    let name = format!(
        "mailers_{}_{}",
        std::process::id(),
        DATABASES.fetch_add(1, Ordering::Relaxed)
    );
    match std::env::var("TEST_DATABASE_URL") {
        Ok(url) => {
            let (server, _) = url
                .rsplit_once('/')
                .expect("TEST_DATABASE_URL names a database");
            (
                format!("{server}/{name}"),
                Database::Server(server.to_owned(), name),
            )
        }
        Err(_) => {
            let file = std::env::temp_dir().join(format!("{name}.sqlite"));
            let file = file.to_string_lossy().into_owned();
            (
                format!("sqlite://{file}?mode=rwc&journal_mode=wal&busy_timeout=20000"),
                Database::File(file),
            )
        }
    }
}

/// Records each Laravel event of these types in `processed_events`, with the instance's number.
macro_rules! record {
    ($events:expr, $server:expr, $($event:ident => $name:literal),* $(,)?) => {$(
        $events.listen(move |event: Event<laravel_mailers::$event>| async move {
            record($name, &event.event_id, &*event, $server).await
        });
    )*};
}

async fn record(
    event: &str,
    event_id: &str,
    data: &impl Serialize,
    server: i64,
) -> laravel::Result<()> {
    db::table("processed_events")
        .insert(values! {
            event: event,
            event_id: event_id,
            server: server,
            data: serde_json::to_string(data)?,
        })
        .await?;
    Ok(())
}

/// Instance `server`'s configuration, on `url`, with `extra` variables on top of the tests'.
pub fn configure(url: &str, server: usize, extra: &[(&str, &str)]) -> ApplicationBuilder {
    let server = i64::try_from(server).unwrap_or_default();
    Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_envs(ENV.iter().chain(extra).copied())
        .with_envs([("DATABASE_URL", url), ("DB_MAX_CONNECTIONS", "4")])
        .with_migrations(migrations())
        .with_providers(|providers| {
            providers.add(MailersServiceProvider::new());
        })
        .with_events(move |events, _| {
            record!(events, server,
                Delivered => "delivered",
                Bounced => "bounced",
                Complained => "complained",
                Opened => "opened",
                Clicked => "clicked",
                Unsubscribed => "unsubscribed",
                Deferred => "deferred",
                Rejected => "rejected",
            );
        })
}

/// `n` instances on a new, migrated database.
pub async fn cluster(n: usize) -> Cluster {
    cluster_with(n, &[]).await
}

/// `n` instances on a new, migrated database, with `extra` variables.
pub async fn cluster_with(n: usize, extra: &[(&str, &str)]) -> Cluster {
    let (url, database) = new_database();
    let apps: Vec<Application> = (0..n).map(|i| configure(&url, i, extra).create()).collect();
    apps[0]
        .command("migrate:fresh --force")
        .await
        .assert_successful();
    Cluster { apps, database }
}

/// A fixture, as `tests/fixtures/{path}` has it.
pub fn fixture(path: &str) -> String {
    let path = format!("{}/tests/fixtures/{path}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(&path).unwrap_or_else(|_| panic!("no fixture at {path}"))
}

/// A fixture as JSON.
pub fn json_fixture(path: &str) -> Value {
    serde_json::from_str(&fixture(path)).expect("a fixture is JSON")
}

/// Mandrill's form body for these events and its `X-Mandrill-Signature`, as its documentation
/// signs: the URL, then each field's name and value, HMAC-SHA1 with the webhook's key, in base64.
pub fn mandrill_delivery(events: &Value, key: &str) -> (String, String) {
    mandrill_delivery_to(MANDRILL_WEBHOOK_URL, events, key)
}

/// Mandrill's delivery of these events to `url`.
pub fn mandrill_delivery_to(url: &str, events: &Value, key: &str) -> (String, String) {
    let events = events.to_string();
    let key = hmac::Key::new(hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, key.as_bytes());
    let signature = STANDARD.encode(hmac::sign(
        &key,
        format!("{url}mandrill_events{events}").as_bytes(),
    ));
    let body = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("mandrill_events", &events)
        .finish();

    (body, signature)
}

/// The hex HMAC-SHA256 of the body, as MailerSend and Mailtrap sign.
pub fn sha256_signature(body: &str, secret: &str) -> String {
    let key = hmac::Key::new(hmac::HMAC_SHA256, secret.as_bytes());
    hmac::sign(&key, body.as_bytes())
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Mailjet's basic auth header, with the secret as the password.
pub fn mailjet_authorization(secret: &str) -> String {
    format!("Basic {}", STANDARD.encode(format!("mailjet:{secret}")))
}
