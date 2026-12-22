//! `BEN2` high-resolution decoder head on the GPU (`wgpu` compute / WGSL): accelerates
//! `insmask_head`, `shallow`, `upsample1`, `upsample2`, `output`, and the `1024 -> 512` average
//! pool using the workgroup-tiled implicit-GEMM `nn_conv.wgsl` kernel and `ben2_ops.wgsl`.
//!
//! Shares the dedicated compute device of [`crate::sam3`], respecting `LIGHTCRAFT_GPU`,
//! `LIGHTCRAFT_GPU_BACKEND`, and shutdown guards. Every failure returns `Err`, letting
//! `lightcraft-segment` fall back cleanly to its `candle` reference path.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use bytemuck::{Pod, Zeroable};
use lightcraft_segment::WeightReader;
use lightcraft_segment::ben2::{BEN2_INPUT, BEN2_MASK_SIDE, Ben2HeadAccel};
use wgpu::util::DeviceExt;

const TIMEOUT: Duration = Duration::from_secs(60);
const BM: u32 = 64;
const BN: u32 = 64;
const MAX_GROUPS_X: u32 = 65535;
/// Row-blocks per submission for 1024×1024 layers so each Metal/DX12 submission stays short.
const M_CHUNK: u32 = 4096;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct ConvParams {
    h: u32,
    w: u32,
    c0: u32,
    c1: u32,
    n: u32,
    npad: u32,
    k: u32,
    mode: u32,
    cout: u32,
    leaky: u32,
    alpha: f32,
    zero: u32,
    m_block: u32,
    _pad0: u32,
    _pad1: u32,
    _pad2: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct OpParams {
    a: u32,
    b: u32,
    c: u32,
    d: u32,
    e: u32,
    f: u32,
    _p0: u32,
    _p1: u32,
}

struct ConvWeights {
    wgt: wgpu::Buffer,
    bias: wgpu::Buffer,
    c_in_pad: u32,
    n_out: u32,
    npad: u32,
    bk: u32,
}

struct Ben2HeadGpu {
    device: &'static wgpu::Device,
    queue: &'static wgpu::Queue,
    conv_bgl: wgpu::BindGroupLayout,
    ops_bgl: wgpu::BindGroupLayout,
    conv_bk16: wgpu::ComputePipeline,
    conv_bk4: wgpu::ComputePipeline,
    nchw_to_nhwc: wgpu::ComputePipeline,
    inorm_mean_tile: wgpu::ComputePipeline,
    inorm_mean_reduce: wgpu::ComputePipeline,
    inorm_var_tile: wgpu::ComputePipeline,
    inorm_var_reduce: wgpu::ComputePipeline,
    inorm_gelu: wgpu::ComputePipeline,
    upsample_bilinear: wgpu::ComputePipeline,
    add_upsample_2x: wgpu::ComputePipeline,
    avg_pool2_ch0: wgpu::ComputePipeline,
    dummy: wgpu::Buffer,
    ins_c1: ConvWeights,
    ins_c2: ConvWeights,
    ins_c3: ConvWeights,
    shallow: ConvWeights,
    up1: ConvWeights,
    up2: ConvWeights,
    output: ConvWeights,
}

fn bgl_entry(binding: u32, ty: wgpu::BufferBindingType) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::COMPUTE,
        ty: wgpu::BindingType::Buffer { ty, has_dynamic_offset: false, min_binding_size: None },
        count: None,
    }
}

fn conv_source(bm: u32, bn: u32, bk: u32) -> String {
    include_str!("wgsl/nn_conv.wgsl")
        .replace("{{BM}}", &bm.to_string())
        .replace("{{BN}}", &bn.to_string())
        .replace("{{BK}}", &bk.to_string())
        .replace("{{B_VECS}}", &(bk * bn / 4).to_string())
}

fn make_pipeline(device: &wgpu::Device, layout: &wgpu::PipelineLayout, module: &wgpu::ShaderModule, entry: &str) -> wgpu::ComputePipeline {
    device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some(entry),
        layout: Some(layout),
        module,
        entry_point: Some(entry),
        compilation_options: Default::default(),
        cache: None,
    })
}

fn load_conv3x3(
    device: &wgpu::Device,
    reader: &WeightReader,
    prefix: &str,
    c_in_real: usize,
    c_in_pad: usize,
    c_out: usize,
    bk: u32,
) -> Result<ConvWeights, String> {
    let (w_shape, w_data) = reader.read(&format!("{prefix}.weight")).map_err(|e| format!("{prefix}.weight: {e}"))?;
    let (b_shape, b_data) = reader.read(&format!("{prefix}.bias")).map_err(|e| format!("{prefix}.bias: {e}"))?;
    if w_shape != [c_out, c_in_real, 3, 3] || b_shape != [c_out] {
        return Err(format!("{prefix}: unexpected shapes weight={w_shape:?} bias={b_shape:?}"));
    }
    let n_out = c_out.div_ceil(4) * 4;
    let npad = c_out.div_ceil(BN as usize) * BN as usize;
    let mut packed = vec![0.0f32; 9 * c_in_pad * npad];
    for co in 0..c_out {
        for ci in 0..c_in_real {
            for dy in 0..3 {
                for dx in 0..3 {
                    let tap = dy * 3 + dx;
                    let src = ((co * c_in_real + ci) * 3 + dy) * 3 + dx;
                    packed[(tap * c_in_pad + ci) * npad + co] = w_data[src];
                }
            }
        }
    }
    let mut bias = vec![0.0f32; npad];
    bias[..c_out].copy_from_slice(&b_data);

    let wgt = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some(prefix),
        contents: bytemuck::cast_slice(&packed),
        usage: wgpu::BufferUsages::STORAGE,
    });
    let bias = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some(prefix),
        contents: bytemuck::cast_slice(&bias),
        usage: wgpu::BufferUsages::STORAGE,
    });
    Ok(ConvWeights { wgt, bias, c_in_pad: c_in_pad as u32, n_out: n_out as u32, npad: npad as u32, bk })
}

fn storage_buf(device: &wgpu::Device, label: &str, floats: usize, copy_src: bool) -> wgpu::Buffer {
    let mut usage = wgpu::BufferUsages::STORAGE;
    if copy_src {
        usage |= wgpu::BufferUsages::COPY_SRC;
    }
    device.create_buffer(&wgpu::BufferDescriptor { label: Some(label), size: (floats.max(4) * 4) as u64, usage, mapped_at_creation: false })
}

fn grid_1d(total: u32) -> (u32, u32) {
    let groups = total.div_ceil(256).max(1);
    if groups <= MAX_GROUPS_X {
        (groups, 1)
    } else {
        let gy = groups.div_ceil(MAX_GROUPS_X);
        let gx = groups.div_ceil(gy);
        (gx, gy)
    }
}

/// Build a wgpu GPU accelerator for `BEN2`'s high-resolution decoder head from its model directory.
pub fn head_accel(dir: &Path) -> Result<Arc<dyn Ben2HeadAccel>, String> {
    let (device, queue, info, limits) = crate::sam3::device_queue()?;
    const NEED_BYTES: u64 = (BEN2_INPUT * BEN2_INPUT * 128 * 4) as u64;
    if limits.max_storage_buffers_per_shader_stage < 5 || limits.max_storage_buffer_binding_size < NEED_BYTES || limits.max_buffer_size < NEED_BYTES {
        return Err(format!(
            "{} limits too small for BEN2 head (storage_bufs={}, max_binding={} MiB)",
            info.name,
            limits.max_storage_buffers_per_shader_stage,
            limits.max_storage_buffer_binding_size >> 20
        ));
    }
    let reader = WeightReader::open_checkpoint(dir).map_err(|e| e.to_string())?;

    let conv_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("ben2-conv-bgl"),
        entries: &[
            bgl_entry(0, wgpu::BufferBindingType::Uniform),
            bgl_entry(1, wgpu::BufferBindingType::Storage { read_only: true }),
            bgl_entry(2, wgpu::BufferBindingType::Storage { read_only: true }),
            bgl_entry(3, wgpu::BufferBindingType::Storage { read_only: true }),
            bgl_entry(4, wgpu::BufferBindingType::Storage { read_only: true }),
            bgl_entry(5, wgpu::BufferBindingType::Storage { read_only: false }),
        ],
    });
    let conv_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("ben2-conv-pl"),
        bind_group_layouts: &[Some(&conv_bgl)],
        immediate_size: 0,
    });
    let m16 = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("ben2-conv-bk16"),
        source: wgpu::ShaderSource::Wgsl(conv_source(BM, BN, 16).into()),
    });
    let m4 = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("ben2-conv-bk4"),
        source: wgpu::ShaderSource::Wgsl(conv_source(BM, BN, 4).into()),
    });
    let conv_bk16 = make_pipeline(device, &conv_pl, &m16, "main");
    let conv_bk4 = make_pipeline(device, &conv_pl, &m4, "main");

    let ops_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("ben2-ops-bgl"),
        entries: &[
            bgl_entry(0, wgpu::BufferBindingType::Uniform),
            bgl_entry(1, wgpu::BufferBindingType::Storage { read_only: true }),
            bgl_entry(2, wgpu::BufferBindingType::Storage { read_only: true }),
            bgl_entry(3, wgpu::BufferBindingType::Storage { read_only: false }),
        ],
    });
    let ops_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("ben2-ops-pl"),
        bind_group_layouts: &[Some(&ops_bgl)],
        immediate_size: 0,
    });
    let ops_mod = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("ben2-ops"),
        source: wgpu::ShaderSource::Wgsl(include_str!("wgsl/ben2_ops.wgsl").into()),
    });

    let dummy = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("ben2-dummy"),
        contents: bytemuck::cast_slice(&[0.0f32; 4]),
        usage: wgpu::BufferUsages::STORAGE,
    });

    let ins_c1 = load_conv3x3(device, &reader, "insmask_head.0", 128, 128, 384, 16)?;
    let ins_c2 = load_conv3x3(device, &reader, "insmask_head.3", 384, 384, 384, 16)?;
    let ins_c3 = load_conv3x3(device, &reader, "insmask_head.6", 384, 384, 128, 16)?;
    let shallow = load_conv3x3(device, &reader, "shallow.0", 3, 4, 128, 4)?;
    let up1 = load_conv3x3(device, &reader, "upsample1.0", 128, 128, 128, 16)?;
    let up2 = load_conv3x3(device, &reader, "upsample2.0", 128, 128, 128, 16)?;
    let output = load_conv3x3(device, &reader, "output.0", 128, 128, 1, 16)?;

    log::info!("ben2: wgpu decoder head ready on {} ({:?})", info.name, info.backend);
    Ok(Arc::new(Ben2HeadGpu {
        device,
        queue,
        conv_bgl,
        ops_bgl,
        conv_bk16,
        conv_bk4,
        nchw_to_nhwc: make_pipeline(device, &ops_pl, &ops_mod, "nchw_to_nhwc"),
        inorm_mean_tile: make_pipeline(device, &ops_pl, &ops_mod, "inorm_mean_tile"),
        inorm_mean_reduce: make_pipeline(device, &ops_pl, &ops_mod, "inorm_mean_reduce"),
        inorm_var_tile: make_pipeline(device, &ops_pl, &ops_mod, "inorm_var_tile"),
        inorm_var_reduce: make_pipeline(device, &ops_pl, &ops_mod, "inorm_var_reduce"),
        inorm_gelu: make_pipeline(device, &ops_pl, &ops_mod, "inorm_gelu"),
        upsample_bilinear: make_pipeline(device, &ops_pl, &ops_mod, "upsample_bilinear"),
        add_upsample_2x: make_pipeline(device, &ops_pl, &ops_mod, "add_upsample_2x"),
        avg_pool2_ch0: make_pipeline(device, &ops_pl, &ops_mod, "avg_pool2_ch0"),
        dummy,
        ins_c1,
        ins_c2,
        ins_c3,
        shallow,
        up1,
        up2,
        output,
    }))
}

impl Ben2HeadGpu {
    fn dispatch_op(
        &self,
        enc: &mut wgpu::CommandEncoder,
        pipe: &wgpu::ComputePipeline,
        params: OpParams,
        buffers: [&wgpu::Buffer; 3],
        groups: (u32, u32),
    ) {
        let ubuf = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: None,
            contents: bytemuck::bytes_of(&params),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let bg = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &self.ops_bgl,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: ubuf.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: buffers[0].as_entire_binding() },
                wgpu::BindGroupEntry { binding: 2, resource: buffers[1].as_entire_binding() },
                wgpu::BindGroupEntry { binding: 3, resource: buffers[2].as_entire_binding() },
            ],
        });
        let mut pass = enc.begin_compute_pass(&Default::default());
        pass.set_pipeline(pipe);
        pass.set_bind_group(0, &bg, &[]);
        pass.dispatch_workgroups(groups.0, groups.1, 1);
    }

    fn run_inorm_gelu(&self, enc: &mut wgpu::CommandEncoder, buf: &wgpu::Buffer, stats: &wgpu::Buffer, partial: &wgpu::Buffer, hw: u32, c: u32) {
        const TILES: u32 = 64;
        let gx = c.div_ceil(128);
        let p = OpParams { a: hw, b: c, c: TILES, d: 0, e: 0, f: 0, _p0: 0, _p1: 0 };
        self.dispatch_op(enc, &self.inorm_mean_tile, p, [buf, &self.dummy, partial], (gx, TILES));
        self.dispatch_op(enc, &self.inorm_mean_reduce, p, [partial, &self.dummy, stats], (gx, 1));
        self.dispatch_op(enc, &self.inorm_var_tile, p, [buf, stats, partial], (gx, TILES));
        self.dispatch_op(enc, &self.inorm_var_reduce, p, [partial, &self.dummy, stats], (gx, 1));
        self.dispatch_op(enc, &self.inorm_gelu, p, [stats, &self.dummy, buf], grid_1d(hw * c));
    }

    fn run_conv(&self, w: &ConvWeights, h: u32, width: u32, src: &wgpu::Buffer, dst: &wgpu::Buffer) {
        let total_m = (h * width).div_ceil(BM);
        let gy = w.npad / BN;
        let pipe = if w.bk == 4 { &self.conv_bk4 } else { &self.conv_bk16 };
        let mut m_block = 0u32;
        while m_block < total_m {
            let chunk = (total_m - m_block).min(M_CHUNK);
            let params = ConvParams {
                h,
                w: width,
                c0: w.c_in_pad,
                c1: 0,
                n: w.n_out,
                npad: w.npad,
                k: 3,
                mode: 0,
                cout: w.n_out,
                leaky: 0,
                alpha: 0.0,
                zero: 0,
                m_block,
                _pad0: 0,
                _pad1: 0,
                _pad2: 0,
            };
            let ubuf = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: None,
                contents: bytemuck::bytes_of(&params),
                usage: wgpu::BufferUsages::UNIFORM,
            });
            let bg = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: None,
                layout: &self.conv_bgl,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: ubuf.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 1, resource: src.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 2, resource: self.dummy.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 3, resource: w.wgt.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 4, resource: w.bias.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 5, resource: dst.as_entire_binding() },
                ],
            });
            let mut enc = self.device.create_command_encoder(&Default::default());
            {
                let mut pass = enc.begin_compute_pass(&Default::default());
                pass.set_pipeline(pipe);
                pass.set_bind_group(0, &bg, &[]);
                pass.dispatch_workgroups(chunk, gy, 1);
            }
            self.queue.submit(Some(enc.finish()));
            m_block += chunk;
        }
    }

    fn read_floats(&self, src: &wgpu::Buffer, count: usize) -> Result<Vec<f32>, String> {
        let bytes = (count * 4) as u64;
        let staging = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ben2-readback"),
            size: bytes,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut enc = self.device.create_command_encoder(&Default::default());
        enc.copy_buffer_to_buffer(src, 0, &staging, 0, bytes);
        self.queue.submit(Some(enc.finish()));

        let slice = staging.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        let _ = self.device.poll(wgpu::PollType::Wait { submission_index: None, timeout: Some(TIMEOUT) });
        rx.recv_timeout(TIMEOUT).map_err(|_| "BEN2 GPU readback timed out".to_string())?.map_err(|e| format!("BEN2 GPU map failed: {e}"))?;
        let mapped = slice.get_mapped_range().map_err(|e| format!("BEN2 GPU map range failed: {e}"))?;
        let out: Vec<f32> = bytemuck::cast_slice(&mapped).to_vec();
        drop(mapped);
        staging.unmap();
        Ok(out)
    }
}

impl Ben2HeadAccel for Ben2HeadGpu {
    fn forward_head(&self, out_cat: &[f32], pixels: &[f32]) -> Result<Vec<f32>, String> {
        const S256: usize = 256;
        const S512: usize = BEN2_MASK_SIDE;
        const S1024: usize = BEN2_INPUT;
        if out_cat.len() != 128 * S256 * S256 || pixels.len() != 3 * S1024 * S1024 {
            return Err(format!("unexpected BEN2 head inputs: out_cat={}, pixels={}", out_cat.len(), pixels.len()));
        }

        let stats = storage_buf(self.device, "ben2-stats", 2 * 384, false);
        let partial = storage_buf(self.device, "ben2-partial", 64 * 384, false);

        // 1. Upload `out_cat` [128, 256, 256] NCHW -> NHWC [256, 256, 128]
        let out_cat_in = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("ben2-outcat-nchw"),
            contents: bytemuck::cast_slice(out_cat),
            usage: wgpu::BufferUsages::STORAGE,
        });
        let out_cat_nhwc = storage_buf(self.device, "ben2-outcat-nhwc", S256 * S256 * 128, false);
        let mut enc = self.device.create_command_encoder(&Default::default());
        self.dispatch_op(
            &mut enc,
            &self.nchw_to_nhwc,
            OpParams { a: S256 as u32, b: S256 as u32, c: 128, d: 128, e: 0, f: 0, _p0: 0, _p1: 0 },
            [&out_cat_in, &self.dummy, &out_cat_nhwc],
            grid_1d((S256 * S256 * 128) as u32),
        );
        self.queue.submit(Some(enc.finish()));
        drop(out_cat_in);

        // 2. insmask_head: 128 -> 384 (inorm+gelu) -> 384 (inorm+gelu) -> 128
        let h1 = storage_buf(self.device, "ben2-ins1", S256 * S256 * 384, false);
        self.run_conv(&self.ins_c1, S256 as u32, S256 as u32, &out_cat_nhwc, &h1);
        drop(out_cat_nhwc);
        let mut enc = self.device.create_command_encoder(&Default::default());
        self.run_inorm_gelu(&mut enc, &h1, &stats, &partial, (S256 * S256) as u32, 384);
        self.queue.submit(Some(enc.finish()));

        let h2 = storage_buf(self.device, "ben2-ins2", S256 * S256 * 384, false);
        self.run_conv(&self.ins_c2, S256 as u32, S256 as u32, &h1, &h2);
        drop(h1);
        let mut enc = self.device.create_command_encoder(&Default::default());
        self.run_inorm_gelu(&mut enc, &h2, &stats, &partial, (S256 * S256) as u32, 384);
        self.queue.submit(Some(enc.finish()));

        let h_ins = storage_buf(self.device, "ben2-ins3", S256 * S256 * 128, false);
        self.run_conv(&self.ins_c3, S256 as u32, S256 as u32, &h2, &h_ins);
        drop(h2);

        // 3. shallow: upload pixels [3, 1024, 1024] -> NHWC [1024, 1024, 4] -> conv3x3 -> [1024, 1024, 128]
        //    then downsample bilinear to 256² and 512² and release the 512 MB shallow buffer immediately.
        let pix_in = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("ben2-pix-nchw"),
            contents: bytemuck::cast_slice(pixels),
            usage: wgpu::BufferUsages::STORAGE,
        });
        let pix_nhwc = storage_buf(self.device, "ben2-pix-nhwc", S1024 * S1024 * 4, false);
        let mut enc = self.device.create_command_encoder(&Default::default());
        self.dispatch_op(
            &mut enc,
            &self.nchw_to_nhwc,
            OpParams { a: S1024 as u32, b: S1024 as u32, c: 3, d: 4, e: 0, f: 0, _p0: 0, _p1: 0 },
            [&pix_in, &self.dummy, &pix_nhwc],
            grid_1d((S1024 * S1024 * 4) as u32),
        );
        self.queue.submit(Some(enc.finish()));
        drop(pix_in);

        let shallow_1024 = storage_buf(self.device, "ben2-shallow-1024", S1024 * S1024 * 128, false);
        self.run_conv(&self.shallow, S1024 as u32, S1024 as u32, &pix_nhwc, &shallow_1024);
        drop(pix_nhwc);

        let shallow_256 = storage_buf(self.device, "ben2-shallow-256", S256 * S256 * 128, false);
        let shallow_512 = storage_buf(self.device, "ben2-shallow-512", S512 * S512 * 128, false);
        let mut enc = self.device.create_command_encoder(&Default::default());
        self.dispatch_op(
            &mut enc,
            &self.upsample_bilinear,
            OpParams { a: S1024 as u32, b: S1024 as u32, c: S256 as u32, d: S256 as u32, e: 128, f: 0, _p0: 0, _p1: 0 },
            [&shallow_1024, &self.dummy, &shallow_256],
            grid_1d((S256 * S256 * 128) as u32),
        );
        self.dispatch_op(
            &mut enc,
            &self.upsample_bilinear,
            OpParams { a: S1024 as u32, b: S1024 as u32, c: S512 as u32, d: S512 as u32, e: 128, f: 0, _p0: 0, _p1: 0 },
            [&shallow_1024, &self.dummy, &shallow_512],
            grid_1d((S512 * S512 * 128) as u32),
        );
        self.queue.submit(Some(enc.finish()));

        // 4. (h_ins + shallow_256).upsample_nearest2d(512) -> up1 (inorm+gelu)
        let fo_512_in = storage_buf(self.device, "ben2-fo-512-in", S512 * S512 * 128, false);
        let mut enc = self.device.create_command_encoder(&Default::default());
        self.dispatch_op(
            &mut enc,
            &self.add_upsample_2x,
            OpParams { a: S256 as u32, b: S256 as u32, c: 128, d: 0, e: 0, f: 0, _p0: 0, _p1: 0 },
            [&h_ins, &shallow_256, &fo_512_in],
            grid_1d((S512 * S512 * 128) as u32),
        );
        self.queue.submit(Some(enc.finish()));
        drop(h_ins);
        drop(shallow_256);

        let fo_512 = storage_buf(self.device, "ben2-fo-512", S512 * S512 * 128, false);
        self.run_conv(&self.up1, S512 as u32, S512 as u32, &fo_512_in, &fo_512);
        drop(fo_512_in);
        let mut enc = self.device.create_command_encoder(&Default::default());
        self.run_inorm_gelu(&mut enc, &fo_512, &stats, &partial, (S512 * S512) as u32, 128);
        self.queue.submit(Some(enc.finish()));

        // 5. Reuse `shallow_1024` buffer as `fo_1024_in = (fo_512 + shallow_512).upsample_nearest2d(1024)` -> up2 (inorm+gelu)
        let mut enc = self.device.create_command_encoder(&Default::default());
        self.dispatch_op(
            &mut enc,
            &self.add_upsample_2x,
            OpParams { a: S512 as u32, b: S512 as u32, c: 128, d: 0, e: 0, f: 0, _p0: 0, _p1: 0 },
            [&fo_512, &shallow_512, &shallow_1024],
            grid_1d((S1024 * S1024 * 128) as u32),
        );
        self.queue.submit(Some(enc.finish()));
        drop(fo_512);
        drop(shallow_512);

        let fo_1024 = storage_buf(self.device, "ben2-fo-1024", S1024 * S1024 * 128, false);
        self.run_conv(&self.up2, S1024 as u32, S1024 as u32, &shallow_1024, &fo_1024);
        drop(shallow_1024);
        let mut enc = self.device.create_command_encoder(&Default::default());
        self.run_inorm_gelu(&mut enc, &fo_1024, &stats, &partial, (S1024 * S1024) as u32, 128);
        self.queue.submit(Some(enc.finish()));

        // 6. output: 128 -> 1 (stride 4) at 1024² -> avg_pool2d(2) -> 512² readback
        let out_1024 = storage_buf(self.device, "ben2-out-1024", S1024 * S1024 * 4, false);
        self.run_conv(&self.output, S1024 as u32, S1024 as u32, &fo_1024, &out_1024);
        drop(fo_1024);

        let out_512 = storage_buf(self.device, "ben2-out-512", S512 * S512, true);
        let mut enc = self.device.create_command_encoder(&Default::default());
        self.dispatch_op(
            &mut enc,
            &self.avg_pool2_ch0,
            OpParams { a: S512 as u32, b: S512 as u32, c: 4, d: 0, e: 0, f: 0, _p0: 0, _p1: 0 },
            [&out_1024, &self.dummy, &out_512],
            grid_1d((S512 * S512) as u32),
        );
        self.queue.submit(Some(enc.finish()));
        drop(out_1024);

        self.read_floats(&out_512, S512 * S512)
    }
}
