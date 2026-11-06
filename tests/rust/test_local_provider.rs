use crate::support;
use std::{
    fs,
    sync::{Arc, Barrier},
};
use woodpecker::report::{
    self, Failure, Report,
    provider::{Outcome, Reference, local},
};

pub(super) const SHARED_ORIGINAL: fn() = local_provider_contract;

#[test]
fn local_provider_contract() {
    if !support::sdk_isolated(concat!(
        module_path!(),
        "::",
        stringify!(local_provider_contract)
    )) {
        return;
    }
    support::rendered();
    let path = support::artifacts("rust-local-provider");
    let config = support::sdk_config("rust::local_provider", support::config(&path));
    let root = config.artifact_dir.clone();
    for output in [
        "",
        "/absolute",
        "../escape",
        "reports/./nested",
        "reports/../escape",
    ] {
        let mut invalid = config.clone();
        invalid.report.output = output.into();
        assert_eq!(invalid.validate().unwrap_err().code(), "invalid_config");
    }
    let mut session = support::sdk_start("rust::local_provider", config);
    let report = Report::create(
        Failure::panic(Some("local provider acceptance".into()), None, None),
        &session,
    );
    session.shutdown().unwrap();
    support::ended(&mut session);
    let barrier = Arc::new(Barrier::new(6));
    let outcomes = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..6)
            .map(|_| {
                let barrier = barrier.clone();
                let session = &session;
                let report = &report;
                scope.spawn(move || {
                    barrier.wait();
                    report::submit(report, session).unwrap()
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|h| h.join().unwrap())
            .collect::<Vec<_>>()
    });
    assert_eq!(
        outcomes
            .iter()
            .filter(|v| matches!(v, Outcome::Created { .. }))
            .count(),
        1
    );
    assert_eq!(
        outcomes
            .iter()
            .filter(|v| matches!(v, Outcome::Existing { .. }))
            .count(),
        5
    );
    let relative = support::file(outcomes[0].clone());
    assert_eq!(
        relative,
        std::path::PathBuf::from("reports").join(format!(
            "{}.md",
            report.signature().as_str().replace(':', "-")
        ))
    );
    assert!(!relative.is_absolute());
    assert!(
        relative
            .components()
            .all(|p| matches!(p, std::path::Component::Normal(_)))
    );
    assert_eq!(
        fs::read_to_string(root.join(&relative)).unwrap(),
        report.to_markdown()
    );
    let marker = format!(
        "<!-- bug_hunter-signature: {} -->",
        report.signature().as_str()
    );
    let annotated = format!("{marker}\nOwned annotation, preserved verbatim.\n");
    fs::write(root.join(&relative), &annotated).unwrap();
    assert!(matches!(
        report::submit(&report, &session).unwrap(),
        Outcome::Existing { .. }
    ));
    assert_eq!(fs::read_to_string(root.join(&relative)).unwrap(), annotated);
    for content in [
        "foreign content".to_string(),
        format!("```text\n{marker}\n```\n"),
        format!("{marker}\n{marker}\n"),
        format!("{marker} suffix\n"),
    ] {
        fs::write(root.join(&relative), &content).unwrap();
        assert!(matches!(
            report::submit(&report, &session),
            Err(report::Error::Local(local::Error::Conflict { .. }))
        ));
        assert_eq!(fs::read_to_string(root.join(&relative)).unwrap(), content);
    }
    let outside = path.join("outside");
    fs::create_dir(&outside).unwrap();
    fs::rename(root.join("reports"), root.join("archived-reports")).unwrap();
    std::os::unix::fs::symlink(&outside, root.join("reports")).unwrap();
    assert!(matches!(
        report::submit(&report, &session),
        Err(report::Error::Local(local::Error::InvalidPath { .. }))
    ));
    assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);
    fs::remove_file(root.join("reports")).unwrap();
    fs::create_dir(root.join("reports")).unwrap();
    let sentinel = outside.join("sentinel");
    fs::write(&sentinel, b"owned sentinel").unwrap();
    std::os::unix::fs::symlink(&sentinel, root.join(&relative)).unwrap();
    assert!(matches!(
        report::submit(&report, &session),
        Err(report::Error::Local(local::Error::InvalidPath { .. }))
    ));
    assert_eq!(fs::read(&sentinel).unwrap(), b"owned sentinel");
    assert!(matches!(
        outcomes[0],
        Outcome::Created {
            reference: Reference::File(_)
        } | Outcome::Existing {
            reference: Reference::File(_)
        }
    ));
    let outcome_bytes = serde_json::to_vec_pretty(&outcomes).unwrap();
    fs::write(path.join("outcomes.json"), &outcome_bytes).unwrap();
    support::sdk_finish("rust::local_provider", session, &path, vec![]);
    // These are final owner assertions, after the genuine SDK Drop/Join in
    // both single and grouped execution, not just after the submitter threads.
    let names = |directory: &std::path::Path| {
        let mut names: Vec<_> = fs::read_dir(directory)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        names.sort();
        names
    };
    let file_name = relative.file_name().unwrap();
    for directory in ["reports", "archived-reports"] {
        assert!(fs::symlink_metadata(root.join(directory)).unwrap().is_dir());
        assert_eq!(
            names(&root.join(directory)),
            vec![file_name.to_owned()],
            "post-join report file set: {directory}"
        );
    }
    assert_eq!(
        names(&outside),
        vec![std::ffi::OsString::from("sentinel")],
        "post-join outside file set"
    );
    let archived = root.join("archived-reports").join(file_name);
    assert!(fs::symlink_metadata(&archived).unwrap().is_file());
    assert_eq!(
        fs::read(&archived).unwrap(),
        format!("{marker} suffix\n").as_bytes()
    );
    assert!(
        fs::symlink_metadata(root.join(&relative))
            .unwrap()
            .is_symlink()
    );
    assert_eq!(fs::read_link(root.join(&relative)).unwrap(), sentinel);
    assert!(fs::symlink_metadata(&sentinel).unwrap().is_file());
    assert_eq!(fs::read(&sentinel).unwrap(), b"owned sentinel");
    assert_eq!(fs::read(path.join("outcomes.json")).unwrap(), outcome_bytes);
}
