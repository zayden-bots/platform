use std::time::Duration;

use tokio::sync::oneshot;
use tokio::time::sleep;
use zayden_core::JobRunner;

async fn settle() {
    sleep(Duration::from_millis(50)).await;
}

#[tokio::test]
async fn second_spawn_of_a_running_id_is_skipped() {
    let mut runner = JobRunner::new();
    let (release, hold) = oneshot::channel::<()>();

    assert!(runner.spawn("job", async move {
        let _ = hold.await;
    }));
    assert!(!runner.spawn("job", async {}));
    assert!(runner.spawn("other", async {}));
    assert_eq!(runner.len(), 2);

    let _ = release.send(());
    settle().await;

    assert!(runner.spawn("job", async {}));
}

#[tokio::test]
async fn panicking_job_does_not_block_the_next_run() {
    let mut runner = JobRunner::new();

    assert!(runner.spawn("job", async {
        std::panic::panic_any("boom");
    }));
    settle().await;

    assert!(runner.spawn("job", async {}));
}

#[tokio::test]
async fn drain_waits_for_running_jobs() {
    let mut runner = JobRunner::new();
    assert!(runner.is_empty());
    runner.spawn("job", async {
        sleep(Duration::from_millis(20)).await;
    });
    assert!(!runner.is_empty());

    runner.drain(Duration::from_secs(5)).await;
}
