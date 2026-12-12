//! Explicit GPU admission counterprobe; never part of automatic cargo test discovery.
use std::{collections::BTreeMap, process::ExitCode};
use test_zoo::bootstrap::renderer::{Selection, TargetSpec, admit};
fn main() -> ExitCode {
    let environment = std::env::vars()
        .filter(|(key, _)| key.starts_with("WGPU_"))
        .collect::<BTreeMap<_, _>>();
    let selection = Selection {
        name: "Apple M1 Pro".into(),
        device_type: "integrated_gpu".into(),
    };
    let result=admit(&selection,&TargetSpec::default(),&environment).map(|renderer|{
        let wrong=Selection{name:"not the actual same-class adapter".into(),device_type:"integrated_gpu".into()};
        let failure=wrong.validate_actual(&renderer.resources.2).expect_err("wrong same-class selector must reject actual adapter");
        assert_eq!(failure.code,"zoo_adapter_mismatch");
        let report=serde_json::json!({"phase":"p19_counterprobe","export_status":"incomplete","expected_outputs":67,"published_outputs":0,"admission":renderer.admission,"same_class_wrong_name_rejected":failure.code,"actual_device_type":format!("{:?}",renderer.resources.2.device_type)});
        drop(renderer);report
    });
    match result {
        Ok(report) => {
            println!("{report}");
            ExitCode::from(2)
        }
        Err(error) => {
            eprintln!("{}", serde_json::to_string(&error).unwrap());
            ExitCode::from(1)
        }
    }
}
