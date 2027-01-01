use super::{COLOR, DEPTH, GpuError, IDS, LINEAR, meshes, preview::Textures};
use crate::{Camera, Scene, ToneMap};
use bytemuck::{Pod, Zeroable};
use wgpu::{BufferUsages, Device, RenderPipeline, util::DeviceExt};

pub(super) fn shader(device: &Device) -> wgpu::ShaderModule {
    device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("Ironshot preview"),
        source: wgpu::ShaderSource::Wgsl(
            concat!(
                include_str!("preview.wgsl"),
                "\n",
                include_str!("sampler.wgsl"),
                "\n",
                include_str!("lighting.wgsl")
            )
            .into(),
        ),
    })
}

pub(super) fn create(device: &Device, module: &wgpu::ShaderModule, alpha: bool) -> RenderPipeline {
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(if alpha {
            "Ironshot layered surfaces"
        } else {
            "Ironshot opaque surfaces"
        }),
        layout: None,
        vertex: wgpu::VertexState {
            module,
            entry_point: Some("vertex"),
            compilation_options: Default::default(),
            buffers: &[Some(meshes::layout())],
        },
        fragment: Some(wgpu::FragmentState {
            module,
            entry_point: Some("fragment"),
            compilation_options: wgpu::PipelineCompilationOptions {
                constants: &[("ALPHA", f64::from(alpha))],
                ..Default::default()
            },
            targets: &[COLOR, LINEAR, IDS].map(|format| {
                Some(wgpu::ColorTargetState {
                    format,
                    blend: (alpha && format == LINEAR).then_some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: if alpha && format == COLOR {
                        wgpu::ColorWrites::empty()
                    } else {
                        wgpu::ColorWrites::ALL
                    },
                })
            }),
        }),
        primitive: Default::default(),
        depth_stencil: Some(wgpu::DepthStencilState {
            format: DEPTH,
            depth_compare: Some(wgpu::CompareFunction::Less),
            depth_write_enabled: Some(true),
            stencil: Default::default(),
            bias: Default::default(),
        }),
        multisample: Default::default(),
        multiview_mask: None,
        cache: None,
    })
}

#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
struct Globals {
    vp: [f32; 16],
    eye: [f32; 4],
    ambient: [f32; 4],
    studio: [f32; 4],
    background: [f32; 4],
    counts: [u32; 4],
}
#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
struct Object {
    model: [f32; 16],
    normal: [f32; 16],
    albedo: [f32; 4],
    emission: [f32; 4],
    surface: [f32; 4],
    keys: [u32; 4],
}
use super::light::Light;

// Each pass keeps its own snapshot. Hosts can encode multiple camera views
// in one submission without later queue writes overwriting an earlier pose.
pub(super) fn snapshot(
    device: &Device,
    pipeline: &RenderPipeline,
    textures: &Textures,
    scene: &Scene,
    camera: &Camera,
    aspect: f32,
) -> Result<(wgpu::BindGroup, wgpu::Buffer), GpuError> {
    let light = &scene.lighting;
    let limit = device.limits().max_storage_buffer_binding_size as usize;
    if scene.instances.len().max(1) > limit / size_of::<Object>()
        || (light.lights.len() + light.punctual.len()).max(1) > limit / size_of::<Light>()
    {
        return Err(GpuError::Limit("storage buffer binding size"));
    }
    let profile = match light.tone_map {
        ToneMap::AgX => 0.,
        ToneMap::AgXOcio => 1.,
        ToneMap::Clip => 2.,
    };
    let globals = Globals {
        vp: camera.view_projection(aspect).to_cols_array(),
        eye: if camera.is_orthographic() {
            (-camera.forward()).extend(0.)
        } else {
            camera.eye.extend(1.)
        }
        .to_array(),
        ambient: light.ambient.extend(light.exposure.exp2()).to_array(),
        studio: [
            light.studio.map_or(0., |s| s.intensity),
            light.studio.map_or(0., |s| s.rotation),
            profile,
            0.,
        ],
        counts: [(light.lights.len() + light.punctual.len()) as u32, 0, 0, 0],
        background: light.background.extend(1.).to_array(),
    };
    let mut objects: Vec<_> = scene
        .instances
        .iter()
        .map(|i| {
            let m = i.material;
            let mut normal = i.transform.inverse().transpose().to_cols_array();
            // Vertex normals are directions (w=0), so the fourth column
            // can carry coverage without widening the object record.
            normal[12..14].copy_from_slice(&super::coverage(m));
            Object {
                model: i.transform.to_cols_array(),
                normal,
                albedo: m.albedo.extend(m.metallic).to_array(),
                emission: m.emission.extend(m.roughness).to_array(),
                surface: [m.base_ior, m.clearcoat, m.coat_roughness, m.coat_ior],
                keys: textures.keys(i),
            }
        })
        .collect();
    let mut lights = Light::delta(light);
    // A runtime-sized WGSL array must bind at least one element.
    if objects.is_empty() {
        objects.push(Object::zeroed())
    }
    if lights.is_empty() {
        lights.push(Light::zeroed())
    }
    let upload = |label, usage, contents| {
        device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some(label),
            usage,
            contents,
        })
    };
    let buffers = [
        upload(
            "camera",
            BufferUsages::UNIFORM,
            bytemuck::bytes_of(&globals),
        ),
        upload(
            "instances",
            BufferUsages::STORAGE,
            bytemuck::cast_slice(&objects),
        ),
        upload(
            "lights",
            BufferUsages::STORAGE,
            bytemuck::cast_slice(&lights),
        ),
        textures.buffer.clone(),
    ];
    let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("Ironshot frame"),
        layout: &pipeline.get_bind_group_layout(0),
        entries: &[0, 1, 2, 3].map(|binding| wgpu::BindGroupEntry {
            binding,
            resource: buffers[binding as usize].as_entire_binding(),
        }),
    });
    Ok((group, buffers[0].clone()))
}
