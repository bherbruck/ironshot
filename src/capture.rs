//! Native light-group selection shared by all shutter taps of a shot.
use anyhow::{Context, Result, bail};
use ironshot::{
    Scene,
    trace::passes::{LightGroups, LightPasses, LightSource},
};

pub(super) enum Capture {
    Beauty,
    Lighting,
    Grouped(Box<LightGroups>),
}

impl Capture {
    pub fn new(args: &super::Args, scene: &Scene) -> Result<Self> {
        if !args.lighting_passes {
            return Ok(Self::Beauty);
        }
        if args.light_group.is_empty() {
            return Ok(Self::Lighting);
        }
        let mut groups = LightGroups::default();
        for binding in &args.light_group {
            let (name, source) = binding
                .split_once('=')
                .context("use --light-group NAME=SOURCE")?;
            groups
                .assign(name, parse(source)?)
                .with_context(|| format!("invalid light group assignment {binding:?}"))?;
        }
        groups.validate(scene)?;
        Ok(Self::Grouped(Box::new(groups)))
    }

    pub fn accumulator(&self, size: [u32; 2]) -> Result<Option<LightPasses>> {
        Ok(match self {
            Self::Beauty => None,
            Self::Lighting => Some(LightPasses::new(size)?),
            Self::Grouped(groups) => Some(LightPasses::new_grouped(size, groups)?),
        })
    }
}

fn parse(source: &str) -> Result<LightSource> {
    use LightSource::*;
    match source {
        "environment" => return Ok(Environment),
        "background" => return Ok(Background),
        _ => {}
    }
    let (kind, number) = source.split_once(':').context(
        "expected directional:N, punctual:N, area:N, mesh:ID, environment or background",
    )?;
    let index: usize = number
        .parse()
        .with_context(|| format!("invalid light index {number:?}"))?;
    Ok(match kind {
        "directional" => Directional(index),
        "punctual" => Punctual(index),
        "area" => Area(index),
        "mesh" => Mesh(index.try_into().context("part ID exceeds u32")?),
        _ => bail!("unknown light type {kind:?}"),
    })
}
