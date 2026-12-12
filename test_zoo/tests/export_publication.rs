use std::{
    fs,
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};
use test_zoo::bootstrap::{
    Failure,
    root::{ClaimedRoot, publication::Publication},
};

fn fixture(label: &str) -> PathBuf {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .join("target/headless-l4-shots-c2/cpu");
    fs::create_dir_all(&path).unwrap();
    let parent = path.join(format!(
        "{label}-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&parent).unwrap();
    parent
}
#[test]
fn complete_bytes_are_no_clobber_committed_and_acknowledged() {
    let parent = fixture("publish");
    let root = parent.join("export");
    let mut publisher = Publication::new(ClaimedRoot::claim(&root).unwrap()).unwrap();
    let ack = publisher
        .publish(
            "01-board-front.png",
            b"complete owned bytes",
            || Ok(()),
            |_| Ok(()),
        )
        .unwrap();
    assert_eq!(ack.bytes, 20);
    assert_eq!(
        fs::read(root.join(&ack.filename)).unwrap(),
        b"complete owned bytes"
    );
    assert_eq!(ack.sha256.len(), 64);
    assert_eq!(fs::read_dir(root.join("tmp")).unwrap().count(), 0);
    assert!(
        publisher
            .publish("../foreign.png", b"x", || Ok(()), |_| Ok(()))
            .is_err()
    );
    assert!(
        publisher
            .publish("/foreign.png", b"x", || Ok(()), |_| Ok(()))
            .is_err()
    );
    assert!(
        publisher
            .publish("01-board-front.png", b"overwrite", || Ok(()), |_| Ok(()))
            .is_err()
    );
    assert_eq!(
        fs::read(root.join(&ack.filename)).unwrap(),
        b"complete owned bytes"
    );
    publisher.verify().unwrap();
}
#[test]
fn injected_destination_survives_and_owned_stage_is_removed() {
    let parent = fixture("no-clobber");
    let root = parent.join("export");
    let mut publisher = Publication::new(ClaimedRoot::claim(&root).unwrap()).unwrap();
    let result = publisher.publish(
        "01-board-front.png",
        b"candidate",
        || Ok(()),
        |_| {
            fs::write(root.join("01-board-front.png"), b"foreign sentinel").unwrap();
            Ok(())
        },
    );
    assert!(result.is_err());
    assert_eq!(
        fs::read(root.join("01-board-front.png")).unwrap(),
        b"foreign sentinel"
    );
    assert_eq!(
        fs::read_dir(root.join("tmp")).unwrap().count(),
        0,
        "owned stage leaked after no-clobber failure"
    );
    assert!(publisher.files().is_empty());
}
#[test]
fn terminal_before_commit_never_publishes() {
    let parent = fixture("terminal");
    let root = parent.join("export");
    let mut publisher = Publication::new(ClaimedRoot::claim(&root).unwrap()).unwrap();
    let stopped = std::cell::Cell::new(false);
    let result = publisher.publish(
        "01-board-front.png",
        b"candidate",
        || {
            if stopped.get() {
                Err(Failure::new("zoo_cancelled", "terminal before commit"))
            } else {
                Ok(())
            }
        },
        |_| {
            stopped.set(true);
            Ok(())
        },
    );
    assert_eq!(result.unwrap_err().code, "zoo_cancelled");
    assert!(!root.join("01-board-front.png").exists());
    assert_eq!(fs::read_dir(root.join("tmp")).unwrap().count(), 0);
    publisher.verify().unwrap();
}
