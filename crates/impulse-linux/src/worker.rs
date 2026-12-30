//! Work that takes a moment, away from the window.

use std::sync::mpsc::{self, Sender};

/// Runs `work` on its own thread for whatever is sent, skipping anything
/// already outdated: while a slider is dragged only the latest value matters.
/// Ends when the sender is dropped or `done` returns false.
pub fn latest<T: Send + 'static, R>(
    mut work: impl FnMut(T) -> R + Send + 'static,
    done: impl Fn(R) -> bool + Send + 'static,
) -> Sender<T> {
    let (tx, rx) = mpsc::channel::<T>();
    std::thread::spawn(move || {
        while let Ok(mut item) = rx.recv() {
            while let Ok(newer) = rx.try_recv() {
                item = newer;
            }
            if !done(work(item)) {
                break;
            }
        }
    });
    tx
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skips_outdated_work_but_never_the_last() {
        let (started, wait_started) = mpsc::channel();
        let (go, wait_go) = mpsc::channel::<()>();
        let (result, results) = mpsc::channel();
        let queue = latest(
            move |n: u32| {
                started.send(()).unwrap();
                wait_go.recv().unwrap();
                n
            },
            move |n| result.send(n).is_ok(),
        );
        queue.send(1).unwrap();
        wait_started.recv().unwrap();
        for n in 2..=5 {
            queue.send(n).unwrap();
        }
        go.send(()).unwrap();
        go.send(()).unwrap();
        drop(queue);
        assert_eq!(results.iter().collect::<Vec<_>>(), [1, 5]);
    }
}
