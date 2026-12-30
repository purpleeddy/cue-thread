//! A slow Whisper decode and translation can each saturate a small Linux
//! CPU quota. Share a turn between the two live workers for that session.
use super::{Cancellation, check_cancellation};
use std::sync::{Condvar, Mutex};
use std::time::Duration;

#[derive(Default)]
pub(super) struct Turns {
    state: Mutex<State>,
    ready: Condvar,
}

#[derive(Default)]
struct State {
    checked: Option<u64>,
    limited: bool,
    busy: bool,
}

pub(super) struct Turn<'a>(&'a Turns);

impl Turns {
    pub(super) fn check(&self, session: &Cancellation, limited: impl FnOnce() -> bool) {
        if session.cancelled() || self.state.lock().unwrap().checked == Some(session.expected) {
            return;
        }
        // A model probe can block. Never hold up the other worker while probing.
        let limited = limited();
        let mut state = self.state.lock().unwrap();
        if !session.cancelled() {
            state.checked = Some(session.expected);
            state.limited = limited;
        }
    }

    pub(super) fn enter(&self, session: Option<&Cancellation>) -> Result<Option<Turn<'_>>, String> {
        let Some(session) = session else {
            return Ok(None);
        };
        let mut state = self.state.lock().unwrap();
        loop {
            check_cancellation(Some(session))?;
            if !state.limited || state.checked != Some(session.expected) {
                return Ok(None);
            }
            if !state.busy {
                state.busy = true;
                return Ok(Some(Turn(self)));
            }
            state = self
                .ready
                .wait_timeout(state, Duration::from_millis(50))
                .unwrap()
                .0;
        }
    }
}

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        self.0.state.lock().unwrap().busy = false;
        self.0.ready.notify_one();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    };

    #[test]
    fn only_a_limited_live_session_shares_turns_and_waits_are_cancellable() {
        let gate = Turns::default();
        let generation = Arc::new(AtomicU64::new(1));
        let mut session = Cancellation {
            generation: generation.clone(),
            expected: 1,
        };
        assert!(gate.enter(Some(&session)).unwrap().is_none());
        gate.check(&session, || true);
        gate.check(&session, || panic!("already checked"));
        let first = gate.enter(Some(&session)).unwrap().unwrap();
        assert!(gate.enter(None).unwrap().is_none());
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::scope(|scope| {
            scope.spawn(|| tx.send(gate.enter(Some(&session)).is_err()).unwrap());
            assert!(rx.recv_timeout(Duration::from_millis(40)).is_err());
            generation.store(2, Ordering::Release);
            let cancelled = rx.recv_timeout(Duration::from_secs(2));
            drop(first);
            assert_eq!(cancelled, Ok(true));
        });
        session.expected = 2;
        assert!(gate.enter(Some(&session)).unwrap().is_none());
        gate.check(&session, || false);
        assert!(gate.enter(Some(&session)).unwrap().is_none());
    }

    #[test]
    fn a_stale_probe_cannot_replace_the_next_sessions_decision() {
        let gate = Turns::default();
        let generation = Arc::new(AtomicU64::new(1));
        let first = Cancellation {
            generation: generation.clone(),
            expected: 1,
        };
        let next = Cancellation {
            generation: generation.clone(),
            expected: 2,
        };
        gate.check(&first, || {
            generation.store(2, Ordering::Release);
            gate.check(&next, || true);
            false
        });
        assert!(gate.enter(Some(&first)).is_err());
        for _ in 0..2 {
            assert!(gate.enter(Some(&next)).unwrap().is_some());
        }
    }
}
