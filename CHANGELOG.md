# Changelog

## 0.4.0

Released on 2026-12-27.

- Supports `laravel-rust` 0.7.0, which it now requires, and its `laravel-rust-queue` pin moves with it. For `laravel-rust` 0.5, stay on 0.3. There is no release for `laravel-rust` 0.6.
- No changes to the API: the only forced change is inside the crate, where 0.7.0's `Refused` is made with `Refused::new`.

## 0.3.1

Released on 2026-12-25.

- The `smtp` feature: the `smtp` mailer, configured from Laravel's `MAIL_HOST`, `MAIL_PORT`,
  `MAIL_USERNAME`, `MAIL_PASSWORD`, `MAIL_ENCRYPTION` (`tls`, `starttls` or `none`) and
  `MAIL_TIMEOUT`, or `Smtp::new(host)` with `.port`, `.encryption`, `.credentials` and `.timeout`
  for another mailer. Without `MAIL_ENCRYPTION`, port 465 is TLS and any other STARTTLS, never
  plain text. It's lettre over rustls, with the platform's certificate checks.
- Connections are kept for the next send, up to 10 for a minute each, and sends at once open
  their own. A whole send, connecting included, has `MAIL_TIMEOUT` (60 seconds).
- A refused login, recipient or size fails a queued email at once; a 4xx reply, an unreachable
  server, a TLS failure and a timeout retry. Each error says what to set, and leaves the password
  out, also when the server's reply repeats it. URL attachments are downloaded from public
  addresses only, as for the services.

## 0.3.0

- Requires `laravel-rust` 0.5.0, and its `laravel-rust-queue` pin moves with it. For `laravel-rust` 0.4, stay on 0.2.
- No changes to the API: 0.5.0's breaking changes (job dispatch returning an `Option`, `retry_on_lost_connection` removed, new fields on `App`) don't touch this crate. `ProcessWebhook` is dispatched with the result ignored, as before.
- Laravel 0.5.0 runs a write outside a transaction again after a dropped connection. Each of this crate's is safe to repeat: the event insert is `insert_or_ignore` on the primary key, the error note and the prune are idempotent, and the claim runs inside a transaction.

## 0.2.0

- Requires `laravel-rust` 0.4.0, and its `laravel-rust-queue` pin moves with it. For `laravel-rust` 0.3, stay on 0.1.
- No other changes: the transports, their features and the webhook store are the same.

## 0.1.0

Mandrill, Mailjet, MailerSend and Mailtrap mail transports for Laravel Rust, over each service's
HTTPS API, each behind its own feature (none on by default), with their verified webhooks.

- The `mandrill`, `mailjet`, `mailersend` and `mailtrap` features, each a mailer named after the
  service, configured from its key in the environment: every email field, the framework's tags as
  metadata, `Category`, `Tracking` and each service's `Template`, with getters. Mailtrap sends to
  a sandbox inbox with `MAILTRAP_SANDBOX=true` and `MAILTRAP_INBOX_ID`, and never sends for real
  with `MAILTRAP_SANDBOX=true`, or with an inbox and no `MAILTRAP_SANDBOX`;
  `MAILTRAP_SANDBOX=false` sends for real. The queue's `delay` sends later through any of them.
- URL attachments are downloaded from public addresses only, within the email's 25 MiB.
- The services' errors are the framework's `Rejection`, so queued email retries rate limits and
  outages and stops at refusals.
- `POST /laravel-mailers/{service}` verifies each service's webhook, stores each event once in
  `mailers_webhook_events`, queues `ProcessWebhook`, and dispatches `Delivered`, `Bounced`,
  `Complained`, `Opened`, `Clicked`, `Unsubscribed`, `Deferred` and `Rejected`, once across
  retries and servers. `mailers:prune` runs daily. An event older than
  `MAILERS_WEBHOOK_RETENTION_DAYS` is left out as a replay, and a body is read only once its
  service, secret and credentials check out. Mailjet's secret is its basic auth password, never
  part of the path.
- Each application's mailers have HTTP connections of their own, as the framework's client, so
  applications in parallel tests no longer wait on or fail with another's runtime ("runtime
  dropped the dispatch task").
- Every mailer's `endpoint` is the service's origin, a `String`: Mandrill's is
  `https://mandrillapp.com`, and Mailtrap's follows the sandbox unless set.
- The application refuses to start with `MAILERS_WEBHOOK_RETENTION_DAYS` under 4, which would
  drop the services' retries (0 dropped every event), or a `MANDRILL_WEBHOOK_URL` that isn't a
  URL, and to boot with a `MAILJET_WEBHOOK_SECRET` under 32 characters.
- `laravel_mailers::refused(&error)` tells a refusal from a failure worth retrying, and
  `laravel_mailers::testing::webhook` signs a test's webhook delivery as each service does.
- Each refusal says what to do next, such as linking to an attachment over 25 MiB, or setting
  `MAILTRAP_SANDBOX` to `true` or `false`.
