use super::GraphError;
use crate::animation::Channel;
use glam::Vec3;
use std::{collections::HashMap, sync::Arc, time::Duration};

/// Per-frame values. Named overrides affect every matching socket, including
/// reused subgraphs. A missing override leaves the socket's fallback intact.
#[derive(Clone, Debug, Default)]
pub struct Inputs {
    pub time: Duration,
    values: HashMap<Arc<str>, Value>,
}

impl Inputs {
    pub fn at(time: Duration) -> Self {
        Self {
            time,
            ..Default::default()
        }
    }

    pub fn set_scalar(&mut self, name: impl Into<Arc<str>>, value: f32) {
        self.values.insert(name.into(), Value::Scalar(value));
    }

    pub fn set_color(&mut self, name: impl Into<Arc<str>>, value: Vec3) {
        self.values.insert(name.into(), Value::Color(value));
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) enum Value {
    Scalar(f32),
    Color(Vec3),
}

impl Value {
    fn vector(self) -> Vec3 {
        match self {
            Self::Scalar(x) => Vec3::splat(x),
            Self::Color(c) => c,
        }
    }
}

#[derive(Debug)]
pub(super) enum Driver {
    Seconds,
    Phase(Duration),
    Scalar(Channel<f32>),
    Color(Channel<Vec3>),
    Parameter(Arc<str>, Value),
}

impl Driver {
    pub(super) fn valid(&self) -> bool {
        match self {
            Self::Phase(period) => !period.is_zero(),
            Self::Parameter(name, value) => !name.is_empty() && value.vector().is_finite(),
            _ => true,
        }
    }

    pub(super) fn resolve(&self, inputs: &Inputs) -> Result<Vec3, GraphError> {
        let t = inputs.time;
        Ok(match self {
            Self::Seconds => Vec3::splat(t.as_secs_f32()),
            Self::Phase(period) => {
                // Reduce the exact nanosecond timestamp before narrowing it.
                let n = period.as_nanos();
                Vec3::splat(((t.as_nanos() % n) as f64 / n as f64) as f32)
            }
            Self::Scalar(track) => Vec3::splat(track.sample(t)),
            Self::Color(track) => track.sample(t),
            Self::Parameter(name, default) => {
                let value = inputs.values.get(name).unwrap_or(default);
                if std::mem::discriminant(value) != std::mem::discriminant(default) {
                    return Err(GraphError::Parameter(
                        "parameter type does not match the socket",
                    ));
                }
                value.vector()
            }
        })
    }
}
