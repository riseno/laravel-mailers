# laravel-mailers: reference

Every public item, setting, option, webhook event and error. The README is the guide;
`docs/api-sketch.md` has the reasoning behind the shape.

## Features

| Feature | Adds |
| --- | --- |
| `mandrill` | The `mandrill` mailer, `Mandrill`, `mandrill::Template`, `POST /laravel-mailers/mandrill` |
| `mailjet` | The `mailjet` mailer, `Mailjet`, `mailjet::Template`, `POST /laravel-mailers/mailjet` |
| `mailersend` | The `mailersend` mailer, `MailerSend`, `mailersend::Template`, `POST /laravel-mailers/mailersend` |
| `mailtrap` | The `mailtrap` mailer, `Mailtrap`, `mailtrap::Template`, `POST /laravel-mailers/mailtrap` |
| `smtp` | The `smtp` mailer, `Smtp`, `Encryption` (no webhook: SMTP has none) |

None is on by default. The crate needs `laravel-rust`'s `database` with a driver (the webhook
events are stored), which the application's own `laravel-rust` features pick.

## Public items

| Item | What it is |
| --- | --- |
| `MailersServiceProvider::new()` | Registers the mailers, the transports, the webhook route, the migration, `ProcessWebhook` and `mailers:prune` (daily, `on_one_runner`) |
| `MailersConfig` | Section: `webhook_path`, `webhook_retention_days`, the webhook secrets |
| `Mandrill { key, endpoint }`, `::new(key)`, `::from_env(env)`, `.endpoint(..)` | A Mandrill mailer's settings; `Into<MailerConfig>` for `mail.add_mailer` |
| `Mailjet { key, secret, endpoint }`, `::new(key, secret)`, `::from_env`, `.endpoint` | A Mailjet mailer's settings |
| `MailerSend { key, endpoint }`, `::new(key)`, `::from_env`, `.endpoint` | A MailerSend mailer's settings |
| `Mailtrap { key, sandbox, inbox_id, endpoint }`, `::new(key)`, `::from_env`, `.sandbox(inbox_id)`, `.endpoint` | A Mailtrap mailer's settings |
| `Smtp { host, port, encryption, username, password, timeout }`, `::new(host)`, `::from_env`, `.port(..)`, `.encryption(..)`, `.credentials(username, password)`, `.timeout(..)` | An SMTP mailer's settings; `new` is STARTTLS, port 587, no login, 60 seconds |
| `Encryption::Tls`, `::StartTls`, `::None`; `FromStr` (`tls` or `ssl`, `starttls`, `none`) | How an SMTP mailer encrypts: TLS from the start, STARTTLS the server must offer, or none |
| `Category::new(name)`, `.name()` | Option every transport here reads: the email's kind |
| `Tracking::new()`, `.opens(bool)`, `.clicks(bool)` | Option: this email's tracking |
| `mandrill::Template::new(name)`, `.variable(name, value)`, `.name()`, `.variables()` | Option: a Mandrill template, `messages/send-template` |
| `mailjet::Template::new(id)`, `.variable(..)`, `.id()`, `.variables()` | Option: a Mailjet template |
| `mailersend::Template::new(id)`, `.variable(..)`, `.id()`, `.variables()` | Option: a MailerSend template |
| `mailtrap::Template::new(uuid)`, `.variable(..)`, `.uuid()`, `.variables()` | Option: a Mailtrap template |
| `Delivered`, `Bounced`, `Complained`, `Opened`, `Clicked`, `Unsubscribed`, `Deferred`, `Rejected` | The Laravel events (below) |
| `Service` | `Mandrill`, `Mailjet`, `MailerSend`, `Mailtrap`; `as_str()`, `Display` |
| `ProcessWebhook { ids }` | The queued job, `laravel-mailers.process-webhook`: 5 tries, backoff 10 s, 1 min, 5 min, 30 min |
| `webhook` | The route handler, for `route!(laravel_mailers::webhook, ..)` |
| `Error::NotConfigured { mailer, variable }` | A mailer that can't send until `variable` is set |
| `refused(&error)` | Whether sending the email again can't deliver it, the errors a queued email stops at (below) |
| `testing::webhook(&app, service, payload)` | A test's webhook delivery of `payload`, the JSON the service sends, signed as the service signs it with the application's secret |

Options that another transport doesn't read are ignored by it, as the framework's are: a
`mandrill::Template` sent through Mailtrap's mailer is sent without it.

## Settings

| Variable | Sets | Default |
| --- | --- | --- |
| `MAIL_MAILER` | The default mailer: `mandrill`, `mailjet`, `mailersend`, `mailtrap`, `smtp` (the framework's) | `log` |
| `MANDRILL_API_KEY` (or `MANDRILL_SECRET`) | The `mandrill` mailer's key | none: sending fails |
| `MAILJET_API_KEY` (or `MAILJET_APIKEY`), `MAILJET_SECRET_KEY` (or `MAILJET_APISECRET`) | The `mailjet` mailer's keys | none |
| `MAILERSEND_API_KEY` | The `mailersend` mailer's token | none |
| `MAILTRAP_API_KEY` | The `mailtrap` mailer's token | none |
| `MAILTRAP_SANDBOX`, `MAILTRAP_INBOX_ID` | `MAILTRAP_SANDBOX=true` sends to the inbox, and fails without one; `MAILTRAP_SANDBOX=false` sends for real, whatever the inbox; an inbox without `MAILTRAP_SANDBOX` fails to send rather than guess | unset, none |
| `MAIL_HOST` | The `smtp` mailer's server, a host name or IP address, which its certificate must name | none: sending fails |
| `MAIL_PORT` | Its port | `MAIL_ENCRYPTION`'s: 465, 587 or 25 |
| `MAIL_ENCRYPTION` | `tls` (or `ssl`), `starttls` or `none` | `tls` on port 465, `starttls` on any other |
| `MAIL_USERNAME`, `MAIL_PASSWORD` | Its login, `AUTH PLAIN` or `LOGIN`; none without a user name | none |
| `MAIL_TIMEOUT` | Seconds a send may take, connecting included | `60` |
| `MAILERS_WEBHOOK_PATH` | The webhook routes' prefix | `/laravel-mailers` |
| `MAILERS_WEBHOOK_RETENTION_DAYS` | How long `mailers:prune` keeps processed events, and the oldest event the webhooks take; at least 4, as MailerSend retries for 3 days | `7` |
| `MANDRILL_WEBHOOK_KEY` | The Mandrill webhook's key; without it the route answers 404 | none |
| `MANDRILL_WEBHOOK_URL` | The URL Mandrill signs, an `http` or `https` URL, when it isn't `APP_URL` and the route's path | `APP_URL` + path |
| `MAILJET_WEBHOOK_SECRET` | The secret in the Mailjet webhook's URL, at least 32 characters | none |
| `MAILERSEND_WEBHOOK_SECRET` | The MailerSend webhook's signing secret | none |
| `MAILTRAP_WEBHOOK_SECRET` | The Mailtrap webhook's signing secret | none |

The application refuses to start with a retention under 4 days, a `MANDRILL_WEBHOOK_URL` that
isn't a URL or a `MAIL_ENCRYPTION` that isn't one of the three, as with any variable that doesn't parse, and to boot with a `MAILJET_WEBHOOK_SECRET`
under 32 characters, with a message that leaves the secret out.

Endpoints, each mailer's origin and the path the transport adds: Mandrill `https://mandrillapp.com`
(`/api/1.0/messages/send.json`, `/api/1.0/messages/send-template.json`); Mailjet
`https://api.mailjet.com` (`/v3.1/send`, basic auth); MailerSend `https://api.mailersend.com`
(`/v1/email`, bearer); Mailtrap `https://send.api.mailtrap.io` (`/api/send`), and for a sandbox
`https://sandbox.api.mailtrap.io` (`/api/send/{inbox_id}`) (bearer). `endpoint` changes the
origin, as for a proxy, a test's server or Mailtrap's bulk stream, `https://bulk.api.mailtrap.io`.
A mailer the application defines under a provider's name replaces the provider's.

## What each email field becomes

| Email | Mandrill | Mailjet | MailerSend | Mailtrap |
| --- | --- | --- | --- | --- |
| from | `from_email`, `from_name` | `From` | `from` | `from` |
| to, cc, bcc | `to[]` with `type`; `preserve_recipients` when more than one is shown | `To`, `Cc`, `Bcc` | `to`, `cc`, `bcc` | `to`, `cc`, `bcc` |
| reply-to | the `Reply-To` header (several allowed) | `ReplyTo` (one) | `reply_to` (one) | `reply_to` (one) |
| subject, html, text | `subject`, `html`, `text` | `Subject`, `HTMLPart`, `TextPart` | `subject`, `html`, `text` | `subject`, `html`, `text` |
| attachments | `attachments[]` (`type`, `name`, `content`) | `Attachments[]` | `attachments[]` | `attachments[]` (`disposition: attachment`) |
| `embed`ded images | `images[]` (`name` = content ID) | `InlinedAttachments[]` (`ContentID`) | `attachments[]` (`disposition: inline`, `id`) | `attachments[]` (`disposition: inline`, `content_id`) |
| headers | `headers` | `Headers` | `headers[]` (Professional plan) | `headers` |
| `tag(name, value)` | `metadata` | `EventPayload`, a JSON object | the tag `name:value` | `custom_variables` |
| `Category` | `tags: [name]` | `CustomCampaign` | `tags` | `category` |
| `Tracking` | `track_opens`, `track_clicks` | `TrackOpens`, `TrackClicks` (`enabled`/`disabled`) | `settings.track_opens`, `settings.track_clicks` | ignored (per domain) |
| `Template` | `template_name`, `template_content: []`, `global_merge_vars` | `TemplateID`, `TemplateLanguage: true`, `Variables` | `template_id`, `personalization` for each `To` | `template_uuid`, `template_variables` |
| message ID returned | first sent recipient's `_id` | first `To`'s `MessageID` | `X-Message-Id` | first of `message_ids` |

Inline images in an email without HTML go as attachments, as the framework's MIME does. URL
attachments are downloaded first, as none of the services fetches a URL, and count toward the
email's 25 MiB with the others. A download goes to public addresses only: an IP address in the
URL, and every address its host resolves to, must not be loopback, private, link-local (such as
`169.254.169.254`), shared, reserved, documentation or multicast. It follows at most 5
redirects, each to HTTPS and checked the same way, and doesn't use `HTTPS_PROXY`, which would
resolve the host itself. Otherwise the send is refused, with what to do instead: for an internal address, attach a file
from your own network with `Attachment::from_storage`, `from_path` or `from_bytes`. A `Category`
can't contain line breaks or other control characters, as some services put it in a header, and
MailerSend's can't contain `:`, which its webhook would read back as a `tag`.

The `smtp` mailer sends the email as MIME, as the framework writes it for SES, with every field
in its headers but Bcc, which only the envelope has, and URL attachments downloaded as above. The
`tag`s, `Category`, `Tracking` and templates are left out. The send returns the `Message-ID`, the
email's ID at the sender's domain, which stays the same across retries. Each send takes the last
connection a send left open, if it answers `NOOP` within 5 seconds, or opens one; up to 10 are
kept, each for a minute, and as many go at once as the application sends. Certificates are checked
against the platform's trusted authorities, as the framework's HTTP client does. The password
never appears in `Debug`, a log line or an error, but lettre's own `tracing` feature, which this
crate leaves off, logs the `AUTH` command at `debug`: don't turn it on.

To send later through any service, queue the email with a `delay`:
`mail::to(..).queue(message).delay(1.day())`.

A template supplies the body, so a message with one and `html`, `text` or `view` fails; Mailtrap's
also supplies the subject. MailerSend takes at most 5 tags, the `Category` and the `tag`s together.

## Errors

| When | Error | A queued email |
| --- | --- | --- |
| The mailer's key isn't set, or Mailtrap's sandbox inbox, or `MAILTRAP_SANDBOX` while `MAILTRAP_INBOX_ID` is | `Error::NotConfigured`: "the `mandrill` mailer can't send until MANDRILL_API_KEY is set"; for Mailtrap's, what each value does | retries |
| The service answers 429 or 5xx (Mandrill: 5xx with `GeneralError` or `ServiceUnavailable`) | the framework's `Rejection`, "Mandrill rejected the email with HTTP 503: .." | retries |
| The service answers any other 4xx, or Mandrill a 5xx with another error `name` | `Rejection`, marked refused | fails |
| Every recipient refused (Mandrill `rejected`/`invalid`, MailerSend `ALL_SUPPRESSED`) | the framework's `Refused`, naming each address and why | fails |
| An option the service can't take: a template with a body, a Mailtrap template with a subject, two reply-to addresses for Mailjet, MailerSend or Mailtrap, over 5 MailerSend tags, a `Category` with a line break (or a `:` for MailerSend), attachments over 25 MiB together, a Mailtrap sandbox whose endpoint is the sending API's, a URL attachment on an internal address or redirected to HTTP or more than 5 times | `Refused`, "..: keep one `reply_to`", saying what to change | fails |
| The response repeats the request's key or token, as an echoing proxy can | an error without the response, so the key stays out of it | retries a 5xx, 408, 409 or 429; fails otherwise |
| The service can't be reached | the HTTP client's error, "couldn't send the email to Mailjet" | retries |
| SMTP: a `5xx` reply: a refused login (534, 535, 538), a login or STARTTLS required (530), too large (552), a refused recipient or sender | `Refused`, "smtp.example.com:587 refused the login (535 5.7.8 ..): check MAIL_USERNAME and MAIL_PASSWORD", with the server's reply unless it repeats the password | fails |
| SMTP: a `4xx` reply, a server that can't be reached, TLS that fails (an untrusted certificate, or `tls` to a port that starts in plain text), no STARTTLS or login offered, or no answer within `MAIL_TIMEOUT` | an error saying what to set, such as "if it starts in plain text (usually port 587 or 25), set MAIL_ENCRYPTION=starttls" | retries |

## The webhook route

`HEAD`/`POST {MAILERS_WEBHOOK_PATH}/{service}`, outside the `web` group (no session, no
CSRF), body up to 32 MiB (MailerSend: 1 MiB, one event). The service, its secret and Mailjet's
credentials are checked before the body is read. An event older than
`MAILERS_WEBHOOK_RETENTION_DAYS` is logged and left out as a replay: no service's signature
carries a time.

| Service | Body | Check | ID stored |
| --- | --- | --- | --- |
| Mandrill | form field `mandrill_events`: JSON list, up to 1,000 | `X-Mandrill-Signature` = base64 HMAC-SHA1(key, URL + each field's name and value, sorted) | SHA-256 of the event without `msg`, with its message ID and recipient |
| Mailjet | one JSON event, or a list ("group events") | basic auth password, any user name, compared in constant time (never in the path, which is logged) | SHA-256 of the event |
| MailerSend | one JSON event | `Signature` = hex HMAC-SHA256(secret, body) | `data.id` |
| Mailtrap | `{"events": [..]}` or JSON lines | `Mailtrap-Signature` = hex HMAC-SHA256(secret, body) | `event_id` |

| Answer | When |
| --- | --- |
| 200 `OK` | Stored and queued; also a repeat, an empty delivery, events that aren't one of the eight, and `HEAD` |
| 400 | A body that isn't the service's |
| 401 | Mailjet without the secret as its basic auth password (with `WWW-Authenticate`) |
| 403 | A signature that doesn't match |
| 404 | A service whose secret isn't set, or whose feature is off |
| 413 | Over 32 MiB, or 1 MiB for MailerSend |
| 500 | The events couldn't be stored or queued; the service sends them again |

An event without a message ID or recipient is logged and left out rather than refusing the
delivery, which the service would send again and again.

## The events

Each is `#[derive(Event, Queueable, Serialize, Deserialize, Clone, Debug, PartialEq)]` with these
fields:

| Field | Type | Holds |
| --- | --- | --- |
| `service` | `Service` | Which service sent it |
| `event_id` | `String` | The stored ID (above) |
| `message_id` | `String` | The service's message ID, as a send returned it |
| `recipient` | `String` | The address |
| `at` | `Timestamp` | When, as the service says (the receipt time if it doesn't) |
| `tags` | `Vec<String>` | The service's tags: the `Category` |
| `metadata` | `BTreeMap<String, String>` | The email's `tag`s, as the service kept them |
| `reason` | `Option<String>` | The service's reason: SMTP reply, bounce description, complaint source, suppression reason |
| `payload` | `serde_json::Value` | The service's event as sent |

`Bounced` adds `hard: bool`; `Clicked` adds `url: Option<String>`.

| Event | Mandrill | Mailjet | MailerSend | Mailtrap |
| --- | --- | --- | --- | --- |
| `Delivered` | `delivered` | `sent` | `activity.delivered` | `delivery` |
| `Bounced` (`hard`) | `hard_bounce` (true), `soft_bounce` | `bounce` (`hard_bounce`) | `activity.hard_bounced` (true), `activity.soft_bounced` | `bounce` (true), `soft bounce` |
| `Complained` | `spam` | `spam` | `activity.spam_complaint` | `spam` |
| `Opened` | `open` | `open` | `activity.opened`, `activity.opened_unique` | `open` |
| `Clicked` (`url`) | `click` | `click` | `activity.clicked`, `activity.clicked_unique` | `click` |
| `Unsubscribed` | `unsub` | `unsub` | `activity.unsubscribed` | `unsubscribe` |
| `Deferred` | `deferral` | | `activity.deferred` | |
| `Rejected` | `reject` | `blocked` | `activity.suppressed` | `reject`, `suspension` |

Not dispatched: Mandrill's `send`, sync (allowlist/denylist) and inbound events; MailerSend's
`activity.sent`, surveys and account events; Mailtrap's activity log. MailerSend's two payload
shapes are read: `data.message_id`/`data.recipient`/`data.meta` (2025 on), and
`data.email.message.id`/`data.email.recipient.email`/`data.morph`.

## Storage

`mailers_webhook_events` (migration `0001_01_02_200001`): `id` (primary, `{service}:{event_id}`),
`service`, `event`, `activity` (the normalized event as JSON), `received_at`, `processed_at`
(null until dispatched), `last_error`; index (`processed_at`, `received_at`). The route stores
with `insert_or_ignore` in chunks of 100 and queues one `ProcessWebhook` per delivery; the job
claims each event with `UPDATE .. WHERE processed_at IS NULL` inside `transaction_with_attempts(3)`
and dispatches it there, so its listeners run after the commit. `#[listener(at_dispatch)]`
listeners run in that transaction: their failure rolls the claim back and the job retries.
`mailers:prune` deletes processed rows older than `MAILERS_WEBHOOK_RETENTION_DAYS`.
