use std::collections::BTreeMap;
use test_zoo::bootstrap::renderer::{Selection, TargetSpec};
#[test]
fn complete_selector_and_target_requirements_reject_conflicts_before_device_work() {
    let selection = Selection {
        name: "Apple M1 Pro".into(),
        device_type: "integrated_gpu".into(),
    };
    selection.validate_environment(&BTreeMap::new()).unwrap();
    for (key, value) in [
        ("WGPU_ADAPTER_NAME", "wrong same-class device"),
        ("WGPU_BACKEND", "vulkan"),
        ("WGPU_FORCE_FALLBACK_ADAPTER", "1"),
        ("WGPU_SETTINGS_PRIO", "webgl2"),
        ("WGPU_POWER_PREF", "low"),
    ] {
        assert!(
            selection
                .validate_environment(&BTreeMap::from([(key.into(), value.into())]))
                .is_err(),
            "{key}"
        );
    }
    for target in [
        TargetSpec {
            width: 0,
            ..Default::default()
        },
        TargetSpec {
            height: 901,
            ..Default::default()
        },
        TargetSpec {
            scale: f32::NAN,
            ..Default::default()
        },
        TargetSpec {
            samples: 4,
            ..Default::default()
        },
        TargetSpec {
            format: wgpu::TextureFormat::Rgba8Unorm,
            ..Default::default()
        },
        TargetSpec {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            ..Default::default()
        },
    ] {
        assert!(target.validate().is_err());
    }
}
