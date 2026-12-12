use std::time::{Duration, Instant};
use test_zoo::bootstrap::{Budget, CLEANUP_SECONDS, SHOT_SECONDS};
#[test]
fn original_global_update_guard_and_absolute_first_shot_deadline_cannot_reset() {
    assert_eq!(SHOT_SECONDS, 30);
    assert_eq!(CLEANUP_SECONDS, 10);
    let mut budget = Budget::started_at(Instant::now());
    for _ in 0..9999 {
        budget.before_update().unwrap();
    }
    assert_eq!(budget.updates(), 9999);
    assert_eq!(
        budget.before_update().unwrap_err().code,
        "zoo_bootstrap_timeout"
    );
    assert!(budget.check().is_err());
    let expired = Budget::started_at(Instant::now().checked_sub(Duration::from_secs(31)).unwrap());
    assert_eq!(expired.check().unwrap_err().code, "zoo_bootstrap_timeout");
}
