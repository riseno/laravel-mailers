# laravel-mailers: API sketch

Written before the code, as the owner asked, and kept as the design the crate grew from. It says
what an application writes, and why each piece looks the way it does. The shipped API is in
`docs/api.md`; where the two differ, `docs/api.md` is right. What the security review and the
dogfood test changed since:

- URL attachments are downloaded by the crate from public addresses only, at most 5 HTTPS
  redirects, within the email's 25 MiB; an internal address is refused.
- Each application's mailers build their own HTTP clients, so applications in parallel tests don't
  share connections.
- Every `endpoint` is the service's origin, a `String`.
- `laravel_mailers::refused(&error)` tells a refusal from a failure worth retrying, and
  `laravel_mailers::testing::webhook` signs a test's webhook delivery as each service does.
- The app refuses to start with `MAILERS_WEBHOOK_RETENTION_DAYS` under 4, a `MANDRILL_WEBHOOK_URL`
  that isn't a URL, or a `MAILJET_WEBHOOK_SECRET` under 32 characters; the Mailjet secret is the
  basic auth password only, never part of the path, and a body is read only after the checks.
- There is no `SendAt`: the queue's `delay` is the one way to send later.

## What the framework gives a transport

Laravel Rust 0.3.0 ships Resend and SES. A package adds a transport by implementing
`laravel::mail::Transport` (`send(&Email) -> Result<SentMessage>`) and registering a named factory
with `app.mail().extend(name, factory)`; a mailer is `MailerConfig::custom(driver)` with optional
typed settings (`CustomMailer::settings`, read back with `MailerDefinition::settings::<T>()`).
The rendered `Email` has from, reply-to, to, cc, bcc, subject, HTML and text, attachments and
inline images (`content_id()`), custom headers, tags as `(name, value)` pairs, and options that a
message attaches with `Message::with(option)` and a transport reads with `email.option::<T>()`.
`SentMessage::new(id)` reports the provider's message ID, which `mail::to(..).send(..).await?`
returns and the `mail.send` span records.

So everything below goes through the framework's own message API: `tag` for metadata, `with`
for what only these services have. Nothing new to learn for sending.

## Install and configure

```toml
laravel-mailers = { version = "0.1", features = ["mandrill"] }   # or mailjet, mailersend, mailtrap
```

```rust
// src/app.rs
Application::configure().with_providers(|providers| {
    providers.add(laravel_mailers::MailersServiceProvider::new());
});
```

```ini
MAIL_MAILER=mandrill
MANDRILL_API_KEY=md-...
```

The provider defines a mailer per enabled feature, named after the service (`mandrill`,
`mailjet`, `mailersend`, `mailtrap`), from these variables, the way the framework defines
`resend` from `RESEND_API_KEY`:

| Mailer | Needs | Also reads |
| --- | --- | --- |
| `mandrill` | `MANDRILL_API_KEY` | `MANDRILL_SECRET` (therobfonz's name) |
| `mailjet` | `MAILJET_API_KEY`, `MAILJET_SECRET_KEY` | `MAILJET_APIKEY`, `MAILJET_APISECRET` (mailjet/laravel-mailjet's names) |
| `mailersend` | `MAILERSEND_API_KEY` | |
| `mailtrap` | `MAILTRAP_API_KEY` | `MAILTRAP_SANDBOX=true` and `MAILTRAP_INBOX_ID` send to a testing inbox instead |

Missing keys fail the send with a message naming the variable, as Resend's do; nothing is checked
at boot, so an application that never sends through a mailer needn't configure it.

A second account is a second mailer, as with Resend:

```rust
mail.add_mailer("marketing", laravel_mailers::Mandrill::new(env.require::<String>("MANDRILL_MARKETING_KEY")));
```

`Mandrill`, `Mailjet`, `MailerSend` and `Mailtrap` are the settings types (key, endpoint; Mailtrap's
inbox), shaped like `laravel::config::mail::Resend`, with `[redacted]` keys in `Debug`.

## Per-message options

| You write | Mandrill | Mailjet | MailerSend | Mailtrap |
| --- | --- | --- | --- | --- |
| `.tag("order_id", "42")` (the framework's tags) | `metadata` | `EventPayload` (JSON) | tag `order_id:42` (no metadata field) | `custom_variables` |
| `.with(Category::new("shipping"))` | `tags: ["shipping"]` | `CustomCampaign` | `tags` | `category` |
| `.with(Tracking::new().opens(false).clicks(false))` | `track_opens`, `track_clicks` | `TrackOpens`, `TrackClicks` | `settings.track_*` | ignored: Mailtrap tracks per domain |
| `.with(mandrill::Template::new("welcome").variable("name", "Ada"))` | `send-template`, `global_merge_vars` | | | |
| `.with(mailjet::Template::new(4321).variable(..))` | | `TemplateID`, `Variables` | | |
| `.with(mailersend::Template::new("z86org8m").variable(..))` | | | `template_id`, `personalization` | |
| `.with(mailtrap::Template::new("b81aabcd-..").variable(..))` | | | | `template_uuid`, `template_variables` |

Why this shape:

- **The framework's `tag(name, value)` is metadata.** It's a name and a value "that the provider
  stores with the email, for filtering and webhooks", which is what these services call metadata,
  and it comes back on every webhook event as `metadata`. MailerSend has no metadata, so its tags
  carry `name:value` and the webhook splits them back.
- **`Category` is the one label every service has** (Mandrill and MailerSend tags, Mailjet's
  campaign, Mailtrap's category). One per email, since Mailjet and Mailtrap take one; a crate-wide
  option, so switching services doesn't change a mailable. Not called `Tags`, which would read as
  the framework's `tag`.
- **`Tracking` is crate-wide** for the same reason; Mailtrap has no per-email switch and ignores it,
  as transports ignore options they don't read.
- **Templates are per service**, like `laravel::mail::resend::Template`: the IDs are the service's.
  A template supplies the body, so a message with a template and `html`/`text`/`view` fails, as
  Resend's does.
- **Scheduling** is the framework's `.queue(..).delay(..)`, for every service. A per-service
  `SendAt` for Mandrill and MailerSend, which hold an email, was sketched and shipped, then
  dropped by the owner (2026-12-11), so the queue's delay is the one way to send later.
- Reply-to: Mandrill takes it as a header; Mailjet, MailerSend and Mailtrap take one address and
  fail with a message for two. Inline images (`embed`) go as each service's inline attachment.
- **Errors**: a service's error response becomes the framework's `Rejection` (the type Resend
  uses), carrying the response, so a queued email retries on 429 and 5xx and fails at once on
  other 4xx. Mandrill answers most errors with 500 and an error `name`; any name but
  `GeneralError` and `ServiceUnavailable` is permanent. An email every recipient of which the
  service refused (Mandrill `rejected`, MailerSend `ALL_SUPPRESSED`) and options that can't be
  sent are permanent too.
- **The message ID** is the service's: Mandrill's and Mailjet's first recipient's `_id` /
  `MessageID`, MailerSend's `X-Message-Id`, Mailtrap's first `message_ids`.

## Webhooks

One route, `POST /laravel-mailers/{service}` (prefix `MAILERS_WEBHOOK_PATH`), outside the `web`
group. A service's route answers 404 until its secret is set:

| Service | Secret | Check |
| --- | --- | --- |
| Mandrill | `MANDRILL_WEBHOOK_KEY` | `X-Mandrill-Signature`: base64 HMAC-SHA1 of the webhook URL and the sorted form fields; the URL is `MANDRILL_WEBHOOK_URL`, else `APP_URL` and the route's path. `HEAD` answers 200, as Mandrill checks the URL with it |
| Mailjet | `MAILJET_WEBHOOK_SECRET` | the basic auth password (`https://mailjet:SECRET@example.com/laravel-mailers/mailjet`) |
| MailerSend | `MAILERSEND_WEBHOOK_SECRET` | `Signature`: hex HMAC-SHA256 of the body |
| Mailtrap | `MAILTRAP_WEBHOOK_SECRET` | `Mailtrap-Signature`: hex HMAC-SHA256 of the body |

The route verifies, splits the delivery into events (Mandrill and Mailtrap send batches, Mailjet
groups when asked), stores each event once in `mailers_webhook_events` under
`{service}:{id}` (MailerSend's `data.id`, Mailtrap's `event_id`; Mandrill and Mailjet have no event
ID, so a SHA-256 of the event: Mailjet's whole event, Mandrill's without `msg`, which is a
snapshot of the message that can change between retries), and queues one `ProcessWebhook` for
the events not processed yet, then answers 200. The job marks each event processed in the
transaction that dispatches its Laravel event (laravel-workos's pattern), so retries, two
servers and two workers process an event once.

Events, each with `service`, `event_id`, `message_id`, `recipient`, `at`, `tags` (the
`Category`), `metadata` (the `tag`s), `reason` and the service's `payload`:

| Event | Mandrill | Mailjet | MailerSend | Mailtrap |
| --- | --- | --- | --- | --- |
| `Delivered` | `delivered` | `sent` | `activity.delivered` | `delivery` |
| `Bounced { hard }` | `hard_bounce`, `soft_bounce` | `bounce` (`hard_bounce`) | `activity.hard_bounced`, `activity.soft_bounced` | `bounce`, `soft bounce` |
| `Complained` | `spam` | `spam` | `activity.spam_complaint` | `spam` |
| `Opened` | `open` | `open` | `activity.opened`, `activity.opened_unique` | `open` |
| `Clicked { url }` | `click` | `click` | `activity.clicked`, `activity.clicked_unique` | `click` |
| `Unsubscribed` | `unsub` | `unsub` | `activity.unsubscribed` | `unsubscribe` |
| `Deferred` | `deferral` | | `activity.deferred` | |
| `Rejected` | `reject` | `blocked` | `activity.suppressed` | `reject`, `suspension` |

Other events (Mandrill's `send`, MailerSend's `activity.sent`, sync and inbound events) are
answered 200 and not stored.

```rust
use laravel::event::{Event, listener};
use laravel_mailers::Bounced;

#[listener]
pub async fn suppress(event: Event<Bounced>) -> laravel::Result<()> {
    if event.hard {
        Suppression::add(&event.recipient).await?;
    }
    Ok(())
}
```

`mailers:prune` (daily, on one server) deletes processed events after
`MAILERS_WEBHOOK_RETENTION_DAYS` (7), longer than any service retries a delivery.

## Testing an application

The framework's `mail::fake()` records email before any transport, so these transports need
nothing of their own: assert the options with `email.option::<T>()` on the recorded email
(`SentEmail` dereferences to `Email`), or a template with its getters. The fake runs no transport
checks, so `laravel::http::client::fake()` answers the services to run them, and
`laravel_mailers::testing::webhook` signs a delivery for the routes.

## Left out, on purpose

- Provider-side idempotency: none of the four has an idempotency key, so a timeout after the
  service accepted an email can send it twice on retry (as SES).
- Per-recipient merge variables and personalization: Laravel sends one email per recipient.
- Mailjet's sandbox mode, Mandrill subaccounts and IP pools, Mailtrap's bulk stream (its
  `endpoint` reaches it), MailerSend's `precedence_bulk`: options can follow when asked.
