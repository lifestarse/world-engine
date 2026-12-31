//! \[NEW\] The same work for many on all cores. Each piece of work depends on its own part alone, so the bits are those of one
//! after the other: what comes out stands in the order of what was asked.
use std::sync::{Mutex, PoisonError};

/// Works out all of `todo`; so few as `alone` for each hand are not worth another thread.
pub(crate) fn side_by_side<J: Send, T: Send>(
    todo: Vec<J>,
    alone: usize,
    work: &(impl Fn(J) -> T + Sync),
) -> Vec<T> {
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
    let hands = cores.min(todo.len() / alone.max(1));
    if hands < 2 {
        return todo.into_iter().map(work).collect();
    }
    let next = Mutex::new(todo.into_iter().enumerate());
    let turn = || {
        let mut done = Vec::new();
        loop {
            let job = next.lock().unwrap_or_else(PoisonError::into_inner).next();
            let Some((i, job)) = job else { return done };
            done.push((i, work(job)));
        }
    };
    let mut all: Vec<(usize, T)> = std::thread::scope(|s| {
        let others: Vec<_> = (1..hands).map(|_| s.spawn(turn)).collect();
        let mut all = turn();
        for o in others {
            match o.join() {
                Ok(done) => all.extend(done),
                Err(e) => std::panic::resume_unwind(e),
            }
        }
        all
    });
    all.sort_by_key(|(i, _)| *i);
    all.into_iter().map(|(_, x)| x).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_comes_out_stands_in_the_order_of_what_was_asked() {
        let slow_first = |i: u64| {
            std::thread::sleep(std::time::Duration::from_millis(20 / (i + 1)));
            i * i
        };
        let alone: Vec<u64> = (0..20).map(|i| i * i).collect();
        assert_eq!(side_by_side((0..20).collect(), 1, &slow_first), alone);
        assert_eq!(side_by_side((0..20).collect(), 20, &slow_first), alone);
        assert!(side_by_side(Vec::<u64>::new(), 1, &slow_first).is_empty());
    }
}
