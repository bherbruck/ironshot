//! Read all render attachments with one map and one device synchronization.

use super::GpuError;
use crate::Frame;
use glam::Vec3;
use half::f16;
use std::sync::mpsc;
use wgpu::{BufferUsages, TextureAspect};

pub(super) struct Readback {
    staging: wgpu::Buffer,
    layout: Layout,
}

struct Layout {
    extent: wgpu::Extent3d,
    planes: [wgpu::TexelCopyBufferLayout; 4],
    size: u64,
}

impl Layout {
    fn new(width: u32, height: u32, max_bytes: u64) -> Result<Self, GpuError> {
        if width == 0 || height == 0 || width > 8192 || height > 8192 {
            return Err(GpuError::Limit("invalid readback dimensions"));
        }
        // In copy order: sRGB8, linear half-floats, two u32 picking keys, depth.
        let mut size = 0;
        let planes = [4, 8, 8, 4].map(|bytes| {
            let stride = (width * bytes).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
            let offset = size;
            size += u64::from(stride) * u64::from(height);
            wgpu::TexelCopyBufferLayout {
                offset,
                bytes_per_row: Some(stride),
                rows_per_image: None,
            }
        });
        if size > max_bytes {
            return Err(GpuError::Limit("frame readback exceeds max_buffer_size"));
        }
        let extent = wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        Ok(Self {
            extent,
            planes,
            size,
        })
    }

    fn unpack(&self, data: &[u8], frame: &mut Frame) {
        let [color, linear, ids, depth] = self.planes;
        let width = frame.width;
        for y in 0..frame.height {
            let row = |plane: wgpu::TexelCopyBufferLayout, bytes: usize| {
                let first = plane.offset as usize + y * plane.bytes_per_row.unwrap() as usize;
                &data[first..first + bytes * width]
            };
            let start = y * width;
            frame.rgba[start * 4..(start + width) * 4].copy_from_slice(row(color, 4));
            for (x, (&[a, b, c, d, e, f, g, h], &z)) in row(ids, 8)
                .as_chunks::<8>()
                .0
                .iter()
                .zip(row(depth, 4).as_chunks::<4>().0)
                .enumerate()
            {
                let i = start + x;
                let id = u32::from_le_bytes([a, b, c, d]);
                frame.ids[i] = id;
                frame.faces[i] = if id == 0 {
                    0
                } else {
                    u32::from_le_bytes([e, f, g, h])
                };
                frame.depth[i] = if id == 0 {
                    f32::INFINITY
                } else {
                    f32::from_le_bytes(z)
                };
            }
            if !frame.linear.is_empty() {
                for (pixel, &[r0, r1, g0, g1, b0, b1, _, _]) in frame.linear[start..start + width]
                    .iter_mut()
                    .zip(row(linear, 8).as_chunks::<8>().0)
                {
                    *pixel = Vec3::new(
                        f16::from_le_bytes([r0, r1]).to_f32(),
                        f16::from_le_bytes([g0, g1]).to_f32(),
                        f16::from_le_bytes([b0, b1]).to_f32(),
                    );
                }
            }
        }
    }
}

impl Readback {
    pub(super) fn new(device: &wgpu::Device, width: u32, height: u32) -> Result<Self, GpuError> {
        let layout = Layout::new(width, height, device.limits().max_buffer_size)?;
        let staging = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Bloodshot frame readback"),
            size: layout.size,
            usage: BufferUsages::MAP_READ | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Ok(Self { staging, layout })
    }

    pub(super) fn copy(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        color: &wgpu::Texture,
        linear: &wgpu::Texture,
        ids: &wgpu::Texture,
        depth: &wgpu::Texture,
    ) {
        let mut z = depth.as_image_copy();
        z.aspect = TextureAspect::DepthOnly;
        let sources = [
            color.as_image_copy(),
            linear.as_image_copy(),
            ids.as_image_copy(),
            z,
        ];
        for (source, layout) in sources.into_iter().zip(self.layout.planes) {
            let dst = wgpu::TexelCopyBufferInfo {
                buffer: &self.staging,
                layout,
            };
            encoder.copy_texture_to_buffer(source, dst, self.layout.extent);
        }
    }

    pub(super) fn read(&self, device: &wgpu::Device, frame: &mut Frame) -> Result<(), GpuError> {
        if frame.width() != self.layout.extent.width || frame.height() != self.layout.extent.height
        {
            return Err(GpuError::Readback(
                "frame and staging dimensions differ".into(),
            ));
        }
        let (tx, rx) = mpsc::sync_channel(1);
        self.staging
            .map_async(wgpu::MapMode::Read, .., move |result| {
                let _ = tx.send(result);
            });
        // On native backends a waiting poll services all pending callbacks.
        // Release the mapping on failure too, before the next render pass.
        let result = (|| {
            device
                .poll(wgpu::PollType::wait_indefinitely())
                .map_err(|e| GpuError::Readback(e.to_string()))?;
            rx.try_recv()
                .map_err(|e| GpuError::Readback(e.to_string()))?
                .map_err(|e| GpuError::Readback(e.to_string()))?;
            let bytes = self
                .staging
                .get_mapped_range(..)
                .map_err(|e| GpuError::Readback(e.to_string()))?;
            self.layout.unpack(&bytes, frame);
            Ok(())
        })();
        self.staging.unmap();
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn row_padding_and_empty_pixels_are_discarded() {
        let layout = Layout::new(65, 2, u64::MAX).unwrap();
        let [color, linear, ids, depth] = layout.planes;
        assert_eq!(color.bytes_per_row, Some(512));
        assert_eq!(linear.bytes_per_row, Some(768));
        assert_eq!(layout.size, 5120);
        let mut data = vec![0; layout.size as usize];
        let mut write = |plane: wgpu::TexelCopyBufferLayout, bytes: &[u8]| {
            let i =
                plane.offset as usize + plane.bytes_per_row.unwrap() as usize + 64 * bytes.len();
            data[i..i + bytes.len()].copy_from_slice(bytes);
        };
        write(color, &[11, 22, 33, 255]);
        write(linear, &[0, 0x40, 0, 0x3c, 0, 0x38, 0, 0x3c]);
        write(ids, &[4, 1, 0, 0, 0, 0, 1, 0]);
        write(depth, &0.375_f32.to_le_bytes());
        let mut frame = Frame::new(65, 2).unwrap();
        layout.unpack(&data, &mut frame);
        assert!(frame.linear.is_empty());
        assert!(frame.depth[0].is_infinite());
        let pick = frame.pick(64, 1).unwrap();
        assert_eq!(pick.id, 260);
        assert_eq!(pick.face, 65536);
        assert_eq!(pick.depth, 0.375);
        assert_eq!(pick.rgba, [11, 22, 33, 255]);
        frame.enable_linear();
        layout.unpack(&data, &mut frame);
        assert_eq!(frame.linear[129], Vec3::new(2.0, 1.0, 0.5));
    }

    #[test]
    fn staging_capacity_includes_padding() {
        assert!(Layout::new(1, 1, 1023).is_err());
        assert!(Layout::new(1, 1, 1024).is_ok());
        assert!(Layout::new(8192, 8192, 1 << 30).is_err());
    }
}
