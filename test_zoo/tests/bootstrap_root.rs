use std::{
    path::PathBuf,
    sync::{
        Arc, Barrier,
        atomic::{AtomicUsize, Ordering},
    },
};
use test_zoo::bootstrap::root::ClaimedRoot;
static NEXT: AtomicUsize = AtomicUsize::new(0);
struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        let base = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .join("target/headless-l4-shots-c2/cpu");
        std::fs::create_dir_all(&base).unwrap();
        let path = base.join(format!(
            "{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).unwrap();
    }
}
#[test]
fn rejects_existing_non_normal_symlinked_and_racing_claims_without_touching_sentinels() {
    let f = Fixture::new();
    let file = f.0.join("file");
    std::fs::write(&file, b"untouched").unwrap();
    let dir = f.0.join("existing");
    std::fs::create_dir(&dir).unwrap();
    let link = f.0.join("link");
    std::os::unix::fs::symlink(&dir, &link).unwrap();
    let dangling = f.0.join("dangling");
    std::os::unix::fs::symlink(f.0.join("absent"), &dangling).unwrap();
    for path in [
        file.clone(),
        dir.clone(),
        link.clone(),
        dangling,
        link.join("child"),
        f.0.join("./dot"),
        f.0.join("../parent"),
        PathBuf::from("relative"),
        PathBuf::from(""),
    ] {
        assert_eq!(
            ClaimedRoot::claim(&path).err().unwrap().code,
            "zoo_invalid_root",
            "{path:?}"
        );
    }
    assert_eq!(std::fs::read(&file).unwrap(), b"untouched");
    let gate = Arc::new(Barrier::new(8));
    let claim = f.0.join("race");
    let workers = (0..8)
        .map(|_| {
            let gate = gate.clone();
            let claim = claim.clone();
            std::thread::spawn(move || {
                gate.wait();
                ClaimedRoot::claim(&claim)
            })
        })
        .collect::<Vec<_>>();
    let winners = workers
        .into_iter()
        .map(|w| w.join().unwrap())
        .filter(Result::is_ok)
        .count();
    assert_eq!(winners, 1);
    let root = ClaimedRoot::claim(&f.0.join("tmp-swap")).unwrap();
    std::fs::remove_dir(root.path().join("tmp")).unwrap();
    std::os::unix::fs::symlink(&dir, root.path().join("tmp")).unwrap();
    assert!(root.probe_tmp().is_err());
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
    let parent = f.0.join("parent");
    std::fs::create_dir(&parent).unwrap();
    let owned = ClaimedRoot::claim(&parent.join("fresh")).unwrap();
    std::fs::rename(&parent, f.0.join("moved-parent")).unwrap();
    std::os::unix::fs::symlink(&dir, &parent).unwrap();
    assert!(owned.probe_tmp().is_err());
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
}

#[test]
fn fresh_root_claim_is_exclusive_and_tmp_stays_owned_after_path_replacement() {
    let f = Fixture::new();
    let path = f.0.join("fresh");
    let root = ClaimedRoot::claim(&path).unwrap();
    root.probe_tmp().unwrap();
    assert!(path.join("tmp").is_dir());
    assert_eq!(std::fs::read_dir(&path).unwrap().count(), 1);
    assert_eq!(
        ClaimedRoot::claim(&path).err().unwrap().code,
        "zoo_invalid_root"
    );
    let outside = f.0.join("outside");
    std::fs::create_dir(&outside).unwrap();
    std::fs::write(outside.join("sentinel"), b"untouched").unwrap();
    std::fs::rename(&path, f.0.join("original")).unwrap();
    std::os::unix::fs::symlink(&outside, &path).unwrap();
    assert!(root.probe_tmp().is_err());
    assert_eq!(
        std::fs::read(outside.join("sentinel")).unwrap(),
        b"untouched"
    );
    assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 1);
}
