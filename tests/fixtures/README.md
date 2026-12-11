# Webhook fixtures

Written from each service's documented webhook payloads (no keys were used and nothing was
recorded from a live account), with the tests' own category (`shipping`) and metadata
(`order_id`) as this crate's transports send them:

- `mandrill/events.json`: the event list of Mailchimp Transactional's "Webhooks" and "Track and
  respond to activity with webhooks" guides: one of each message event, `send`, and a denylist
  sync event.
- `mailjet/events.json`: the samples of Mailjet's "Event types" page, as a grouped delivery.
- `mailersend/events.json`: MailerSend's payload of 2025 on (`data.message_id`, `data.meta`), for
  `activity.sent`, `activity.hard_bounced`, `activity.clicked` and `activity.suppressed`, and its
  earlier shape (`data.email`, `data.morph`) for a hard bounce, as Symfony's MailerSend bridge
  tests it (MIT).
- `mailtrap/events.json`: Mailtrap's "Webhooks" payload, `{"events": [..]}`, one of each event.
