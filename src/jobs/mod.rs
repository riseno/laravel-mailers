//! The queued job that processes each stored webhook event, once.

use laravel::db;
use laravel::queue::{Queueable, job};

use crate::models::webhook_event;

/// Processes the stored webhook events `ids`: dispatches each as its Laravel event, such as
/// [`Bounced`](crate::Bounced). The webhook route queues one per delivery; a test sees it with
/// the queue's fake:
///
/// ```no_run
/// # async fn example(app: laravel::Application) {
/// use laravel::queue;
/// use laravel::testing::MakesHttpRequests;
///
/// let queue = queue::fake();
/// // app.post("/laravel-mailers/mailtrap").header("mailtrap-signature", ..).body(..).await;
/// queue.assert_pushed::<laravel_mailers::ProcessWebhook>();
/// # }
/// ```
///
/// Each event is marked processed in the transaction that dispatches it, so however many times
/// it's delivered or queued, and however many workers run, it's dispatched once: a second worker
/// waits for the first's row lock, then finds it processed. A failure rolls the mark back, keeps
/// the error in `last_error`, and the queue tries again for the events left.
#[derive(Debug, Clone, Queueable)]
pub struct ProcessWebhook {
    /// The events' keys in `mailers_webhook_events`, `{service}:{event_id}`.
    pub ids: Vec<String>,
}

#[job(
    name = "laravel-mailers.process-webhook",
    tries = 5,
    backoff = [10.seconds(), 1.minutes(), 5.minutes(), 30.minutes()],
)]
impl ProcessWebhook {
    async fn handle(self) -> laravel::Result<()> {
        let mut failure = None;
        for id in &self.ids {
            let outcome = db::transaction_with_attempts(3, async |_| {
                match webhook_event::claim(id).await? {
                    Some(activity) => activity.dispatch().await,
                    None => Ok(()),
                }
            })
            .await;
            if let Err(error) = outcome {
                tracing::warn!(event = id, %error, "A mail webhook event couldn't be processed yet");
                webhook_event::failed(id, &error.to_string()).await?;
                failure = Some(error);
            }
        }

        failure.map_or(Ok(()), Err)
    }
}
