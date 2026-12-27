use std::sync::Arc;
use std::time::Duration;

use futures::future::join_all;
use jiff::{SignedDuration, Timestamp};
use serenity::all::{Context, GuildId, UserId};
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::broadcast::{self};
use tokio::task::JoinError;
use tokio::time::error::Elapsed;
use tracing::{error, warn};
use zayden_app::events::AppEvent;
use zayden_app::mod_log::LOG_TASK;
use zayden_app::role_grants::{self, ROLE_TASK, RolePayload};
use zayden_app::state::AppState;
use zayden_app::tasks::{PLATFORM_STALE_AFTER, ScheduledTasks, Task};
use zayden_core::roles::{Progress, reconcile};
use zayden_core::{
    Capabilities,
    DM_TASK,
    DmPayload,
    HandlerError,
    Identity,
    POST_TASK,
    PostPayload,
    TaskCtx,
    as_u64,
    mod_log,
};

use crate::modules::ModuleSet;

/// What a spawned task ended with; `None` when no module runs its kind.
pub type Ended =
    Result<Result<Option<Result<(), HandlerError>>, Elapsed>, JoinError>;

const BATCH: i64 = 25;
const IDLE: Duration = Duration::from_secs(60);
const RETRY: Duration = Duration::from_secs(30);
const MIN_IDLE: Duration = Duration::from_secs(1);
const TASK_TIMEOUT: Duration = Duration::from_secs(240);
const MORE_ROLES: SignedDuration = SignedDuration::from_secs(10);
const ROLES_RETRY: SignedDuration = SignedDuration::from_mins(1);
/// Doublings of `ROLES_RETRY`, so a long outage is retried about hourly.
const ROLES_BACKOFF: u32 = 6;

pub(crate) fn spawn_task_runner(
    ctx: Context,
    app: Arc<AppState>,
    caps: Arc<Capabilities>,
    modules: Arc<ModuleSet>,
    me: Identity,
) {
    let mut kinds = modules.task_kinds();
    kinds.extend([POST_TASK, DM_TASK, ROLE_TASK, LOG_TASK]);

    let mut events = Some(app.subscribe());

    tokio::spawn(async move {
        let application_id = me.application_i64();

        loop {
            let delay = match poll(&ctx, &app, &caps, &modules, me, &kinds).await {
                Ok(true) => continue,
                Ok(false) => next_delay(&app, application_id, &kinds).await,
                Err(e) => {
                    warn!(error = ?e, "scheduled task poll failed");
                    RETRY
                },
            };

            sleep_until_woken(&mut events, me.application_id.get(), delay).await;
        }
    });
}

async fn poll(
    ctx: &Context,
    app: &Arc<AppState>,
    caps: &Arc<Capabilities>,
    modules: &Arc<ModuleSet>,
    me: Identity,
    kinds: &[&'static str],
) -> sqlx::Result<bool> {
    let application_id = me.application_i64();

    for task in ScheduledTasks::release_stale(&app.db, application_id).await? {
        error!(
            id = task.id,
            kind = task.kind,
            key = task.key,
            "scheduled task dropped after repeated claims",
        );
    }

    let batch =
        ScheduledTasks::claim_due(&app.db, application_id, kinds, BATCH).await?;
    let full = i64::try_from(batch.len()).is_ok_and(|len| len >= BATCH);

    let spawned = batch.into_iter().map(|task| {
        let ctx = ctx.clone();
        let app = Arc::clone(app);
        let caps = Arc::clone(caps);
        let modules = Arc::clone(modules);
        let owned = task.clone();
        let handle = tokio::spawn(async move {
            tokio::time::timeout(TASK_TIMEOUT, async {
                if matches!(owned.kind.as_str(), POST_TASK | DM_TASK) {
                    return Some(run_platform(&ctx, &owned).await);
                }
                if owned.kind == ROLE_TASK {
                    return Some(run_roles(&ctx, &app, me, &owned).await);
                }
                if owned.kind == LOG_TASK {
                    return Some(
                        mod_log::deliver(&ctx.http, &app.db, me.slot, &owned).await,
                    );
                }
                let cx = TaskCtx { ctx: &ctx, app, caps, me };
                modules.run_task(&cx, &owned).await
            })
            .await
        });
        (task, handle)
    });

    join_all(spawned.map(|(task, handle)| async move {
        let failed = failed(&task, handle.await);
        // A claim left in place is picked up by `release_stale`.
        if !(failed && modules.retries(&task.kind)) {
            complete(app, &task).await;
        }
    }))
    .await;

    Ok(full)
}

/// Logs a task that didn't succeed. A kind nobody runs is no failure: trying again
/// can't help.
pub fn failed(task: &Task, ended: Ended) -> bool {
    let (kind, key) = (&task.kind, &task.key);
    match ended {
        Ok(Ok(Some(Ok(())))) => return false,
        Ok(Ok(None)) => {
            error!(kind, key, "no module runs this scheduled task kind");
            return false;
        },
        Ok(Ok(Some(Err(e)))) => {
            error!(kind, key, error = ?e, "scheduled task failed");
        },
        Ok(Err(_)) => error!(kind, key, "scheduled task timed out"),
        Err(e) => error!(kind, key, error = ?e, "scheduled task panicked"),
    }
    true
}

async fn run_platform(ctx: &Context, task: &Task) -> Result<(), HandlerError> {
    if Timestamp::now().duration_since(task.run_at) > PLATFORM_STALE_AFTER {
        warn!(kind = task.kind, key = task.key, "platform task dropped as stale");
        return Ok(());
    }

    let sent = if task.kind == POST_TASK {
        let payload = task.payload::<PostPayload>().map_err(HandlerError::new)?;
        zayden_core::deliver_post(&ctx.http, &payload).await.map(drop)
    } else {
        let payload = task.payload::<DmPayload>().map_err(HandlerError::new)?;
        send_dm(ctx, &payload).await
    };

    if let Err(e) = sent {
        warn!(
            kind = task.kind,
            key = task.key,
            error = ?e,
            "platform task failed",
        );
    }
    Ok(())
}

/// Queues itself again until the guild's roles match its grants.
async fn run_roles(
    ctx: &Context,
    app: &AppState,
    me: Identity,
    task: &Task,
) -> Result<(), HandlerError> {
    let RolePayload { guild, attempt } =
        task.payload().map_err(HandlerError::new)?;
    let guild_id = GuildId::new(as_u64(guild));

    let (delay, attempt) = match reconcile(&ctx.http, &app.db, me, guild_id).await {
        Ok(Progress::Done) => return Ok(()),
        Ok(Progress::More) => (MORE_ROLES, 0),
        Ok(Progress::Waiting) => (ROLES_RETRY, 0),
        Err(e) => {
            warn!(error = ?e, guild, attempt, "role run failed");
            let step = attempt.min(ROLES_BACKOFF);
            (ROLES_RETRY * 2_i32.pow(step), step + 1)
        },
    };
    let run_at = Timestamp::now().checked_add(delay).unwrap_or(Timestamp::MAX);
    let mut conn = app.db.acquire().await?;
    role_grants::queue(&mut conn, me.slot, RolePayload { guild, attempt }, run_at)
        .await?;
    Ok(())
}

async fn send_dm(ctx: &Context, payload: &DmPayload) -> serenity::Result<()> {
    let dm = UserId::new(payload.user_id).create_dm_channel(&ctx.http).await?;
    ctx.http.send_message(dm.id.widen(), Vec::new(), &payload.message).await?;
    Ok(())
}

async fn complete(app: &AppState, task: &Task) {
    if let Err(e) = ScheduledTasks::complete(&app.db, task).await {
        warn!(
            kind = task.kind,
            key = task.key,
            error = ?e,
            "failed to complete scheduled task",
        );
    }
}

async fn next_delay(
    app: &AppState,
    application_id: i64,
    kinds: &[&'static str],
) -> Duration {
    match ScheduledTasks::next_due(&app.db, application_id, kinds).await {
        Ok(Some(next)) => Duration::try_from(Timestamp::now().duration_until(next))
            .unwrap_or(Duration::ZERO)
            .clamp(MIN_IDLE, IDLE),
        Ok(None) => IDLE,
        Err(e) => {
            warn!(error = ?e, "scheduled task poll failed");
            RETRY
        },
    }
}

async fn sleep_until_woken(
    events: &mut Option<broadcast::Receiver<AppEvent>>,
    application_id: u64,
    delay: Duration,
) {
    let sleep = tokio::time::sleep(delay);
    tokio::pin!(sleep);

    loop {
        let Some(rx) = events.as_mut() else {
            sleep.await;
            return;
        };

        tokio::select! {
            () = &mut sleep => return,
            event = rx.recv() => match event {
                Ok(AppEvent::TaskScheduled(id)) if id == application_id => return,
                Ok(AppEvent::Resync) | Err(RecvError::Lagged(_)) => return,
                Ok(_) => {},
                Err(RecvError::Closed) => *events = None,
            },
        }
    }
}
