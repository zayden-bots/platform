use std::time::Duration;

use jiff::{SignedDuration, Timestamp};
use tokio::time::sleep;
use tracing::debug;
use zayden_core::{
    CronCtx,
    JobRunner,
    PendingJob,
    WorkerJob,
    earliest_pending,
    prune_exhausted,
};

use crate::Result;

const DRAIN: Duration = Duration::from_secs(8);

pub(super) async fn run(
    mut jobs: Vec<WorkerJob>,
    cx: CronCtx,
    shutdown: impl Future<Output = ()>,
) -> Result<()> {
    tokio::pin!(shutdown);
    let mut runner = JobRunner::new();

    loop {
        let now = Timestamp::now();
        prune_exhausted(&mut jobs, now);
        let pending_jobs: Vec<PendingJob<WorkerJob>> = earliest_pending(&jobs, now);

        let sleep_duration = pending_jobs.first().map_or_else(
            || SignedDuration::new(60, 0),
            |next| {
                debug!("Next Job: {:?}", next.at);

                let now = Timestamp::now();
                if next.at > now {
                    next.at.duration_since(now)
                } else {
                    SignedDuration::new(0, 0)
                }
            },
        );

        if sleep_duration > SignedDuration::new(1, 0) {
            let std_duration = sleep_duration.try_into()?;
            tokio::select! {
                () = sleep(std_duration) => {},
                () = &mut shutdown => break,
            }
        }

        if !pending_jobs.is_empty() {
            for job in pending_jobs {
                let action = (job.action)(cx.clone());
                runner.spawn(&job.id, action);
            }
        }

        tokio::select! {
            () = sleep(Duration::from_secs(5)) => {},
            () = &mut shutdown => break,
        }
    }

    runner.drain(DRAIN).await;
    Ok(())
}
