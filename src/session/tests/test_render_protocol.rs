use super::*;

#[test]
fn native_ready_remains_unchanged_and_render_failure_has_no_request_id() {
    assert_eq!(
        serde_json::to_value(Capabilities::default()).unwrap(),
        serde_json::json!({"screenshot":false})
    );
    let capabilities = Capabilities {
        screenshot: true,
        offscreen: true,
        ..Default::default()
    };
    let value = serde_json::to_value(&capabilities).unwrap();
    assert_eq!(
        value,
        serde_json::json!({"screenshot":true,"offscreen":true})
    );
    assert!(
        serde_json::from_value::<Capabilities>(value)
            .unwrap()
            .offscreen
    );
    // Both consumers validate the same positive/negative output corpus rather
    // than silently growing a second permissive direct-client codec.
    let contract: Value =
        serde_json::from_str(include_str!("../../../examples/headless_contract.json")).unwrap();
    let ready: Message = serde_json::from_value(contract["ready"].clone()).unwrap();
    assert!(matches!(ready, Message::Ready { version: 3, .. }));
    for case in contract["outputs"].as_array().unwrap() {
        let command: Command = serde_json::from_value(serde_json::json!({
            "command":case["command"], "arguments":case["arguments"]
        }))
        .unwrap();
        assert_eq!(
            command.validate_output(&case["output"]),
            case["valid"].as_bool().unwrap(),
            "{case}"
        );
    }
    // The direct headless entry validates actual device/target metadata, not
    // merely `offscreen: true`. Native envelopes above remain byte-identical.
    let headless = serde_json::json!({
        "screenshot":true,"offscreen":true,
        "headless":{"width":1440,"height":900,"scale_factor":1.0},
        "render_profile":{
            "backend":"metal","device_type":"integrated_gpu","adapter":"Apple M1 Pro",
            "format":"rgba8_unorm_srgb","width":1440,"height":900,
            "scale_factor":1.0,"sample_count":1,"ui":true
        }
    });
    let decoded: Capabilities = serde_json::from_value(headless.clone()).unwrap();
    let profile = decoded.render_profile.as_ref().unwrap();
    let geometry = decoded.headless.as_ref().unwrap();
    assert!(profile.acknowledges(geometry));
    for (field, value) in [
        ("device_type", serde_json::json!("cpu")),
        ("backend", serde_json::json!("noop")),
        ("format", serde_json::json!("bgra8_unorm_srgb")),
        ("width", serde_json::json!(1439)),
        ("sample_count", serde_json::json!(4)),
    ] {
        let mut wrong = headless["render_profile"].clone();
        wrong[field] = value;
        assert!(
            !serde_json::from_value::<RenderProfile>(wrong)
                .unwrap()
                .acknowledges(geometry)
        );
    }
    assert_eq!(serde_json::to_value(decoded).unwrap(), headless);
    let mut unknown = headless;
    unknown["render_profile"]["unrecognized"] = true.into();
    assert!(serde_json::from_value::<Capabilities>(unknown).is_err());
    let failure = Message::RenderFailed {
        error: Diagnostic::new("render_device_lost", "owned device"),
    };
    let decoded: Message = serde_json::from_str(&serde_json::to_string(&failure).unwrap()).unwrap();
    assert!(decoded.id().is_none());
    assert!(matches!(decoded, Message::RenderFailed { .. }));
}
