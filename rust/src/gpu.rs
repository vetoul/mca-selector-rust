//! Off-screen Direct3D 12 compute. GPUI composites finished tiles on its native renderer.
use anyhow::{Result, ensure};
use wgpu::{self as w, util::DeviceExt};

pub struct Heat {
    device: w::Device,
    queue: w::Queue,
    pipeline: w::ComputePipeline,
    pub adapter: String,
}
impl Heat {
    pub fn new() -> Result<Self> {
        let instance = w::Instance::default();
        let adapter = pollster::block_on(instance.request_adapter(&w::RequestAdapterOptions {
            power_preference: w::PowerPreference::HighPerformance,
            ..Default::default()
        }))?;
        let (device, queue) =
            pollster::block_on(adapter.request_device(&w::DeviceDescriptor::default()))?;
        let module = device.create_shader_module(w::ShaderModuleDescriptor {
            label: Some("Chunk overlays"),
            source: w::ShaderSource::Wgsl(include_str!("heat.wgsl").into()),
        });
        let pipeline = device.create_compute_pipeline(&w::ComputePipelineDescriptor {
            label: Some("Overlay tint"),
            layout: None,
            module: &module,
            entry_point: Some("blend"),
            compilation_options: Default::default(),
            cache: None,
        });
        Ok(Self {
            device,
            queue,
            pipeline,
            adapter: adapter.get_info().name,
        })
    }
    pub fn blend(&self, pixels: &[u8], colors: &[u32; 1024]) -> Result<Vec<u8>> {
        ensure!(pixels.len() == 512 * 512 * 4, "wrong tile dimensions");
        let input = |data: &[u8]| {
            self.device
                .create_buffer_init(&w::util::BufferInitDescriptor {
                    label: None,
                    contents: data,
                    usage: w::BufferUsages::STORAGE,
                })
        };
        let size = pixels.len() as u64;
        let output = |usage| {
            self.device.create_buffer(&w::BufferDescriptor {
                label: None,
                size,
                usage,
                mapped_at_creation: false,
            })
        };
        let terrain = input(pixels);
        let values = input(bytemuck::cast_slice(colors));
        let result = output(w::BufferUsages::STORAGE | w::BufferUsages::COPY_SRC);
        let read = output(w::BufferUsages::COPY_DST | w::BufferUsages::MAP_READ);
        let bind = self.device.create_bind_group(&w::BindGroupDescriptor {
            label: None,
            layout: &self.pipeline.get_bind_group_layout(0),
            entries: &[
                w::BindGroupEntry {
                    binding: 0,
                    resource: terrain.as_entire_binding(),
                },
                w::BindGroupEntry {
                    binding: 1,
                    resource: values.as_entire_binding(),
                },
                w::BindGroupEntry {
                    binding: 2,
                    resource: result.as_entire_binding(),
                },
            ],
        });
        let mut encoder = self.device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_compute_pass(&Default::default());
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &bind, &[]);
            pass.dispatch_workgroups(64, 64, 1);
        }
        encoder.copy_buffer_to_buffer(&result, 0, &read, 0, size);
        self.queue.submit([encoder.finish()]);
        let (tx, rx) = std::sync::mpsc::channel();
        read.slice(..).map_async(w::MapMode::Read, move |status| {
            let _ = tx.send(status);
        });
        self.device.poll(w::PollType::wait_indefinitely())?;
        rx.recv()??;
        let bytes = read.slice(..).get_mapped_range().to_vec();
        read.unmap();
        Ok(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "requires a Direct3D 12 device"]
    fn overlay_colors_and_alpha() -> Result<()> {
        let gpu = Heat::new()?;
        eprintln!("Adapter {}", gpu.adapter);
        let mut tile = vec![255; 512 * 512 * 4];
        tile[..4].fill(0);
        let overlay = crate::overlay::Overlay::preset(Default::default());
        let mut colors = [overlay.color(0); 1024];
        colors[1] = overlay.color(12000);
        let output = gpu.blend(&tile, &colors)?;
        assert_eq!(&output[..4], &[0; 4]);
        assert!(output[4] < output[6]);
        assert!(output[64] > output[66]);
        assert_eq!(output[67], 255);
        Ok(())
    }
}
