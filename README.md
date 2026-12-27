# laravel-mailers

Mandrill, Mailjet, MailerSend and Mailtrap mail transports for
[Laravel Rust](https://laravel.com/rust), over each service's HTTPS API: metadata, categories,
tracking and templates through the framework's own message API, and each service's webhooks
verified, stored once, queued and dispatched as Laravel events, so bounces and complaints reach
your application. And SMTP, for your own mail server, a provider's relay or Mailpit.

## At a glance

```rust,no_run
// Cargo.toml:  laravel-mailers = { version = "0.4", features = ["mandrill"] }   // mailjet, mailersend, mailtrap, smtp
// src/app.rs:  providers.add(laravel_mailers::MailersServiceProvider::new());
// .env:        MAIL_MAILER=mandrill and MANDRILL_API_KEY=md-...   (Mailjet: MAILJET_API_KEY, MAILJET_SECRET_KEY;
//              MailerSend: MAILERSEND_API_KEY; Mailtrap: MAILTRAP_API_KEY, MAILTRAP_SANDBOX=true for a testing inbox;
//              SMTP: MAIL_HOST, MAIL_PORT, MAIL_USERNAME, MAIL_PASSWORD, MAIL_ENCRYPTION)
use laravel::event::{Event, listener};
use laravel::{mail::{self, Message}, time::ToSpan};
use laravel_mailers::{Bounced, Category, Tracking, mandrill};

# async fn example() -> laravel::Result<()> {
let sent = mail::to("ada@example.com")
    .send(Message::new()
        .subject("Your order shipped")
        .html("<p>Order 1042 is on its way.</p>")
        .tag("order_id", "1042")                // metadata: back on every webhook event
        .with(Category::new("shipping"))        // the service's tag, campaign or category
        .with(Tracking::new().clicks(false)))   // this email's open and click tracking
    .await?;
println!("{:?}", sent.id());                    // the service's message ID
let welcome = Message::new().with(mandrill::Template::new("welcome").variable("name", "Ada")); // mailjet::, mailersend::, mailtrap::
mail::to("ada@example.com").queue(welcome).delay(1.day()).await?;   // later, through the queue
# Ok(()) }
// Webhooks: POST /laravel-mailers/{mandrill,mailjet,mailersend,mailtrap}, checked with MANDRILL_WEBHOOK_KEY,
// MAILJET_WEBHOOK_SECRET, MAILERSEND_WEBHOOK_SECRET or MAILTRAP_WEBHOOK_SECRET, stored once, queued, and dispatched
// as Delivered, Bounced { hard }, Complained, Opened, Clicked { url }, Unsubscribed, Deferred or Rejected.
#[listener]
pub async fn suppress(event: Event<Bounced>) {
    if event.hard { /* stop sending to event.recipient */ }
}
```

`docs/api.md` has the reference: every option per service, every setting, the webhook events
and the errors.

- [Install](#install)
- [Mandrill](#mandrill)
- [Mailjet](#mailjet)
- [MailerSend](#mailersend)
- [Mailtrap](#mailtrap)
- [Send over SMTP](#send-over-smtp)
- [Send later](#send-later)
- [Handle bounces and complaints](#handle-bounces-and-complaints)
- [Send through a second account](#send-through-a-second-account)
- [Errors and retries](#errors-and-retries)
- [Run on many servers](#run-on-many-servers)
- [Test your application](#test-your-application)
- [Coming from Laravel PHP](#coming-from-laravel-php)
- [What isn't supported yet](#what-isnt-supported-yet)

## Install

Requirements: Rust 1.99 and `laravel-rust` 0.7.0 with a database driver, as the webhook events
are stored in your database. For `laravel-rust` 0.5, use `laravel-mailers = "0.3"`; for `laravel-rust` 0.4, use `"0.2"`; for `laravel-rust` 0.3, use `"0.1"`. Turn on the services you send through; none is on by default.

```toml
[dependencies]
laravel-mailers = { version = "0.4", features = ["mandrill", "mailtrap"] }
```

Register the provider in `src/app.rs`, and run `migrate` for the `mailers_webhook_events` table:

```rust,no_run
use laravel::Application;

Application::configure().with_providers(|providers| {
    providers.add(laravel_mailers::MailersServiceProvider::new());
});
```

The provider defines a mailer named after each service whose feature is on. Pick one with
`MAIL_MAILER`, as you would `resend`, or send one email through another with
`mail::mailer("mailtrap")`. A mailer without its key fails to send with a message that names the
variable to set.

## Mandrill

```ini
MAIL_MAILER=mandrill
MANDRILL_API_KEY=md-...          # Settings → SMTP & API Info; MANDRILL_SECRET works too
```

**Send.** Every field of the message goes: recipients (shown to each other, as `To` and `Cc`
say), reply-to, HTML and text, attachments and `embed`ded images, headers, `tag`s as metadata,
the `Category` as its tag, `Tracking`. The send returns the first recipient's `_id`.

```rust,no_run
use laravel::mail::{self, Message};
use laravel_mailers::Category;

# async fn example() -> laravel::Result<()> {
let sent = mail::to("ada@example.com")
    .send(Message::new().subject("Your receipt").text("Thanks!").with(Category::new("receipts")))
    .await?;
# Ok(()) }
```

**Use a template.** The template supplies the body; its merge variables are
`global_merge_vars`:

```rust,no_run
use laravel::mail::Message;
use laravel_mailers::mandrill::Template;

let message = Message::new()
    .subject("Welcome to Acme")
    .with(Template::new("welcome").variable("first_name", "Ada"));
```

**Receive its webhooks.** In Settings → Webhooks, add `https://your-app.example/laravel-mailers/mandrill`
for the events you want (Mandrill checks it with a `HEAD` request first), then copy its key:

```ini
MANDRILL_WEBHOOK_KEY=...
MANDRILL_WEBHOOK_URL=https://your-app.example/laravel-mailers/mandrill   # only when it isn't APP_URL's
```

Mandrill signs the URL it posts to, so behind a proxy whose URL isn't `APP_URL`, set
`MANDRILL_WEBHOOK_URL` to the URL exactly as Mandrill has it.

## Mailjet

```ini
MAIL_MAILER=mailjet
MAILJET_API_KEY=...              # Account settings → API keys; MAILJET_APIKEY works too
MAILJET_SECRET_KEY=...           # MAILJET_APISECRET works too
```

**Send.** As Mandrill, with one difference: Mailjet takes one reply-to address. The `tag`s travel
as JSON in `EventPayload`, the `Category` is the campaign (`CustomCampaign`), and the send returns
the first recipient's `MessageID`.

```rust,no_run
use laravel::mail::{self, Message};

# async fn example() -> laravel::Result<()> {
mail::mailer("mailjet").to("ada@example.com").send(Message::new().subject("Hi").text("Hello")).await?;
# Ok(()) }
```

**Use a template.** Templates use Mailjet's template language, `{{var:first_name}}`:

```rust,no_run
use laravel::mail::Message;
use laravel_mailers::mailjet::Template;

let message = Message::new().with(Template::new(4_321_987).variable("first_name", "Ada"));
```

**Receive its webhooks.** Mailjet signs nothing, so its URL carries a secret of yours as the basic
auth password, which Mailjet sends in a header that isn't logged. In Account settings → Event
notifications, set each event's URL to
`https://mailjet:SECRET@your-app.example/laravel-mailers/mailjet` (any user name) and turn on
"group events". Anyone with the secret can post events, so make it random and at least 32
characters, such as `openssl rand -hex 32` gives; the application refuses to boot with a shorter
one:

```ini
MAILJET_WEBHOOK_SECRET=SECRET
```

## MailerSend

```ini
MAIL_MAILER=mailersend
MAILERSEND_API_KEY=mlsn....      # Integrations → API tokens
```

**Send.** As Mandrill, with one reply-to address. MailerSend keeps tags but no metadata, so each
`tag("order_id", "1042")` becomes the tag `order_id:1042`, which its webhook events give back as
metadata; with the `Category`, that's at most five. Custom headers need a Professional plan. The
send returns `X-Message-Id`.

```rust,no_run
use laravel::mail::{self, Message};

# async fn example() -> laravel::Result<()> {
mail::mailer("mailersend").to("ada@example.com").send(Message::new().subject("Hi").text("Hello")).await?;
# Ok(()) }
```

**Use a template.** The variables go to every `To` recipient (`personalization`):

```rust,no_run
use laravel::mail::Message;
use laravel_mailers::mailersend::Template;

let message = Message::new().with(Template::new("z86org8kz1zl4j7w").variable("first_name", "Ada"));
```

**Receive its webhooks.** In Domains → your domain → Webhooks, add
`https://your-app.example/laravel-mailers/mailersend`, then copy its signing secret. Subscribe to
`activity.opened` or `activity.opened_unique`, not both, or each first open arrives twice (the
same for clicks):

```ini
MAILERSEND_WEBHOOK_SECRET=...
```

## Mailtrap

```ini
MAIL_MAILER=mailtrap
MAILTRAP_API_KEY=...             # Settings → API Tokens
```

**Send.** As Mandrill, with one reply-to address. The `tag`s are `custom_variables`, the
`Category` is its category, and `Tracking` is ignored, as Mailtrap tracks per sending domain. The
send returns the first of `message_ids`.

```rust,no_run
use laravel::mail::{self, Message};

# async fn example() -> laravel::Result<()> {
mail::mailer("mailtrap").to("ada@example.com").send(Message::new().subject("Hi").text("Hello")).await?;
# Ok(()) }
```

**Send to a testing inbox.** On staging, send into a Mailtrap sandbox instead; its ID is the
number in the inbox's URL:

```ini
MAILTRAP_SANDBOX=true
MAILTRAP_INBOX_ID=2345678
```

`MAILTRAP_SANDBOX=true` sends to the inbox, and fails without one; `MAILTRAP_SANDBOX=false` sends
for real, whatever the inbox. An inbox without `MAILTRAP_SANDBOX` fails to send rather than guess
which you meant.

**Use a template.** It supplies the subject and the body, so the message sets neither:

```rust,no_run
use laravel::mail::Message;
use laravel_mailers::mailtrap::Template;

let message = Message::new()
    .with(Template::new("b81aabcd-1a1e-41cf-91b6-eca0254b3d96").variable("first_name", "Ada"));
```

**Receive its webhooks.** In Settings → Webhooks, add
`https://your-app.example/laravel-mailers/mailtrap`, then copy its signing secret:

```ini
MAILTRAP_WEBHOOK_SECRET=...
```

## Send over SMTP

Turn on the `smtp` feature, and set Laravel's variables. Each send reuses a connection the last
one left open, or opens one, so many requests and jobs send at once:

```ini
MAIL_MAILER=smtp
MAIL_HOST=smtp.example.com
MAIL_PORT=587
MAIL_USERNAME=apps@example.com
MAIL_PASSWORD=...
MAIL_ENCRYPTION=starttls         # tls: TLS from the start (465); none: Mailpit, on port 1025
```

```rust,no_run
use laravel::mail::{self, Message};

# async fn example() -> laravel::Result<()> {
let sent = mail::mailer("smtp").to("ada@example.com").send(Message::new().subject("Hi").text("Hello")).await?;
println!("{:?}", sent.id());     // the Message-ID, the same on each retry
# Ok(()) }
```

Without `MAIL_ENCRYPTION`, port 465 is `tls` and any other `starttls`, which the server must offer:
the mailer never sends in plain text unless it says `none`. A refused login, recipient or size
fails at once with what to change; a server that can't be reached, a TLS failure, a 4xx reply and
a send over `MAIL_TIMEOUT` (60 seconds) are retried. The `tag`s, `Category` and `Tracking` are left
out, as SMTP has nowhere to put them.

## Send later

Queue the email with a `delay`, a span such as `1.day()` or a timestamp. A queue worker sends it
then, through any of the mailers:

```rust,no_run
use laravel::mail::{self, Message};
use laravel::time::ToSpan;

# async fn example() -> laravel::Result<()> {
mail::to("ada@example.com")
    .queue(Message::new().subject("Your trial ends tomorrow").text("..."))
    .delay(1.day())
    .await?;
# Ok(()) }
```

## Handle bounces and complaints

Each webhook event becomes one of eight Laravel events. Every one carries the `service`, its
`event_id`, the `message_id` a send returned, the `recipient`, `at`, the `tags`, the `metadata`
your `tag`s set, a `reason` when the service gives one, and the service's `payload`:

```rust,no_run
use laravel::event::{Event, listener};
use laravel_mailers::{Bounced, Complained, Unsubscribed};

#[listener(queued)]
pub async fn bounced(event: Event<Bounced>) -> laravel::Result<()> {
    if event.hard {
        // Suppress event.recipient: the address can't receive email.
    }
    Ok(())
}

#[listener(queued)]
pub async fn complained(event: Event<Complained>) {
    // Suppress event.recipient: they marked the email as spam.
}

#[listener]
pub async fn unsubscribed(event: Event<Unsubscribed>) {
    tracing::info!(recipient = event.recipient, order = ?event.metadata.get("order_id"), "unsubscribed");
}
```

The others are `Delivered`, `Opened`, `Clicked` (with the `url`), `Deferred` and `Rejected`;
`docs/api.md` lists which service event becomes which. A webhook needs its secret set, or its route
answers 404. Queue the listeners that must not be lost: a failing listener that runs inline is
reported, and the event isn't delivered again.

## Send through a second account

A second key is a second mailer, as with Resend, in a `src/config/mail.rs` of yours:

```rust,no_run
use laravel::config::mail::Mail;
use laravel::config::{self, Env};

#[config::section]
fn mail(env: &Env) -> Mail {
    let mut mail = Mail::from_env(env);
    mail.add_mailer("marketing", laravel_mailers::Mandrill::new(env.require::<String>("MANDRILL_MARKETING_KEY")));
    mail
}
```

Each service has one webhook route and secret, which a second account of the same service shares.

A mailer you define under a provider's name, such as `mandrill`, replaces the provider's, as your
config runs after it. That's how to send the provider's mailers through a proxy, or to a test's
own server: `mail.add_mailer("mandrill", Mandrill::from_env(env).endpoint("http://127.0.0.1:8025"))`.
Every mailer's `endpoint` is the service's origin, such as `https://mandrillapp.com`.

## Errors and retries

A service's error becomes the framework's `Rejection`, the error Resend's transport returns, with
the service's own message, such as `Mandrill rejected the email with HTTP 500: Invalid API key`.
A queued email retries after a rate limit (429) or an outage (5xx) and fails at once otherwise.
Mandrill answers most errors with 500, so its error `name` decides: `GeneralError` and
`ServiceUnavailable` retry. An email whose every recipient the service refused, and a message a
service can't take (two reply-to addresses for Mailjet, a template with a body), fail without a
retry, with what to change. So does a URL attachment on an internal address: the transports
download URL attachments from public addresses only, so a URL a user gives can't reach your own
network; attach those files with `Attachment::from_storage`, `from_path` or `from_bytes`.

`laravel_mailers::refused(&error)` tells the two apart in your code: it's true when sending the
email again can't deliver it.

Keys never appear in an error, a log line or `Debug`, even when a proxy answers with the request
repeated: its body is then left out of the error.

## Run on many servers

Each webhook event is stored once under its ID (Mandrill and Mailjet send none, so a SHA-256 of the
event stands in), and the queued `ProcessWebhook` marks each processed in the transaction that
dispatches its Laravel event. A retried delivery, two servers that receive it at once, and two
workers all dispatch it once. `mailers:prune` runs daily on one server and deletes processed
events after `MAILERS_WEBHOOK_RETENTION_DAYS` (7), longer than any service retries (MailerSend,
the longest, for three days), so the application refuses to start with less than 4. An event
older than that is left out: no service signs a time, so it could only be a captured delivery
replayed after its events were pruned.

## Test your application

The framework's `mail::fake()` records email before any transport, so your tests need no keys and
reach no service. The recorded email has the options on it, which have getters:

```rust,no_run
use laravel::mail::{self, Message};
use laravel_mailers::{Category, mandrill};

# async fn example() -> laravel::Result<()> {
let mail = mail::fake();
// ... the code under test sends the welcome email ...
mail.assert_sent_where::<Message>(|sent| {
    let template = sent.option::<mandrill::Template>().unwrap();
    sent.has_to("ada@example.com")
        && template.is_some_and(|template| template.name() == "welcome" && template.variables()["name"] == "Ada")
        && sent.option::<Category>().unwrap() == Some(Category::new("onboarding"))
});
# Ok(()) }
```

As no transport runs, neither do its checks: a template with a body, two reply-to addresses for
Mailjet or an internal URL attachment pass under the fake, and it doesn't record which mailer
sent the email. To test those, fake the HTTP client instead, which answers the transport:

```rust,no_run
use laravel::http::client;
use serde_json::json;

# async fn example() -> laravel::Result<()> {
let http = client::fake().with("mandrillapp.com/*", client::response().json(json!([{ "email": "ada@example.com", "status": "sent", "_id": "1" }])));
// ... the code under test sends the welcome email ...
http.assert_sent(|request| request.url().ends_with("/messages/send-template.json"));
# Ok(()) }
```

To test your listeners, post a delivery signed as its service signs it, with your application's
secret. Date its events within `MAILERS_WEBHOOK_RETENTION_DAYS`, or they're left out as replays:

```rust,no_run
use laravel_mailers::{Service, testing};
use serde_json::json;

# async fn test(app: laravel::Application) {
let now = laravel::now().timestamp().as_second();
let bounce = json!({ "events": [{ "event": "bounce", "event_id": "b-1", "message_id": "m-1", "email": "ada@example.com", "timestamp": now }] });
testing::webhook(&app, Service::Mailtrap, bounce).await.assert_ok();
# }
```

## Coming from Laravel PHP

| Laravel PHP | Here |
| --- | --- |
| `MAIL_MAILER=mandrill`, `MANDRILL_SECRET` (therobfonz/laravel-mandrill-driver) | The same |
| `MAILJET_APIKEY`, `MAILJET_APISECRET` (mailjet/laravel-mailjet) | The same |
| `MAILTRAP_HOST=sandbox.api.mailtrap.io` (railsware/mailtrap-php) | `MAILTRAP_SANDBOX=true` |
| `MAIL_MAILER=smtp`, `MAIL_HOST`, `MAIL_PORT`, `MAIL_USERNAME`, `MAIL_PASSWORD` | The same |
| `MAIL_ENCRYPTION=tls` on port 587, which Laravel PHP sends with STARTTLS | `MAIL_ENCRYPTION=starttls`: `tls` is TLS from the start |
| `new Envelope(metadata: [..])` | `.tag(name, value)` on the message |
| `new Envelope(tags: [..])` | One `Category`, as Mailjet and Mailtrap take one |
| `Mail::to(..)->later($when, ..)` | `mail::to(..).queue(..).delay(..)` |

## What isn't supported yet

- No service has an idempotency key, so a send that times out after the service took it can
  arrive twice on retry, as with SES.
- `SentMessage` holds one ID, the first recipient's; Mandrill and Mailjet give each recipient
  their own, which their events carry.
- Per-recipient merge variables, Mandrill subaccounts and IP pools, Mailjet's sandbox mode and
  Mailtrap's batch sending.
- One webhook secret per service.
- SMTP: `MAIL_URL`, `MAIL_EHLO_DOMAIN` (the greeting names `[127.0.0.1]`), turning certificate
  checks off, DKIM signing, and a limit on connections at once.

Testing the crate: `cargo test --all-features` runs on SQLite; `TEST_DATABASE_URL` runs the
database tests on PostgreSQL or MySQL, and `TEST_MAILPIT_SMTP` with `TEST_MAILPIT_API` the SMTP
tests on Mailpit, as `.github/workflows/ci.yml` starts it. No test reaches a service.
