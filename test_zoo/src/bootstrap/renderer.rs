//! Exact-selector Metal admission; no surface and no Bevy name fallback.
use super::Failure;
use bevy::render::{
    renderer::{RenderAdapter, RenderAdapterInfo, RenderDevice, RenderInstance, RenderQueue},
    settings::RenderResources,
};
use serde::Serialize;
use std::collections::BTreeMap;

#[derive(Clone, Debug)]
pub struct Selection {
    pub name: String,
    pub device_type: String,
}
impl Selection {
    pub fn validate_environment(
        &self,
        environment: &BTreeMap<String, String>,
    ) -> Result<(), Failure> {
        if self.name.is_empty()
            || !matches!(self.device_type.as_str(), "integrated_gpu" | "discrete_gpu")
        {
            return Err(Failure::new(
                "zoo_invalid_selector",
                "exact hardware selector required",
            ));
        }
        for (key, value) in environment {
            if value.is_empty() {
                continue;
            }
            let matching = match key.as_str() {
                "WGPU_ADAPTER_NAME" => value == &self.name,
                "WGPU_BACKEND" => value == "metal",
                "WGPU_FORCE_FALLBACK_ADAPTER" => matches!(value.as_str(), "0" | "false"),
                _ => false,
            };
            if !matching {
                return Err(Failure::new(
                    "zoo_render_override",
                    format!("unsupported or conflicting {key}"),
                ));
            }
        }
        Ok(())
    }
    pub fn validate_actual(&self, info: &wgpu::AdapterInfo) -> Result<(), Failure> {
        self.validate_environment(&BTreeMap::new())?;
        let expected = if self.device_type == "integrated_gpu" {
            wgpu::DeviceType::IntegratedGpu
        } else {
            wgpu::DeviceType::DiscreteGpu
        };
        if info.backend != wgpu::Backend::Metal
            || info.name != self.name
            || info.device_type != expected
        {
            return Err(Failure::new(
                "zoo_adapter_mismatch",
                "actual adapter does not satisfy full selector",
            ));
        }
        Ok(())
    }
}
#[derive(Clone, Debug)]
pub struct TargetSpec {
    pub width: u32,
    pub height: u32,
    pub scale: f32,
    pub samples: u32,
    pub format: wgpu::TextureFormat,
    pub usage: wgpu::TextureUsages,
}
impl Default for TargetSpec {
    fn default() -> Self {
        Self {
            width: 1440,
            height: 900,
            scale: 1.,
            samples: 1,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        }
    }
}
impl TargetSpec {
    pub fn validate(&self) -> Result<(), Failure> {
        if self.width != 1440
            || self.height != 900
            || self.scale != 1.
            || self.samples != 1
            || self.format != wgpu::TextureFormat::Rgba8UnormSrgb
            || self.usage
                != (wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC)
        {
            return Err(Failure::new(
                "zoo_invalid_target",
                "only the fixed 1440x900 scale1 RGBA8-sRGB D2 single-sample target is admitted",
            ));
        }
        Ok(())
    }
}
#[derive(Debug, Serialize)]
pub struct Admission {
    pub adapter: String,
    pub backend: &'static str,
    pub device_type: String,
    pub vendor: u32,
    pub device: u32,
    pub driver: String,
    pub driver_info: String,
    pub width: u32,
    pub height: u32,
    pub scale: f32,
    pub target_sample_count: u32,
    pub format: &'static str,
    pub max_texture_dimension_2d: u32,
    pub shadow_map_size: usize,
    pub shadow_cascades: usize,
    pub color_blending: bool,
    pub rgba8_msaa4: bool,
    pub hdr_msaa4: bool,
    pub depth_msaa4: bool,
    pub actual_probe_allocated: bool,
    pub surface_created: bool,
}
pub struct Renderer {
    pub resources: RenderResources,
    pub admission: Admission,
}

pub fn admit(
    selection: &Selection,
    target: &TargetSpec,
    environment: &BTreeMap<String, String>,
) -> Result<Renderer, Failure> {
    selection.validate_environment(environment)?;
    target.validate()?;
    if !cfg!(target_os = "macos") {
        return Err(Failure::new(
            "zoo_render_profile_unsupported",
            "this bootstrap admits macOS Metal only",
        ));
    }
    bevy::tasks::block_on(async {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::METAL,
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });
        let adapters = instance.enumerate_adapters(wgpu::Backends::METAL).await;
        let mut matching = adapters
            .into_iter()
            .filter(|a| selection.validate_actual(&a.get_info()).is_ok());
        let adapter = matching.next().ok_or_else(|| {
            Failure::new(
                "zoo_adapter_unavailable",
                "no exact matching Metal hardware adapter",
            )
        })?;
        if matching.next().is_some() {
            return Err(Failure::new(
                "zoo_adapter_ambiguous",
                "multiple exact matching adapters",
            ));
        }
        let info = adapter.get_info();
        selection.validate_actual(&info)?;
        let limits = adapter.limits();
        let shadow_map_size = bevy::light::DirectionalLightShadowMap::default().size;
        let shadow_cascades = bevy::light::CascadeShadowConfig::default().bounds.len();
        if limits.max_texture_dimension_2d
            < target.width.max(target.height).max(shadow_map_size as u32)
            || limits.max_texture_array_layers < shadow_cascades as u32
            || limits.max_color_attachments < 1
        {
            return Err(Failure::new(
                "zoo_target_limits",
                "insufficient actual adapter limits",
            ));
        }
        for format in [
            wgpu::TextureFormat::Rgba8UnormSrgb,
            wgpu::TextureFormat::Rgba16Float,
            wgpu::TextureFormat::Depth32Float,
        ] {
            let capability = adapter.get_texture_format_features(format);
            let required = if format == target.format {
                target.usage | wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST
            } else {
                wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING
            };
            if !capability.allowed_usages.contains(required)
                || !capability
                    .flags
                    .contains(wgpu::TextureFormatFeatureFlags::MULTISAMPLE_X4)
                || (format != wgpu::TextureFormat::Depth32Float
                    && !capability
                        .flags
                        .contains(wgpu::TextureFormatFeatureFlags::BLENDABLE))
            {
                return Err(Failure::new(
                    "zoo_target_format",
                    format!("unsupported full PBR/UI/MSAA4 format {format:?}"),
                ));
            }
        }
        // Preserve Bevy0.20's Functionality-profile features/limits, including its
        // explicit experimental-feature opt-in; do not silently reduce PBR.
        let mut features = adapter.features();
        if info.device_type == wgpu::DeviceType::DiscreteGpu {
            features.remove(wgpu::Features::MAPPABLE_PRIMARY_BUFFERS);
        }
        features |= wgpu::Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES;
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("Zoo exact Metal hardware device"),
                required_features: features,
                required_limits: limits.clone(),
                // SAFETY: same explicit feature contract as pinned Bevy's renderer.
                experimental_features: unsafe { wgpu::ExperimentalFeatures::enabled() },
                memory_hints: wgpu::MemoryHints::default(),
                trace: wgpu::Trace::Off,
            })
            .await
            .map_err(|e| Failure::new("zoo_device_failed", e))?;
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Zoo bounded P19 target probe"),
            size: wgpu::Extent3d {
                width: target.width,
                height: target.height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: target.samples,
            dimension: wgpu::TextureDimension::D2,
            format: target.format,
            usage: target.usage,
            view_formats: &[],
        });
        if let Some(error) = scope.pop().await {
            return Err(Failure::new("zoo_target_allocation", error));
        }
        if texture.width() != target.width
            || texture.height() != target.height
            || texture.sample_count() != 1
            || texture.dimension() != wgpu::TextureDimension::D2
            || texture.depth_or_array_layers() != 1
            || texture.mip_level_count() != 1
            || texture.format() != target.format
            || texture.usage() != target.usage
        {
            return Err(Failure::new(
                "zoo_target_allocation",
                "actual probe descriptor mismatch",
            ));
        }
        drop(texture);
        let admission = Admission {
            adapter: info.name.clone(),
            backend: "metal",
            device_type: selection.device_type.clone(),
            vendor: info.vendor,
            device: info.device,
            driver: info.driver.clone(),
            driver_info: info.driver_info.clone(),
            width: target.width,
            height: target.height,
            scale: target.scale,
            target_sample_count: target.samples,
            format: "rgba8_unorm_srgb",
            max_texture_dimension_2d: limits.max_texture_dimension_2d,
            shadow_map_size,
            shadow_cascades,
            color_blending: true,
            rgba8_msaa4: true,
            hdr_msaa4: true,
            depth_msaa4: true,
            actual_probe_allocated: true,
            surface_created: false,
        };
        Ok(Renderer {
            resources: RenderResources(
                RenderDevice::from(device),
                RenderQueue::new(queue),
                RenderAdapterInfo::new(info),
                RenderAdapter::new(adapter),
                RenderInstance::new(instance),
            ),
            admission,
        })
    })
}
