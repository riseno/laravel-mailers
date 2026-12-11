# Changelog

## Unreleased

- The `mandrill`, `mailjet`, `mailersend` and `mailtrap` features, each a mailer named after the
  service, configured from its key in the environment: every email field, the framework's tags as
  metadata, `Category`, `Tracking`, each service's `Template`, and `SendAt` for Mandrill and
  MailerSend. Mailtrap sends to a sandbox inbox with `MAILTRAP_SANDBOX` and `MAILTRAP_INBOX_ID`,
  and never sends for real with `MAILTRAP_SANDBOX=true`, or with an inbox and no
  `MAILTRAP_SANDBOX`.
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
