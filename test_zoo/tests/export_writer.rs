use std::{
    fs,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use test_zoo::{
    bootstrap::root::ClaimedRoot,
    export::{
        Token,
        plan::Shot,
        writer::{Control, Observers, Pixels, Writer},
    },
};

fn fixture() -> PathBuf {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let sequence = NEXT.fetch_add(1, Ordering::Relaxed);
    let base = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .join("target/headless-l4-shots-c2/cpu");
    fs::create_dir_all(&base).unwrap();
    let parent = base.join(format!(
        "writer-{}-{}-{sequence}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&parent).unwrap();
    parent.join("export")
}
fn token() -> Token {
    Token {
        run: "cpu-writer-not-gpu".into(),
        world: "cpu-owner".into(),
        generation: 1,
        shot: Shot::at(20).unwrap(),
        capture_entity: "capture-1".into(),
        target_asset: "image".into(),
        target_gpu: "cpu-fixture-not-gpu".into(),
        target_descriptor: serde_json::json!({"width":1440,"height":900}),
        scene: serde_json::json!({}),
        cameras: serde_json::json!({}),
        prepared_assets: serde_json::json!({}),
        origin_microseconds: 0,
        deadline_seconds: 30,
    }
}
fn pixels() -> Pixels {
    let mut rgba = vec![0; 5888 * 900];
    for row in rgba.as_chunks_mut::<5888>().0 {
        for p in row[..5760].as_chunks_mut::<4>().0 {
            p.copy_from_slice(&[12, 34, 56, 255]);
        }
    }
    rgba[..4].copy_from_slice(&[201, 42, 17, 255]);
    rgba[899 * 5888 + 1439 * 4..899 * 5888 + 1440 * 4].copy_from_slice(&[9, 111, 222, 255]);
    Pixels {
        width: 1440,
        height: 900,
        padded_row_bytes: 5888,
        rgba,
    }
}
#[test]
fn rgb8_png_keeps_rows_strips_padding_and_thread_join_includes_actual_tls_tail() {
    let root = fixture();
    let token = token();
    let control = Control::default();
    control.activate(&token).unwrap();
    let (entered_tx, entered) = mpsc::channel();
    let (release, release_rx) = mpsc::channel();
    let release_rx = Arc::new(Mutex::new(release_rx));
    let hook = Arc::new(move || {
        entered_tx.send(()).unwrap();
        release_rx
            .lock()
            .unwrap()
            .recv_timeout(Duration::from_secs(5))
            .expect("test releases actual TLS tail");
    });
    let mut writer = Writer::start(
        ClaimedRoot::claim(&root).unwrap(),
        control,
        Observers {
            tls_tail: Some(hook),
            ..Default::default()
        },
    )
    .unwrap();
    writer
        .submit(token.clone(), Instant::now(), pixels())
        .unwrap();
    assert!(
        writer
            .submit(token.clone(), Instant::now(), pixels())
            .is_err(),
        "second outstanding writer job accepted"
    );
    let returned = Arc::new(AtomicBool::new(false));
    let done = returned.clone();
    let joiner = std::thread::spawn(move || {
        let result = writer.finish();
        done.store(true, Ordering::SeqCst);
        result
    });
    entered.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(
        !returned.load(Ordering::SeqCst),
        "finish returned before actual TLS destructor"
    );
    release.send(()).unwrap();
    let (publication, receipts) = joiner.join().unwrap().unwrap();
    assert_eq!(receipts.len(), 1);
    let ack = receipts[0].result.as_ref().unwrap();
    assert_eq!(receipts[0].token, token);
    let bytes = fs::read(root.join(&ack.filename)).unwrap();
    let decoded = image::load_from_memory(&bytes).unwrap();
    assert_eq!(decoded.color(), image::ColorType::Rgb8);
    let rgb = decoded.into_rgb8();
    assert_eq!(rgb.dimensions(), (1440, 900));
    assert_eq!(rgb.get_pixel(0, 0).0, [201, 42, 17]);
    assert_eq!(rgb.get_pixel(1439, 899).0, [9, 111, 222]);
    assert_eq!(rgb.get_pixel(33, 33).0, [12, 34, 56]);
    assert_eq!(ack.bytes, bytes.len());
    publication.verify().unwrap();
    assert_eq!(fs::read_dir(root.join("tmp")).unwrap().count(), 0);
}
#[test]
fn malformed_actual_encoder_input_is_failure_without_final_or_stage() {
    let root = fixture();
    let token = token();
    let control = Control::default();
    control.activate(&token).unwrap();
    let mut writer = Writer::start(
        ClaimedRoot::claim(&root).unwrap(),
        control.clone(),
        Observers::default(),
    )
    .unwrap();
    let mut malformed = pixels();
    malformed.rgba.pop();
    writer.submit(token, Instant::now(), malformed).unwrap();
    let (publication, receipts) = writer.finish().unwrap();
    assert_eq!(
        receipts[0].result.as_ref().unwrap_err().code,
        "zoo_encode_failed"
    );
    assert_eq!(control.failure().unwrap().code, "zoo_encode_failed");
    assert!(publication.files().is_empty());
    publication.verify().unwrap();
}
