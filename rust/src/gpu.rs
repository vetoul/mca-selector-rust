//! Off-screen Direct3D 12 compute. GPUI composites finished tiles on its native renderer.
use anyhow::{Result, ensure};
use std::sync::Mutex;
use wgpu as w;

const TILE_BYTES: u64 = 512 * 512 * 4;
const MAX_SPARE: usize = 4;

static OVERLAY: std::sync::OnceLock<Option<Heat>> = std::sync::OnceLock::new();

/// Request a shared compute device for a multi-batch view. Never make a
/// terrain worker or the event loop wait for the driver to compile shaders.
pub fn warm_overlay_pipeline() {
    use std::sync::atomic::{AtomicBool, Ordering};
    static REQUESTED: AtomicBool = AtomicBool::new(false);
    if REQUESTED.swap(true, Ordering::Relaxed) {
        return;
    }
    let _ = std::thread::Builder::new()
        .name("overlay-init".into())
        .spawn(|| {
            let device = std::panic::catch_unwind(Heat::new)
                .ok()
                .and_then(Result::ok);
            let _ = OVERLAY.set(device);
        });
}

pub(crate) fn ready() -> Option<&'static Heat> {
    OVERLAY.get().and_then(Option::as_ref)
}

/// A submission owns the buffers until mapping completes. Workers only
/// take the pool lock to borrow or return an idle set.
struct Buffers {
    terrain: w::Buffer,
    values: w::Buffer,
    read: w::Buffer,
    bind: w::BindGroup,
}

pub struct Heat {
    device: w::Device,
    queue: w::Queue,
    pipeline: w::ComputePipeline,
    pool: Mutex<Vec<Buffers>>,
    pub adapter: String,
}
impl Heat {
    pub fn new() -> Result<Self> {
        let instance = w::Instance::default();
        let adapter = pollster::block_on(instance.request_adapter(&w::RequestAdapterOptions {
            power_preference: w::PowerPreference::HighPerformance,
            ..Default::default()
        }))?;
        // This device only tints 1 MiB tiles, with at most three concurrent
        // desktop workers. Avoid reserving general-purpose rendering heaps.
        let (device, queue) = pollster::block_on(adapter.request_device(&w::DeviceDescriptor {
            label: Some("MCA Selector overlay compute"),
            memory_hints: w::MemoryHints::MemoryUsage,
            ..Default::default()
        }))?;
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
            pool: Mutex::default(),
            adapter: adapter.get_info().name,
        })
    }
    fn buffers(&self) -> Buffers {
        let allocate = |size, usage| {
            self.device.create_buffer(&w::BufferDescriptor {
                label: None,
                size,
                usage,
                mapped_at_creation: false,
            })
        };
        use w::BufferUsages as Usage;
        let terrain = allocate(
            TILE_BYTES,
            Usage::STORAGE | Usage::COPY_DST | Usage::COPY_SRC,
        );
        let values = allocate(4096, Usage::STORAGE | Usage::COPY_DST);
        let read = allocate(TILE_BYTES, Usage::COPY_DST | Usage::MAP_READ);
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
            ],
        });
        Buffers {
            terrain,
            values,
            read,
            bind,
        }
    }
    pub fn blend(&self, pixels: &[u8], colors: &[u32; 1024]) -> Result<Vec<u8>> {
        let mut result = pixels.to_vec();
        self.blend_in_place(&mut result, colors)?;
        Ok(result)
    }
    pub fn blend_in_place(&self, pixels: &mut [u8], colors: &[u32; 1024]) -> Result<()> {
        ensure!(pixels.len() == TILE_BYTES as usize, "wrong tile dimensions");
        let cached = self.pool.lock().unwrap_or_else(|e| e.into_inner()).pop();
        let buffers = cached.unwrap_or_else(|| self.buffers());
        self.queue.write_buffer(&buffers.terrain, 0, pixels);
        self.queue
            .write_buffer(&buffers.values, 0, bytemuck::cast_slice(colors));
        let mut encoder = self.device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_compute_pass(&Default::default());
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &buffers.bind, &[]);
            pass.dispatch_workgroups(64, 64, 1);
        }
        let read = &buffers.read;
        encoder.copy_buffer_to_buffer(&buffers.terrain, 0, read, 0, TILE_BYTES);
        self.queue.submit([encoder.finish()]);
        let (tx, rx) = std::sync::mpsc::channel();
        read.slice(..).map_async(w::MapMode::Read, move |status| {
            let _ = tx.send(status);
        });
        self.device.poll(w::PollType::wait_indefinitely())?;
        rx.recv()??;
        pixels.copy_from_slice(&read.slice(..).get_mapped_range());
        read.unmap();
        let mut pool = self.pool.lock().unwrap_or_else(|e| e.into_inner());
        if pool.len() < MAX_SPARE {
            pool.push(buffers);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "requires a Direct3D 12 device"]
    fn first_overlay_matches_the_shared_pipeline_after_initialization() -> Result<()> {
        use crate::overlay::{Metric, Overlay};
        let overlay = Overlay::parse(Metric::InhabitedTime, "0", "6000", Some((2. / 3., 0.875)))?;
        let values = std::array::from_fn(|i| ((i * 73) % 12000) as i64);
        let tile = (0..TILE_BYTES)
            .map(|i| ((i * 47) ^ (i >> 11)) as u8)
            .collect::<Vec<_>>();
        let mut before = tile.clone();
        assert!(ready().is_none());
        overlay.paint(&mut before, &values)?;
        for _ in 0..8 {
            warm_overlay_pipeline();
        }
        let start = std::time::Instant::now();
        while OVERLAY.get().is_none() && start.elapsed() < std::time::Duration::from_secs(15) {
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        let gpu = ready().expect("shared Direct3D 12 pipeline");
        let mut after = tile.clone();
        overlay.paint(&mut after, &values)?;
        ensure!(
            before == after,
            "The first composited frame differs from hardware output"
        );
        let direct = gpu.blend(&tile, &values.map(|v| overlay.color(v)))?;
        ensure!(before == direct, "Different pixels during startup");
        Ok(())
    }
    #[test]
    #[ignore = "requires a Direct3D 12 device"]
    fn export_matches_gpu_at_every_tint_and_alpha() -> Result<()> {
        let gpu = Heat::new()?;
        eprintln!("Adapter {}", gpu.adapter);
        let mut tile = vec![0; TILE_BYTES as usize];
        let colors = std::array::from_fn(|i| {
            let c = i as u8;
            u32::from_le_bytes([c, 255 - c, c.reverse_bits(), 255])
        });
        // A tile contains four alpha levels, 256 tints per level,
        // and all 256 byte values in every chunk.
        for group in 0..64u8 {
            for (i, p) in tile.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let x = i % 512;
                let y = i / 512;
                let base = (y % 16 * 16 + x % 16) as u8;
                *p = [
                    base,
                    base.reverse_bits(),
                    255 - base,
                    group * 4 + (y / 128) as u8,
                ];
            }
            let device = gpu.blend(&tile, &colors)?;
            crate::overlay::blend_selected(&mut tile, &colors, &crate::selection::Mask::FULL, 1);
            if let Some(i) = device.iter().zip(&tile).position(|(a, b)| a != b) {
                anyhow::bail!(
                    "group {group} pixel {} channel {} GPU {} CPU {}",
                    i / 4,
                    i % 4,
                    device[i],
                    tile[i]
                );
            }
        }
        Ok(())
    }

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
        assert!(gpu.blend_in_place(&mut [], &colors).is_err());
        let clock = std::time::Instant::now();
        for _ in 0..100 {
            let next = gpu.blend(&tile, &colors)?;
            assert!(next == output);
        }
        eprintln!("100 sequential blends {:?}", clock.elapsed());
        // Distinct terrain and colors catch accidental reuse of in-flight buffers.
        let mut cases = Vec::new();
        for worker in 0..3 {
            let mut palette = colors;
            palette.fill(overlay.color(worker * 5000));
            let mut pixels = tile.clone();
            pixels[7] = 64 * (worker as u8 + 1);
            let expected = gpu.blend(&pixels, &palette)?;
            assert_eq!(expected[7], pixels[7]);
            cases.push((pixels, palette, expected));
        }
        let clock = std::time::Instant::now();
        std::thread::scope(|scope| {
            let jobs: Vec<_> = cases
                .iter()
                .map(|(pixels, palette, expected)| {
                    let gpu = &gpu;
                    scope.spawn(move || -> Result<()> {
                        for _ in 0..50 {
                            let mut next = pixels.clone();
                            gpu.blend_in_place(&mut next, palette)?;
                            assert!(&next == expected);
                        }
                        Ok(())
                    })
                })
                .collect();
            for job in jobs {
                job.join().unwrap()?;
            }
            Ok::<(), anyhow::Error>(())
        })?;
        eprintln!("150 blends from 3 workers {:?}", clock.elapsed());
        assert!(gpu.pool.lock().unwrap().len() <= MAX_SPARE);
        Ok(())
    }
}
