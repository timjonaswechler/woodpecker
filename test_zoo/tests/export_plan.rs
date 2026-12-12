use test_zoo::export::plan::Shot;

#[test]
fn canonical_outputs_preserve_original_recipes_without_native_detail_viewports() {
    let shots = (0..67).map(|i| Shot::at(i).unwrap()).collect::<Vec<_>>();
    let names = shots
        .iter()
        .map(|s| s.filename.as_str())
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(names.len(), 67);
    assert_eq!(shots[0].filename, "01-board-front.png");
    assert_eq!(shots[20].filename, "05-scanner-front.png");
    assert_eq!(shots[23].filename, "05-scanner-used.png");
    assert_eq!(shots[64].filename, "13-cell-archive-locked.png");
    assert_eq!(shots[65].filename, "overview-ready.png");
    assert_eq!(shots[66].filename, "overview-used.png");
    assert_eq!(shots[0].state, "ready");
    assert_eq!(shots[23].state, "used");
    assert_eq!(shots[24].state, "locked");
    assert_eq!(shots[1].yaw.to_bits(), 3.69_f32.to_bits());
    assert_eq!(shots[2].yaw.to_bits(), 1.57_f32.to_bits());
    assert_eq!(shots[65].pitch.to_bits(), 0.82_f32.to_bits());
    assert!(Shot::at(67).is_err());
    let mut forged = shots[0].clone();
    forged.filename = "../foreign.png".into();
    assert!(forged.validate().is_err());
    forged = shots[0].clone();
    forged.state = "used".into();
    assert!(forged.validate().is_err());
}
