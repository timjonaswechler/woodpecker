//! Literal report oracles, independent of the application's report/Ready values.
pub const NATIVE_CAPABILITIES: &str = r#"{"screenshot":true,"fixed_clock":true}"#;
pub const M1_METAL_HEADLESS_GEOMETRY: &str = r#"{"width":1440,"height":900,"scale_factor":1.0}"#;
pub const M1_METAL_HEADLESS_CAPABILITIES: &str = r#"{
    "screenshot":true,
    "offscreen":true,
    "headless":{"width":1440,"height":900,"scale_factor":1.0},
    "render_profile":{
        "backend":"metal","device_type":"integrated_gpu","adapter":"Apple M1 Pro",
        "format":"rgba8_unorm_srgb","width":1440,"height":900,"scale_factor":1.0,
        "sample_count":1,"ui":true
    },
    "fixed_clock":true
}"#;
pub const NATIVE_APPLICATION_FIELDS: usize = 6;
pub const M1_METAL_HEADLESS_APPLICATION_FIELDS: usize = 8;
