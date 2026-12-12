use std::time::{Duration, Instant};
use test_zoo::export::{Deadline, Intake, Token, Updates, plan::Shot};

fn token() -> Token {
    Token {
        run: "run-a".into(),
        world: "world-a".into(),
        generation: 1,
        shot: Shot::at(20).unwrap(),
        capture_entity: "entity-1-generation-1".into(),
        target_asset: "image-1".into(),
        target_gpu: "gpu-texture-1".into(),
        target_descriptor: serde_json::json!({"width":1440,"height":900,"scale":1}),
        scene: serde_json::json!({"state":"ready","version":1}),
        cameras: serde_json::json!({"order":[3,4],"viewport":[0,0,1440,900]}),
        prepared_assets: serde_json::json!({"material_version":1}),
        origin_microseconds: 0,
        deadline_seconds: 30,
    }
}

#[test]
fn readback_is_not_publication_and_every_identity_field_is_checked() {
    let now = Instant::now();
    let expected = token();
    let mut intake = Intake::new(expected.clone(), now).unwrap();
    let mut changed = Vec::new();
    let mut t = expected.clone();
    t.run = "foreign".into();
    changed.push(t);
    let mut t = expected.clone();
    t.world = "foreign".into();
    changed.push(t);
    let mut t = expected.clone();
    t.generation = 0;
    changed.push(t);
    let mut t = expected.clone();
    t.capture_entity = "entity-1-generation-2".into();
    changed.push(t);
    let mut t = expected.clone();
    t.target_gpu = "same-handle-new-allocation".into();
    changed.push(t);
    let mut t = expected.clone();
    t.target_asset = "foreign-image".into();
    changed.push(t);
    let mut t = expected.clone();
    t.scene["state"] = "used".into();
    changed.push(t);
    let mut t = expected.clone();
    t.cameras["viewport"] = serde_json::json!([1, 0, 1439, 900]);
    changed.push(t);
    let mut t = expected.clone();
    t.prepared_assets["material_version"] = 0.into();
    changed.push(t);
    let mut t = expected.clone();
    t.origin_microseconds = 1;
    changed.push(t);
    for t in changed {
        assert_eq!(
            intake.readback(&t, now).unwrap_err().code,
            "zoo_capture_correlation"
        );
    }
    assert!(!intake.is_published());
    assert!(intake.published(&expected, now).is_err());
    intake.readback(&expected, now).unwrap();
    assert!(!intake.is_published());
    assert!(intake.readback(&expected, now).is_err());
    intake.published(&expected, now).unwrap();
    assert!(intake.is_published());
    assert!(intake.published(&expected, now).is_err());
    intake.terminate();
    assert!(intake.readback(&expected, now).is_err());
}

#[test]
fn absolute_deadline_rejects_late_delivery_and_updates_never_reset() {
    let now = Instant::now();
    let deadline = Deadline::at(now);
    deadline.check(now + Duration::from_secs(29)).unwrap();
    assert_eq!(
        deadline
            .check(now + Duration::from_secs(30))
            .unwrap_err()
            .code,
        "zoo_capture_timeout"
    );
    let expected = token();
    let mut intake = Intake::new(expected.clone(), now).unwrap();
    intake
        .readback(&expected, now + Duration::from_secs(29))
        .unwrap();
    assert!(
        intake
            .published(&expected, now + Duration::from_secs(30))
            .is_err()
    );
    assert!(!intake.is_published());
    let mut updates = Updates::default();
    for _ in 0..9999 {
        updates.before_update().unwrap();
    }
    assert_eq!(updates.count(), 9999);
    assert!(updates.before_update().is_err());
}
