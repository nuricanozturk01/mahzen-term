//! Blocking work, off the UI thread.
//!
//! iced polls the future of every `Task::perform` on the UI thread, so a blocking call inside
//! `Task::perform(async { ... })` (a sleep, `kubectl`, a file scan) freezes the window until it returns; with a ten
//! second widget timer that was the "is not responding" dialog. Everything that can block goes through [`run`],
//! [`task`] or [`sleep`] here: the work runs on its own short-lived thread and the future only waits for the answer,
//! which a one-shot channel wakes.

use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use iced::futures::channel::oneshot;
use iced::Task;

/// Run `work` on a thread of its own and wait for its result without blocking the poller.
///
/// If no thread can be started the work runs in place: slow, but never lost.
pub fn run<T, F>(work: F) -> impl Future<Output = T> + Send
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
{
    let slot = Arc::new(Mutex::new(Some(work)));
    let (tx, rx) = oneshot::channel();
    let worker = Arc::clone(&slot);
    let started = std::thread::Builder::new()
        .name("mahzenterm-job".into())
        .spawn(move || {
            let job = worker.lock().ok().and_then(|mut g| g.take());
            if let Some(job) = job {
                // The receiver is gone when the task was dropped: nobody wants the answer.
                let _ = tx.send(job());
            }
        });
    // The job runs here only when the thread could not start (`started` is an error: nothing took it from the slot).
    let inline: Option<T> = match started {
        Ok(_) => None,
        Err(e) => {
            tracing::warn!("cannot start a worker thread ({e}); running the job on the UI thread");
            let job = slot.lock().ok().and_then(|mut g| g.take());
            job.map(|j| j())
        }
    };
    async move {
        if let Some(v) = inline {
            return v;
        }
        match rx.await {
            Ok(v) => v,
            Err(_) => {
                // The job panicked (release builds abort instead). Say so and leave the request unanswered
                // rather than inventing a result.
                tracing::error!("a background job ended without an answer");
                std::future::pending().await
            }
        }
    }
}

/// A task that runs `work` off the UI thread and turns its result into a message.
pub fn task<T, M, F, G>(work: F, to_message: G) -> Task<M>
where
    T: Send + 'static,
    M: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
    G: Fn(T) -> M + Send + 'static,
{
    Task::perform(run(work), to_message)
}

/// Wait for `pause` without holding the UI thread.
pub fn sleep(pause: Duration) -> impl Future<Output = ()> + Send {
    run(move || std::thread::sleep(pause))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::pin::pin;
    use std::task::{Context, Poll, Waker};
    use std::time::Instant;

    #[test]
    fn a_blocking_job_never_blocks_the_poller() {
        let started = Instant::now();
        let mut fut = pin!(run(|| {
            std::thread::sleep(Duration::from_millis(300));
            std::thread::current().name().map(str::to_owned)
        }));
        let mut cx = Context::from_waker(Waker::noop());
        // The first poll (what iced does on the UI thread) returns at once.
        assert!(fut.as_mut().poll(&mut cx).is_pending());
        assert!(
            started.elapsed() < Duration::from_millis(150),
            "polling waited for the job: {:?}",
            started.elapsed()
        );
        let end = Instant::now() + Duration::from_secs(10);
        let name = loop {
            if let Poll::Ready(v) = fut.as_mut().poll(&mut cx) {
                break v;
            }
            assert!(Instant::now() < end, "the job never finished");
            std::thread::sleep(Duration::from_millis(10));
        };
        assert_eq!(
            name.as_deref(),
            Some("mahzenterm-job"),
            "ran on its own thread"
        );
    }

    /// The freeze came back every time someone wrote `Task::perform(async move { blocking() })`: it looks right and
    /// blocks the window. Blocking work goes through this module, so the plain forms are not allowed elsewhere.
    #[test]
    fn nothing_blocks_inside_a_plain_async_task() {
        fn visit(dir: &std::path::Path, hits: &mut Vec<String>) {
            for e in std::fs::read_dir(dir).unwrap().flatten() {
                let path = e.path();
                if path.is_dir() {
                    visit(&path, hits);
                } else if path.extension().is_some_and(|x| x == "rs")
                    && !path.ends_with("offload.rs")
                {
                    let text = std::fs::read_to_string(&path).unwrap();
                    for (i, line) in text.lines().enumerate() {
                        let flat = line.replace(' ', "");
                        if flat.contains("Task::perform(async")
                            || flat.contains("Task::future(")
                            || flat.contains("async{std::thread::sleep")
                            || flat.contains("Task::perform(\n")
                                && text
                                    .lines()
                                    .nth(i + 1)
                                    .is_some_and(|n| n.trim_start().starts_with("async"))
                        {
                            hits.push(format!("{}:{}", path.display(), i + 1));
                        }
                    }
                }
            }
        }
        let mut hits = Vec::new();
        visit(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
            &mut hits,
        );
        assert!(
            hits.is_empty(),
            "use crate::offload::{{task, run, sleep}} for work that can block: {hits:?}"
        );
    }

    #[test]
    fn sleep_waits_off_thread_and_a_dropped_task_is_harmless() {
        let started = Instant::now();
        let mut s = pin!(sleep(Duration::from_millis(200)));
        let mut cx = Context::from_waker(Waker::noop());
        assert!(s.as_mut().poll(&mut cx).is_pending());
        assert!(started.elapsed() < Duration::from_millis(100));
        // Dropping the future before the job ends must not panic the worker.
        let dropped = run(|| {
            std::thread::sleep(Duration::from_millis(50));
        });
        drop(dropped);
        std::thread::sleep(Duration::from_millis(150));
    }
}
