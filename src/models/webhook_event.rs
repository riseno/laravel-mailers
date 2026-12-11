//! The `mailers_webhook_events` table: each webhook event, stored once under its key, and marked
//! processed in the transaction that dispatches it.

use laravel::db::{self, col, values};
use laravel::time::Timestamp;

use crate::events::Activity;

pub(crate) const TABLE: &str = "mailers_webhook_events";

/// Rows a statement inserts at most, well under every database's limit on bound values.
const CHUNK: usize = 100;

/// Stores each event unless it's stored already, and returns every event's key.
pub(crate) async fn store(activities: &[Activity]) -> laravel::Result<Vec<String>> {
    let received_at = laravel::now().timestamp();
    for chunk in activities.chunks(CHUNK) {
        let rows = chunk
            .iter()
            .map(|activity| {
                Ok(values! {
                    id: activity.key(),
                    service: activity.service.as_str(),
                    event: activity.kind.as_str(),
                    activity: serde_json::to_string(activity)?,
                    received_at: received_at,
                })
            })
            .collect::<laravel::Result<Vec<_>>>()?;
        db::table(TABLE).insert_or_ignore(rows).await?;
    }

    Ok(activities.iter().map(Activity::key).collect())
}

/// Marks the event processed and returns it, or `None` when it's processed already. Inside the
/// transaction that dispatches it, the update's row lock makes another worker wait until this
/// one commits, or rolls back and leaves the event to it.
pub(crate) async fn claim(id: &str) -> laravel::Result<Option<Activity>> {
    let claimed = db::table(TABLE)
        .filter(col("id").eq(id) & col("processed_at").is_null())
        .update(values! { processed_at: laravel::now().timestamp(), last_error: None::<String> })
        .await?;
    if claimed == 0 {
        return Ok(None);
    }
    let activity: String = db::table(TABLE)
        .filter(col("id").eq(id))
        .value("activity")
        .await?
        .ok_or_else(|| {
            laravel::abort_with(
                500,
                format!("the webhook event `{id}` was claimed and is gone"),
            )
        })?;

    Ok(Some(serde_json::from_str(&activity)?))
}

/// Keeps why processing the event failed, for whoever looks at it.
pub(crate) async fn failed(id: &str, error: &str) -> laravel::Result<()> {
    db::table(TABLE)
        .filter(col("id").eq(id))
        .update(values! { last_error: error })
        .await?;
    Ok(())
}

/// Deletes the processed events received before `before`.
pub(crate) async fn prune(before: Timestamp) -> laravel::Result<u64> {
    db::table(TABLE)
        .filter(col("processed_at").is_not_null() & col("received_at").lt(before))
        .delete()
        .await
}
