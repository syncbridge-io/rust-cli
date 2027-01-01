use std::time::Duration;

/// A time waited or allowed. The tests' builds take it shorter: they set how
/// many times. A released program reads no such thing.
pub fn paced(time: Duration) -> Duration {
    #[cfg(debug_assertions)]
    if let Some(faster) = std::env::var("SB_TEST_FASTER")
        .ok()
        .and_then(|v| v.parse::<u32>().ok())
        .filter(|v| *v > 0)
    {
        return time / faster;
    }
    time
}

pub fn sleep(time: Duration) {
    let _busy = crate::busy::begin();
    std::thread::sleep(paced(time));
}
