//! One system-monotonic clock shared by the worker and its physical process owner.
use crate::bootstrap::Failure;
use std::{
    sync::atomic::{AtomicU8, Ordering},
    time::Duration,
};
pub static SIGNAL: AtomicU8 = AtomicU8::new(0);
extern "C" fn signal(signal: libc::c_int) {
    SIGNAL.store(signal as u8, Ordering::SeqCst);
}
pub fn signals() -> Result<(), Failure> {
    // Only own-process cooperative signals. The handler performs one atomic store.
    unsafe {
        let mut action: libc::sigaction = std::mem::zeroed();
        action.sa_sigaction = signal as *const () as usize;
        libc::sigemptyset(&mut action.sa_mask);
        if libc::sigaction(libc::SIGINT, &action, std::ptr::null_mut()) != 0
            || libc::sigaction(libc::SIGTERM, &action, std::ptr::null_mut()) != 0
        {
            return Err(Failure::new(
                "zoo_lifecycle_failed",
                std::io::Error::last_os_error(),
            ));
        }
    }
    Ok(())
}
pub fn now() -> u64 {
    let mut ts = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // CLOCK_MONOTONIC has the same epoch in both local processes.
    let ok = unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) };
    assert_eq!(ok, 0, "system monotonic clock unavailable");
    (ts.tv_sec as u64) * 1_000_000_000 + ts.tv_nsec as u64
}
pub fn remaining(deadline: u64) -> Result<Duration, Failure> {
    let n = now();
    if n >= deadline {
        Err(Failure::new(
            "zoo_cleanup_timeout",
            "shared cleanup deadline expired",
        ))
    } else {
        Ok(Duration::from_nanos(deadline - n))
    }
}
pub fn trace(kind: &str, data: serde_json::Value) {
    println!("{}", serde_json::json!({"zoo_control":kind,"data":data}));
}
