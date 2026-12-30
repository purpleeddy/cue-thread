#[cfg(target_os = "macos")]
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Repetition {
    Stop,
    RetryWithoutText,
}

/// Only count tokens from the current update. A wrong frozen transcript
/// can force a whole phrase to loop until the decoder exhausts its budget.
#[cfg(target_os = "macos")]
pub(crate) fn stop_repetition<T: Eq>(generated: &mut Vec<T>, start: usize) -> Option<Repetition> {
    let (size, count) = repeated_suffix(generated, start)?;
    if size > 10 && start > 0 {
        return Some(Repetition::RetryWithoutText);
    }
    generated.truncate(generated.len() - size * (count - 1));
    Some(Repetition::Stop)
}

pub(crate) fn repeated_suffix<T: Eq>(generated: &[T], start: usize) -> Option<(usize, usize)> {
    let n = generated.len() - start;
    if n < 20 {
        return None;
    }
    for size in 1..=32.min(n / 3) {
        // Two copies of a spoken phrase are common. Require a third
        // full copy while keeping the existing short-loop limits.
        let count = if size > 10 && start == 0 {
            // A fresh decode can cover the entire recording, including
            // a deliberately repeated phrase and a different ending.
            4
        } else {
            (20 / size).max(3)
        };
        if n < count * size {
            continue;
        }
        let last = &generated[generated.len() - size..];
        if generated[start..]
            .rchunks_exact(size)
            .take(count)
            .all(|s| s == last)
        {
            return Some((size, count));
        }
    }
    None
}
