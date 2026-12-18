//! Owns submitted task lifetimes independently of mounted frontend views.
// SPDX-License-Identifier: AGPL-3.0-only
use std::{collections::HashMap, future::Future, sync::{Mutex, OnceLock}};
use tokio::task::AbortHandle;

struct RunningTask {
    generation: uuid::Uuid,
    abort: AbortHandle,
}

static TASKS: OnceLock<Mutex<HashMap<String, RunningTask>>> = OnceLock::new();

fn tasks() -> &'static Mutex<HashMap<String, RunningTask>> {
    TASKS.get_or_init(|| Mutex::new(HashMap::new()))
}

struct Registration {
    id: String,
    generation: uuid::Uuid,
}

impl Drop for Registration {
    fn drop(&mut self) {
        if let Ok(mut tasks) = tasks().lock() {
            if tasks.get(&self.id).is_some_and(|task| task.generation == self.generation) {
                tasks.remove(&self.id);
            }
        }
    }
}

pub fn spawn(id: String, future: impl Future<Output = ()> + Send + 'static) -> Result<(), String> {
    let mut tasks = tasks().lock().map_err(|_| "Task registry lock failed")?;
    if tasks.contains_key(&id) {
        return Err("This task ID is already running".into());
    }
    if tasks.len() >= 32 {
        return Err("The active task limit has been reached".into());
    }
    let generation = uuid::Uuid::new_v4();
    let registration = Registration { id: id.clone(), generation };
    let (start, ready) = tokio::sync::oneshot::channel();
    let handle = tokio::spawn(async move {
        let _registration = registration;
        if ready.await.is_ok() { future.await; }
    });
    tasks.insert(id, RunningTask { generation, abort: handle.abort_handle() });
    drop(tasks);
    let _ = start.send(());
    Ok(())
}

pub fn cancel(id: &str) -> Result<(), String> {
    let task = tasks().lock().map_err(|_| "Task registry lock failed")?
        .remove(id).ok_or("This task is no longer running")?;
    task.abort.abort();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, atomic::{AtomicBool, Ordering}};

    struct Dropped(Arc<AtomicBool>);
    impl Drop for Dropped {
        fn drop(&mut self) { self.0.store(true, Ordering::SeqCst); }
    }

    #[tokio::test]
    async fn cancellation_drops_the_owned_future_and_releases_its_id() {
        let id = uuid::Uuid::new_v4().to_string();
        let dropped = Arc::new(AtomicBool::new(false));
        let guard = Dropped(dropped.clone());
        let (started, waiting) = tokio::sync::oneshot::channel();
        spawn(id.clone(), async move {
            let _guard = guard;
            let _ = started.send(());
            std::future::pending::<()>().await;
        }).unwrap();
        waiting.await.unwrap();
        cancel(&id).unwrap();
        for _ in 0..10 { tokio::task::yield_now().await; }
        assert!(dropped.load(Ordering::SeqCst));
        assert!(spawn(id.clone(), async {}).is_ok());
    }
}
