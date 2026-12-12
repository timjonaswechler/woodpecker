use test_zoo::bootstrap::{Mode, Options};
fn parse(args: &[&str]) -> Result<Options, test_zoo::bootstrap::Failure> {
    Options::parse(&args.iter().map(|s| s.to_string()).collect::<Vec<_>>())
}
#[test]
fn selectors_preserve_native_choices_and_reject_conflicting_or_missing_values() {
    assert_eq!(parse(&[]).unwrap().mode, Mode::NativeViewer);
    assert_eq!(
        parse(&["--zoo-native-viewer"]).unwrap().mode,
        Mode::NativeViewer
    );
    let selected = parse(&["--zoo-headless-export", "/owned/fresh"]).unwrap();
    assert_eq!(selected.mode, Mode::HeadlessExport);
    assert_eq!(selected.adapter, "Apple M1 Pro");
    assert_eq!(selected.device_type, "integrated_gpu");
    assert_eq!(
        parse(&["--zoo-capture", "/owned/fresh"]).unwrap().mode,
        Mode::NativeExport
    );
    for args in [
        vec!["--zoo-headless-export"],
        vec!["--zoo-capture", "--zoo-native-viewer"],
        vec!["--zoo-capture", "/a", "--zoo-headless-export", "/b"],
        vec!["--zoo-native-viewer", "--zoo-native-viewer"],
        vec!["--unknown"],
        vec!["--zoo-adapter", "Apple M1 Pro"],
        vec!["--zoo-headless-export", "/a", "--zoo-device-type", "cpu"],
    ] {
        assert_eq!(
            parse(&args).unwrap_err().code,
            "zoo_invalid_arguments",
            "{args:?}"
        );
    }
}
