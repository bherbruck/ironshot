//! Inspect shader inputs independently of lighting and the display transform.
use anyhow::{Context, Result, bail, ensure};
use clap::ValueEnum;
use ironshot::{
    glam::{Vec2, Vec3},
    shader::{Graph, Sample},
};
use rayon::prelude::*;
use serde_json::{Value, json};
use std::{fs, path::PathBuf};

#[derive(Clone, Debug, clap::Args)]
pub(crate) struct Options {
    /// Exported graph JSON or Blender-exported GLB containing material extras.
    file: PathBuf,
    /// Select a graph by its glTF material name.
    #[arg(long)]
    material: Option<String>,
    /// Sample the material animation at this many seconds from its start.
    #[arg(long)]
    time: Option<f32>,
    /// Blender UV coordinates, with V increasing up the image.
    #[arg(long, num_args = 2, allow_hyphen_values = true, value_names = ["U","V"])]
    uv: Option<Vec<f32>>,
    /// Export a full-resolution linear EXR or display PNG.
    #[arg(short, long)]
    output: Option<PathBuf>,
    #[arg(long, value_enum, default_value = "color")]
    channel: Channel,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
enum Channel {
    Color,
    Metallic,
    Roughness,
    Alpha,
    Emission,
    Transmission,
    Height,
}

impl Channel {
    fn value(self, s: Sample) -> Vec3 {
        match self {
            Self::Color => s.base_color,
            Self::Emission => s.emission,
            Self::Metallic => Vec3::splat(s.metallic),
            Self::Roughness => Vec3::splat(s.roughness),
            Self::Alpha => Vec3::splat(s.alpha),
            Self::Transmission => Vec3::splat(s.transmission),
            Self::Height => Vec3::splat(s.bump.map_or(0., |b| b[0])),
        }
    }
}
fn program(bytes: &[u8], name: Option<&str>) -> Result<Graph> {
    let glb = bytes.starts_with(b"glTF");
    let chunk;
    let data = if glb {
        chunk = gltf::binary::Glb::from_slice(bytes)?;
        &*chunk.json
    } else {
        bytes
    };
    let value: Value = serde_json::from_slice(data)?;
    let shader = if let Some(materials) = value["materials"].as_array() {
        let mut items = materials
            .iter()
            .filter(|m| name.is_none_or(|n| m["name"] == n))
            .filter_map(|m| m["extras"].get("ironshot_shader"));
        let s = items
            .next()
            .context("no matching material with an Ironshot shader")?;
        ensure!(
            items.next().is_none(),
            "multiple shaders found, select one with --material"
        );
        s
    } else {
        ensure!(
            !glb && name.is_none(),
            "expected a material in a glTF document"
        );
        &value
    };
    Ok(Graph::from_json(shader)?)
}

impl Options {
    pub(super) fn run(self) -> Result<()> {
        ensure!(
            fs::metadata(&self.file)?.len() <= 256 * 1024 * 1024,
            "shader input exceeds 256 MiB"
        );
        let g = program(&fs::read(&self.file)?, self.material.as_deref())?;
        let animation = g.animation();
        let g = if let Some(seconds) = self.time {
            let (_, end) = animation.context("this material has no animation")?;
            ensure!(
                (0.0..=end).contains(&seconds),
                "time outside shader animation (0..={end} seconds)"
            );
            g.at(seconds)?
        } else {
            g
        };
        let uv = self.uv.map_or(Vec2::splat(0.5), |p| Vec2::new(p[0], p[1]));
        let s = g.sample(uv)?;
        let [w, h] = g.size();
        if let Some(file) = self.output {
            ensure!(file != self.file, "use a separate output file");
            let values = (0..w * h)
                .into_par_iter()
                .map(|i| {
                    let uv = Vec2::new((i % w) as f32 + 0.5, h as f32 - (i / w) as f32 - 0.5)
                        / Vec2::new(w as f32, h as f32);
                    g.sample(uv).map(|p| self.channel.value(p))
                })
                .collect::<Result<Vec<_>, _>>()?;
            match file.extension().and_then(|x| x.to_str()) {
                Some("exr") => {
                    exr::prelude::write_rgb_file(&file, w as usize, h as usize, |x, y| {
                        let p = values[y * w as usize + x];
                        (p.x, p.y, p.z)
                    })?
                }
                Some("png") => {
                    let img = image::RgbImage::from_fn(w, h, |x, y| {
                        let p = values[(y * w + x) as usize];
                        image::Rgb(p.to_array().map(|v| {
                            let v = v.clamp(0., 1.);
                            let encoded = if v <= 0.0031308 {
                                12.92 * v
                            } else {
                                1.055 * v.powf(1. / 2.4) - 0.055
                            };
                            (encoded * 255.).round() as u8
                        }))
                    });
                    img.save(&file)?;
                }
                _ => bail!("choose .png or .exr for shader output"),
            }
        }
        let mut result = json!({
           "size":g.size(),"uv":uv.to_array(),"base_color":s.base_color.to_array(),
           "roughness":s.roughness,"metallic":s.metallic,"alpha":s.alpha,
           "transmission":s.transmission,"emission":s.emission.to_array(),
           "normal":s.normal.to_array(),"bump":s.bump,
        });
        if let Some((clip, duration)) = animation {
            result["animation"] =
                json!({"clip":clip, "duration":duration, "time":self.time.unwrap_or(0.)});
        }
        println!("{result}");
        Ok(())
    }
}
