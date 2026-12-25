use std::future::Future;
use std::time::Duration;

use async_trait::async_trait;
use bot_runtime::tasks::failed;
use bot_runtime::{BotError, ModuleList, ModuleSet, RegistryBuilder};
use jiff::Timestamp;
use serde_json::Value;
use zayden_app::tasks::Task;
use zayden_core::{HandlerError, Module, OverlapError};

struct Dummy {
    id: &'static str,
    kinds: &'static [&'static str],
    retried: &'static [&'static str],
}

#[async_trait]
impl Module for Dummy {
    fn id(&self) -> &'static str {
        self.id
    }

    fn register(&self, _b: &mut RegistryBuilder) -> Result<(), OverlapError> {
        Ok(())
    }

    fn task_kinds(&self) -> &'static [&'static str] {
        self.kinds
    }

    fn retried_kinds(&self) -> &'static [&'static str] {
        self.retried
    }
}

#[test]
fn duplicate_task_kinds_fail_finish() {
    let mut list = ModuleList::default();
    list.add(Dummy { id: "a", kinds: &["dup"], retried: &[] });
    list.add(Dummy { id: "b", kinds: &["dup"], retried: &[] });

    assert!(matches!(list.finish(), Err(BotError::DuplicateTaskKind("dup"))));
}

#[test]
fn module_list_rejects_platform_task_kinds() {
    let mut list = ModuleList::default();
    list.add(Dummy { id: "a", kinds: &["platform.post"], retried: &[] });

    assert!(matches!(
        list.finish(),
        Err(BotError::DuplicateTaskKind("platform.post"))
    ));
}

#[test]
fn distinct_task_kinds_are_accepted() {
    let mut list = ModuleList::default();
    list.add(Dummy { id: "a", kinds: &["one"], retried: &[] });
    list.add(Dummy { id: "b", kinds: &["two"], retried: &[] });

    let Ok(assembly) = list.finish() else {
        panic!("distinct kinds must assemble");
    };
    let kinds = assembly
        .modules
        .iter()
        .flat_map(|module| module.task_kinds())
        .copied()
        .collect::<Vec<_>>();

    assert_eq!(kinds, ["one", "two"]);
}

#[test]
fn only_listed_kinds_are_retried() {
    let modules = ModuleSet::new(vec![
        Box::new(Dummy { id: "a", kinds: &["again", "once"], retried: &["again"] }),
        Box::new(Dummy { id: "b", kinds: &["other"], retried: &[] }),
    ])
    .unwrap();

    assert!(modules.retries("again"));
    for kind in ["once", "other", "unknown"] {
        assert!(!modules.retries(kind), "{kind}");
    }
}

#[test]
fn a_module_retries_only_kinds_it_runs() {
    let refused = ModuleSet::new(vec![
        Box::new(Dummy { id: "a", kinds: &["other"], retried: &[] }),
        Box::new(Dummy { id: "b", kinds: &["own"], retried: &["other"] }),
    ]);

    let Err(BotError::Other(message)) = refused else {
        panic!("a kind of another module was accepted");
    };
    assert_eq!(message, "b retries other, which it doesn't run");
}

async fn fails<F>(run: F) -> bool
where
    F: Future<Output = Option<Result<(), HandlerError>>> + Send + 'static,
{
    let task = Task {
        id: 1,
        application_id: 1,
        kind: "again".to_owned(),
        key: "key".to_owned(),
        run_at: Timestamp::UNIX_EPOCH,
        payload: Value::Null,
        claimed_at: Timestamp::UNIX_EPOCH,
        attempts: 1,
    };
    let limit = Duration::from_millis(20);
    failed(&task, tokio::spawn(tokio::time::timeout(limit, run)).await)
}

#[tokio::test]
async fn errors_timeouts_and_panics_are_failures() {
    let error = || HandlerError::Database(sqlx::Error::PoolTimedOut);

    assert!(fails(async move { Some(Err(error())) }).await);
    assert!(fails(std::future::pending()).await);
    assert!(fails(async { panic!("task panics") }).await);

    assert!(!fails(async { Some(Ok(())) }).await);
    assert!(!fails(async { None }).await, "no module runs the kind");
}
