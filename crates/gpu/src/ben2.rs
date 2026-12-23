//! Full `BEN2` (`PramaLLC/BEN2`, MIT) salient foreground segmentation on the GPU (`wgpu` compute /
//! WGSL): runs the entire network (`Swin-Base` 5-way batch backbone, `output1..5` projections,
//! `Mclm`, 4 × `Mcrm` + `conv1..4`, `insmask_head`, `shallow`, `upsample1`, `upsample2`, `output`,
//! and `1024 -> 512` average pool) on the shared compute device of [`crate::sam3`].
//!
//! Reuses `sam3`'s double-buffered tiled matrix product (`sam3_matmul.wgsl`, with `wgsl/ben2_conv.wgsl`
//! spliced in for 3 × 3 convolutions) and `layernorm`, alongside `wgsl/ben2_swin_attn.wgsl`,
//! `wgsl/ben2_sdpa.wgsl`, and `wgsl/ben2_ops.wgsl`. Every failure returns `Err`, letting
//! `lightcraft-segment` fall back cleanly to its `candle` reference path.

use std::path::Path;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use lightcraft_segment::WeightReader;
use lightcraft_segment::ben2::{BEN2_INPUT, BEN2_MASK_SIDE, Ben2Accel};
use wgpu::util::DeviceExt;

use crate::sam3::{Dev, Matmul, Tile, dev as sam3_dev, matmul_source_with, pipeline, upload};

const TIMEOUT: Duration = Duration::from_secs(120);
const MAX_GROUPS_X: u32 = 65_535;
const SWIN_WINDOW: usize = 12;
const SWIN_SHIFT: usize = 6;
const DEC_DIM: usize = 128;
const LN_EPS: f32 = 1e-5;
const SENTINEL_TENSOR: &str = "multifieldcrossatt.linear1.weight";
/// Register-blocked tile (`BM=128, BN=128, BK=8`, 12.29 KB workgroup mem <= 16 KB limit):
/// 64 accumulators per thread maximizes ALU/LDS ratio and cuts global weight/activation traffic 2×.
const BEN2_TILE: Tile = Tile { rows: 8, cols: 8, bk: 8 };
/// Maximum query rows materialized per chunk during `Mclm`/`Mcrm` chunked-GEMM SDPA
/// (`2048 × 5376 × 4 B = 42 MiB` score scratch buffer).
const SDPA_Q_CHUNK: usize = 2048;

// ---------------------------------------------------------------------------------------------------------------------
// compiled BEN2 kernels (shared across loads)

struct Ben2Kernels {
    mm: Matmul,
    conv: Matmul,
    swin_attn: wgpu::ComputePipeline,
    transpose_2d: wgpu::ComputePipeline,
    softmax_scale_rows: wgpu::ComputePipeline,
    patch_im2col: wgpu::ComputePipeline,
    nchw_to_nhwc: wgpu::ComputePipeline,
    swin_win_part: wgpu::ComputePipeline,
    swin_win_unpart_add: wgpu::ComputePipeline,
    swin_patch_merge: wgpu::ComputePipeline,
    inorm_mean_tile: wgpu::ComputePipeline,
    inorm_mean_reduce: wgpu::ComputePipeline,
    inorm_var_tile: wgpu::ComputePipeline,
    inorm_var_reduce: wgpu::ComputePipeline,
    inorm_gelu: wgpu::ComputePipeline,
    add_elem: wgpu::ComputePipeline,
    mclm_pool: wgpu::ComputePipeline,
    mclm_split_glb: wgpu::ComputePipeline,
    mcrm_sal_sigmoid: wgpu::ComputePipeline,
    mcrm_gate_loc: wgpu::ComputePipeline,
    mcrm_pool: wgpu::ComputePipeline,
    mcrm_merge_glb: wgpu::ComputePipeline,
    upsample_bilinear: wgpu::ComputePipeline,
    stitch_add_upsample_glb: wgpu::ComputePipeline,
    add_upsample_2x: wgpu::ComputePipeline,
    avg_pool2_ch0: wgpu::ComputePipeline,
}

static KERNELS: OnceLock<Result<Ben2Kernels, String>> = OnceLock::new();

fn ben2_kernels(dev: &'static Dev) -> Result<&'static Ben2Kernels, String> {
    KERNELS
        .get_or_init(|| {
            let validation = dev.device.push_error_scope(wgpu::ErrorFilter::Validation);
            let pipe = |label: &str, src: &str, entry: &str| pipeline(&dev.device, &dev.pipeline_layout, label, src, entry);
            let mm_src = matmul_source_with(BEN2_TILE, false, None);
            let conv_src = matmul_source_with(BEN2_TILE, false, Some(include_str!("wgsl/ben2_conv.wgsl")));
            let ops_mod = dev.device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("ben2 ops"),
                source: wgpu::ShaderSource::Wgsl(include_str!("wgsl/ben2_ops.wgsl").into()),
            });
            let op = |entry: &str| {
                dev.device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                    label: Some(entry),
                    layout: Some(&dev.pipeline_layout),
                    module: &ops_mod,
                    entry_point: Some(entry),
                    compilation_options: wgpu::PipelineCompilationOptions { zero_initialize_workgroup_memory: false, ..Default::default() },
                    cache: None,
                })
            };
            let k = Ben2Kernels {
                mm: Matmul { pipeline: pipe("ben2 matmul", &mm_src, "main"), tile: BEN2_TILE },
                conv: Matmul { pipeline: pipe("ben2 conv3x3", &conv_src, "main"), tile: BEN2_TILE },
                swin_attn: pipe("ben2 swin attn", include_str!("wgsl/ben2_swin_attn.wgsl"), "main"),
                transpose_2d: op("transpose_2d"),
                softmax_scale_rows: op("softmax_scale_rows"),
                patch_im2col: op("ben2_patch_im2col"),
                nchw_to_nhwc: op("nchw_to_nhwc"),
                swin_win_part: op("swin_win_part"),
                swin_win_unpart_add: op("swin_win_unpart_add"),
                swin_patch_merge: op("swin_patch_merge"),
                inorm_mean_tile: op("inorm_mean_tile"),
                inorm_mean_reduce: op("inorm_mean_reduce"),
                inorm_var_tile: op("inorm_var_tile"),
                inorm_var_reduce: op("inorm_var_reduce"),
                inorm_gelu: op("inorm_gelu"),
                add_elem: op("add_elem"),
                mclm_pool: op("mclm_pool"),
                mclm_split_glb: op("mclm_split_glb"),
                mcrm_sal_sigmoid: op("mcrm_sal_sigmoid"),
                mcrm_gate_loc: op("mcrm_gate_loc"),
                mcrm_pool: op("mcrm_pool"),
                mcrm_merge_glb: op("mcrm_merge_glb"),
                upsample_bilinear: op("upsample_bilinear"),
                stitch_add_upsample_glb: op("stitch_add_upsample_glb"),
                add_upsample_2x: op("add_upsample_2x"),
                avg_pool2_ch0: op("avg_pool2_ch0"),
            };
            if let Some(e) = pollster::block_on(validation.pop()) {
                return Err(format!("{}: BEN2 kernels did not compile ({e})", dev.info.name));
            }
            Ok(k)
        })
        .as_ref()
        .map_err(Clone::clone)
}

// ---------------------------------------------------------------------------------------------------------------------
// weights

struct LinearW {
    w: wgpu::Buffer,
    b: wgpu::Buffer,
    n: usize,
    k: usize,
}

struct NormW {
    g: wgpu::Buffer,
    b: wgpu::Buffer,
    dim: usize,
}

struct Conv3W {
    w: wgpu::Buffer,
    b: wgpu::Buffer,
    c_in_pad: usize,
    c_out: usize,
}

struct MhaW {
    wq: LinearW,
    wk: LinearW,
    wv: LinearW,
    out_proj: LinearW,
}

struct SwinBlockW {
    norm1: NormW,
    qkv: LinearW,
    rel_bias: wgpu::Buffer,
    proj: LinearW,
    norm2: NormW,
    fc1: LinearW,
    fc2: LinearW,
    shifted: bool,
}

struct PatchMergeW {
    norm: NormW,
    reduction: LinearW,
}

struct SwinStageW {
    dim: usize,
    heads: usize,
    hw: usize,
    n_win: usize,
    blocks: Vec<SwinBlockW>,
    norm: NormW,
    downsample: Option<PatchMergeW>,
    attn_mask: wgpu::Buffer,
}

struct MclmW {
    attn: Vec<MhaW>,
    lin1: LinearW,
    lin2: LinearW,
    lin3: LinearW,
    lin4: LinearW,
    norm1: NormW,
    norm2: NormW,
    g_pos: wgpu::Buffer,
    p_pos: wgpu::Buffer,
}

struct McrmW {
    attn: Vec<MhaW>,
    lin3: LinearW,
    lin4: LinearW,
    norm1: NormW,
    norm2: NormW,
    sal_w: wgpu::Buffer,
    sal_b: wgpu::Buffer,
}

struct Loader<'a> {
    dev: &'static Dev,
    reader: &'a WeightReader,
    zeros_1024: wgpu::Buffer,
    rel_idx: Vec<usize>,
}

impl<'a> Loader<'a> {
    fn read(&self, name: &str, expected: &[usize]) -> Result<Vec<f32>, String> {
        let (shape, data) = self.reader.read(name).map_err(|e| format!("{name}: {e}"))?;
        if shape != expected {
            return Err(format!("{name}: shape {shape:?}, expected {expected:?}"));
        }
        Ok(data)
    }

    fn linear(&self, prefix: &str, k: usize, n: usize) -> Result<LinearW, String> {
        let w = self.read(&format!("{prefix}.weight"), &[n, k])?;
        let b = self.read(&format!("{prefix}.bias"), &[n])?;
        Ok(LinearW { w: upload(self.dev, prefix, &w), b: upload(self.dev, prefix, &b), n, k })
    }

    fn linear_no_bias(&self, prefix: &str, k: usize, n: usize) -> Result<LinearW, String> {
        let w = self.read(&format!("{prefix}.weight"), &[n, k])?;
        Ok(LinearW { w: upload(self.dev, prefix, &w), b: self.zeros_1024.clone(), n, k })
    }

    fn norm(&self, prefix: &str, dim: usize) -> Result<NormW, String> {
        let g = self.read(&format!("{prefix}.weight"), &[dim])?;
        let b = self.read(&format!("{prefix}.bias"), &[dim])?;
        Ok(NormW { g: upload(self.dev, prefix, &g), b: upload(self.dev, prefix, &b), dim })
    }

    fn conv3(&self, prefix: &str, c_in_real: usize, c_in_pad: usize, c_out: usize) -> Result<Conv3W, String> {
        let w_data = self.read(&format!("{prefix}.weight"), &[c_out, c_in_real, 3, 3])?;
        let b_data = self.read(&format!("{prefix}.bias"), &[c_out])?;
        let mut packed = vec![0.0f32; c_out * 9 * c_in_pad];
        for co in 0..c_out {
            for ci in 0..c_in_real {
                for tap in 0..9 {
                    let src = (co * c_in_real + ci) * 9 + tap;
                    packed[(co * 9 + tap) * c_in_pad + ci] = w_data[src];
                }
            }
        }
        Ok(Conv3W { w: upload(self.dev, prefix, &packed), b: upload(self.dev, prefix, &b_data), c_in_pad, c_out })
    }

    fn mha(&self, prefix: &str) -> Result<MhaW, String> {
        let iw = self.read(&format!("{prefix}.in_proj_weight"), &[DEC_DIM * 3, DEC_DIM])?;
        let ib = self.read(&format!("{prefix}.in_proj_bias"), &[DEC_DIM * 3])?;
        let slice = |row: usize| -> LinearW {
            let ws = &iw[row * DEC_DIM * DEC_DIM..(row + 1) * DEC_DIM * DEC_DIM];
            let bs = &ib[row * DEC_DIM..(row + 1) * DEC_DIM];
            LinearW { w: upload(self.dev, prefix, ws), b: upload(self.dev, prefix, bs), n: DEC_DIM, k: DEC_DIM }
        };
        Ok(MhaW { wq: slice(0), wk: slice(1), wv: slice(2), out_proj: self.linear(&format!("{prefix}.out_proj"), DEC_DIM, DEC_DIM)? })
    }

    fn swin_block(&self, prefix: &str, dim: usize, heads: usize, shifted: bool) -> Result<SwinBlockW, String> {
        let n = SWIN_WINDOW * SWIN_WINDOW;
        let span = 2 * SWIN_WINDOW - 1;
        let table = self.read(&format!("{prefix}.attn.relative_position_bias_table"), &[span * span, heads])?;
        let mut rb = vec![0.0f32; heads * n * n];
        for (pos, &t_idx) in self.rel_idx.iter().enumerate() {
            for h in 0..heads {
                rb[h * n * n + pos] = table[t_idx * heads + h];
            }
        }
        Ok(SwinBlockW {
            norm1: self.norm(&format!("{prefix}.norm1"), dim)?,
            qkv: self.linear(&format!("{prefix}.attn.qkv"), dim, dim * 3)?,
            rel_bias: upload(self.dev, "ben2-rel-bias", &rb),
            proj: self.linear(&format!("{prefix}.attn.proj"), dim, dim)?,
            norm2: self.norm(&format!("{prefix}.norm2"), dim)?,
            fc1: self.linear(&format!("{prefix}.mlp.fc1"), dim, dim * 4)?,
            fc2: self.linear(&format!("{prefix}.mlp.fc2"), dim * 4, dim)?,
            shifted,
        })
    }
}

fn swin_rel_pos_index() -> Vec<usize> {
    let n = SWIN_WINDOW * SWIN_WINDOW;
    let span = 2 * SWIN_WINDOW - 1;
    let mut idx = Vec::with_capacity(n * n);
    for r1 in 0..SWIN_WINDOW {
        for c1 in 0..SWIN_WINDOW {
            for r2 in 0..SWIN_WINDOW {
                for c2 in 0..SWIN_WINDOW {
                    let dr = (r1 as isize - r2 as isize + (SWIN_WINDOW as isize - 1)) as usize;
                    let dc = (c1 as isize - c2 as isize + (SWIN_WINDOW as isize - 1)) as usize;
                    idx.push(dr * span + dc);
                }
            }
        }
    }
    idx
}

fn swin_attn_mask(h: usize, w: usize) -> (usize, Vec<f32>) {
    let hp = h.div_ceil(SWIN_WINDOW) * SWIN_WINDOW;
    let wp = w.div_ceil(SWIN_WINDOW) * SWIN_WINDOW;
    let mut img_mask = vec![0i32; hp * wp];
    let slices = |len: usize| [(0, len - SWIN_WINDOW), (len - SWIN_WINDOW, len - SWIN_SHIFT), (len - SWIN_SHIFT, len)];
    let mut cnt = 0i32;
    for (y0, y1) in slices(hp) {
        for (x0, x1) in slices(wp) {
            for y in y0..y1 {
                for x in x0..x1 {
                    img_mask[y * wp + x] = cnt;
                }
            }
            cnt += 1;
        }
    }
    let (nh, nw) = (hp / SWIN_WINDOW, wp / SWIN_WINDOW);
    let n_win = nh * nw;
    let n2 = SWIN_WINDOW * SWIN_WINDOW;
    let mut out = vec![0.0f32; n_win * n2 * n2];
    for wy in 0..nh {
        for wx in 0..nw {
            let wi = wy * nw + wx;
            let mut win = [0i32; SWIN_WINDOW * SWIN_WINDOW];
            for dy in 0..SWIN_WINDOW {
                for dx in 0..SWIN_WINDOW {
                    win[dy * SWIN_WINDOW + dx] = img_mask[(wy * SWIN_WINDOW + dy) * wp + (wx * SWIN_WINDOW + dx)];
                }
            }
            for i in 0..n2 {
                for j in 0..n2 {
                    if win[i] != win[j] {
                        out[(wi * n2 + i) * n2 + j] = -100.0;
                    }
                }
            }
        }
    }
    (n_win, out)
}

fn sine_pos_rows(h: usize, w: usize, feats: usize) -> Vec<f32> {
    let scale = 2.0 * std::f64::consts::PI;
    let dim_t: Vec<f64> = (0..feats).map(|i| 10000f64.powf(2.0 * (i / 2) as f64 / feats as f64)).collect();
    let c = 2 * feats;
    let mut out = vec![0.0f32; h * w * c];
    for y in 0..h {
        let ye = (y as f64 + 0.5) / (h as f64 + 1e-6) * scale;
        for x in 0..w {
            let xe = (x as f64 + 0.5) / (w as f64 + 1e-6) * scale;
            let row = (y * w + x) * c;
            for (i, d) in dim_t.iter().enumerate() {
                let (py, px) = (ye / d, xe / d);
                let (vy, vx) = if i % 2 == 0 { (py.sin(), px.sin()) } else { (py.cos(), px.cos()) };
                out[row + i] = vy as f32;
                out[row + feats + i] = vx as f32;
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------------------------------------------------
// GPU model

struct Ben2Gpu {
    dev: &'static Dev,
    k: &'static Ben2Kernels,
    zeros_sdpa: wgpu::Buffer,
    patch_proj: LinearW,
    patch_norm: NormW,
    stages: Vec<SwinStageW>,
    out_projs: Vec<Conv3W>,
    mclm: MclmW,
    decs: Vec<McrmW>,
    convs: Vec<Conv3W>,
    ins_c1: Conv3W,
    ins_c2: Conv3W,
    ins_c3: Conv3W,
    shallow: Conv3W,
    up1: Conv3W,
    up2: Conv3W,
    output: Conv3W,
}

/// Build a full-model `wgpu` GPU accelerator for `BEN2` from its model directory.
pub fn accel(dir: &Path) -> Result<Arc<dyn Ben2Accel>, String> {
    let dev = sam3_dev()?;
    const NEED_BYTES: u64 = (BEN2_INPUT * BEN2_INPUT * DEC_DIM * 4) as u64;
    if dev.limits.max_storage_buffers_per_shader_stage < 4
        || dev.limits.max_storage_buffer_binding_size < NEED_BYTES
        || dev.limits.max_buffer_size < NEED_BYTES
    {
        return Err(format!(
            "{} limits too small for BEN2 (storage_bufs={}, max_binding={} MiB)",
            dev.info.name,
            dev.limits.max_storage_buffers_per_shader_stage,
            dev.limits.max_storage_buffer_binding_size >> 20
        ));
    }
    let k = ben2_kernels(dev)?;
    let reader = WeightReader::open_checkpoint(dir).map_err(|e| e.to_string())?;
    if reader.shape(SENTINEL_TENSOR).is_none() {
        return Err(format!("{} is not a BEN2 checkpoint (missing `{SENTINEL_TENSOR}`)", dir.display()));
    }

    let zeros_1024 = upload(dev, "ben2-zeros-1024", &[0.0f32; 1024]);
    let zeros_sdpa = upload(dev, "ben2-zeros-sdpa", &vec![0.0f32; 5376]);
    let loader = Loader { dev, reader: &reader, zeros_1024, rel_idx: swin_rel_pos_index() };

    // Patch embed: [128, 3, 4, 4] -> [128, 48] linear
    let pe_w = loader.read("backbone.patch_embed.proj.weight", &[DEC_DIM, 3, 4, 4])?;
    let pe_b = loader.read("backbone.patch_embed.proj.bias", &[DEC_DIM])?;
    let patch_proj = LinearW { w: upload(dev, "patch_embed.proj", &pe_w), b: upload(dev, "patch_embed.proj.bias", &pe_b), n: DEC_DIM, k: 48 };
    let patch_norm = loader.norm("backbone.patch_embed.norm", DEC_DIM)?;

    // 4 Swin stages
    let specs: [(usize, usize, usize, usize, bool); 4] =
        [(128, 2, 4, 128, true), (256, 2, 8, 64, true), (512, 18, 16, 32, true), (1024, 2, 32, 16, false)];
    let mut stages = Vec::with_capacity(4);
    for (si, (dim, depth, heads, hw, has_down)) in specs.into_iter().enumerate() {
        let mut blocks = Vec::with_capacity(depth);
        for bi in 0..depth {
            blocks.push(loader.swin_block(&format!("backbone.layers.{si}.blocks.{bi}"), dim, heads, bi % 2 == 1)?);
        }
        let downsample = if has_down {
            Some(PatchMergeW {
                norm: loader.norm(&format!("backbone.layers.{si}.downsample.norm"), 4 * dim)?,
                reduction: loader.linear_no_bias(&format!("backbone.layers.{si}.downsample.reduction"), 4 * dim, 2 * dim)?,
            })
        } else {
            None
        };
        let norm = loader.norm(&format!("backbone.norm{si}"), dim)?;
        let (n_win, mask_data) = swin_attn_mask(hw, hw);
        let attn_mask = upload(dev, "ben2-swin-mask", &mask_data);
        stages.push(SwinStageW { dim, heads, hw, n_win, blocks, norm, downsample, attn_mask });
    }

    let out_projs = vec![
        loader.conv3("output1.0", 128, 128, DEC_DIM)?,
        loader.conv3("output2.0", 128, 128, DEC_DIM)?,
        loader.conv3("output3.0", 256, 256, DEC_DIM)?,
        loader.conv3("output4.0", 512, 512, DEC_DIM)?,
        loader.conv3("output5.0", 1024, 1024, DEC_DIM)?,
    ];

    let mclm = {
        let p = "multifieldcrossatt";
        let attn = (0..5).map(|i| loader.mha(&format!("{p}.attention.{i}"))).collect::<Result<Vec<_>, _>>()?;
        let mut p_pos_vec = sine_pos_rows(16, 16, DEC_DIM / 2);
        p_pos_vec.extend(sine_pos_rows(4, 4, DEC_DIM / 2));
        p_pos_vec.extend(sine_pos_rows(2, 2, DEC_DIM / 2));
        let g_pos_vec = sine_pos_rows(16, 16, DEC_DIM / 2);
        MclmW {
            attn,
            lin1: loader.linear(&format!("{p}.linear1"), DEC_DIM, DEC_DIM * 2)?,
            lin2: loader.linear(&format!("{p}.linear2"), DEC_DIM * 2, DEC_DIM)?,
            lin3: loader.linear(&format!("{p}.linear3"), DEC_DIM, DEC_DIM * 2)?,
            lin4: loader.linear(&format!("{p}.linear4"), DEC_DIM * 2, DEC_DIM)?,
            norm1: loader.norm(&format!("{p}.norm1"), DEC_DIM)?,
            norm2: loader.norm(&format!("{p}.norm2"), DEC_DIM)?,
            g_pos: upload(dev, "ben2-gpos", &g_pos_vec),
            p_pos: upload(dev, "ben2-ppos", &p_pos_vec),
        }
    };

    let decs = (1..=4)
        .map(|i| {
            let p = format!("dec_blk{i}");
            let attn = (0..4).map(|j| loader.mha(&format!("{p}.attention.{j}"))).collect::<Result<Vec<_>, _>>()?;
            let sal_w = loader.read(&format!("{p}.sal_conv.weight"), &[1, DEC_DIM, 1, 1])?;
            let sal_b = loader.read(&format!("{p}.sal_conv.bias"), &[1])?;
            Ok(McrmW {
                attn,
                lin3: loader.linear(&format!("{p}.linear3"), DEC_DIM, DEC_DIM * 2)?,
                lin4: loader.linear(&format!("{p}.linear4"), DEC_DIM * 2, DEC_DIM)?,
                norm1: loader.norm(&format!("{p}.norm1"), DEC_DIM)?,
                norm2: loader.norm(&format!("{p}.norm2"), DEC_DIM)?,
                sal_w: upload(dev, "ben2-sal-w", &sal_w),
                sal_b: upload(dev, "ben2-sal-b", &sal_b),
            })
        })
        .collect::<Result<Vec<_>, String>>()?;

    let convs = (1..=4).map(|i| loader.conv3(&format!("conv{i}.0"), DEC_DIM, DEC_DIM, DEC_DIM)).collect::<Result<Vec<_>, _>>()?;

    let ins_c1 = loader.conv3("insmask_head.0", DEC_DIM, DEC_DIM, 384)?;
    let ins_c2 = loader.conv3("insmask_head.3", 384, 384, 384)?;
    let ins_c3 = loader.conv3("insmask_head.6", 384, 384, DEC_DIM)?;
    let shallow = loader.conv3("shallow.0", 3, 4, DEC_DIM)?;
    let up1 = loader.conv3("upsample1.0", DEC_DIM, DEC_DIM, DEC_DIM)?;
    let up2 = loader.conv3("upsample2.0", DEC_DIM, DEC_DIM, DEC_DIM)?;
    let output = loader.conv3("output.0", DEC_DIM, DEC_DIM, 1)?;

    log::info!("ben2: full wgpu model ready on {} ({:?})", dev.info.name, dev.info.backend);
    Ok(Arc::new(Ben2Gpu {
        dev,
        k,
        zeros_sdpa,
        patch_proj,
        patch_norm,
        stages,
        out_projs,
        mclm,
        decs,
        convs,
        ins_c1,
        ins_c2,
        ins_c3,
        shallow,
        up1,
        up2,
        output,
    }))
}

// ---------------------------------------------------------------------------------------------------------------------
// dispatch helpers

#[derive(Clone, Copy)]
struct Slice<'a> {
    buf: &'a wgpu::Buffer,
    offset: u64,
    size: Option<u64>,
}

impl<'a> Slice<'a> {
    fn full(buf: &'a wgpu::Buffer) -> Self {
        Self { buf, offset: 0, size: None }
    }

    fn floats(buf: &'a wgpu::Buffer, start_f32: usize, len_f32: usize) -> Self {
        Self { buf, offset: (start_f32 * 4) as u64, size: Some((len_f32 * 4) as u64) }
    }

    fn binding(self) -> wgpu::BindingResource<'a> {
        wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer: self.buf, offset: self.offset, size: self.size.and_then(wgpu::BufferSize::new) })
    }
}

fn storage_buf(device: &wgpu::Device, label: &str, floats: usize) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size: (floats.max(4) * 4) as u64,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    })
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

fn grid_rows(rows: u32) -> (u32, u32) {
    let r = rows.max(1);
    if r <= MAX_GROUPS_X {
        (r, 1)
    } else {
        let gy = r.div_ceil(MAX_GROUPS_X);
        let gx = r.div_ceil(gy);
        (gx, gy)
    }
}

impl Ben2Gpu {
    fn dispatch(&self, enc: &mut wgpu::CommandEncoder, pipe: &wgpu::ComputePipeline, params: [u32; 8], bufs: [Slice<'_>; 4], groups: [u32; 3]) {
        let ubuf = self.dev.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: None,
            contents: bytemuck::cast_slice(&params),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let bg = self.dev.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &self.dev.layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: ubuf.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: bufs[0].binding() },
                wgpu::BindGroupEntry { binding: 2, resource: bufs[1].binding() },
                wgpu::BindGroupEntry { binding: 3, resource: bufs[2].binding() },
                wgpu::BindGroupEntry { binding: 4, resource: bufs[3].binding() },
            ],
        });
        let mut pass = enc.begin_compute_pass(&Default::default());
        pass.set_pipeline(pipe);
        pass.set_bind_group(0, &bg, &[]);
        pass.dispatch_workgroups(groups[0], groups[1], groups[2]);
    }

    fn flush(&self, enc: wgpu::CommandEncoder) {
        self.dev.queue.submit(Some(enc.finish()));
    }

    fn run_linear(&self, enc: &mut wgpu::CommandEncoder, xy: [Slice<'_>; 2], w: &LinearW, m: usize, gelu: bool, residual: bool) {
        let [x, y] = xy;
        let mm = &self.k.mm;
        let params = [m as u32, w.n as u32, w.k as u32, 1, u32::from(gelu), u32::from(residual), 0, 0];
        let groups = [w.n.div_ceil(mm.tile.bn()) as u32, m.div_ceil(mm.tile.bm()) as u32, 1];
        self.dispatch(enc, &mm.pipeline, params, [x, Slice::full(&w.w), Slice::full(&w.b), y], groups);
    }

    fn run_conv3(&self, enc: &mut wgpu::CommandEncoder, x: &wgpu::Buffer, w: &Conv3W, y: &wgpu::Buffer, batch: usize, side: usize) {
        let mm = &self.k.conv;
        let m = batch * side * side;
        let k = 9 * w.c_in_pad;
        let side_shift = side.trailing_zeros();
        let params = [m as u32, w.c_out as u32, k as u32, 1, 0, 0, side as u32, side_shift];
        let groups = [w.c_out.div_ceil(mm.tile.bn()) as u32, m.div_ceil(mm.tile.bm()) as u32, 1];
        self.dispatch(enc, &mm.pipeline, params, [Slice::full(x), Slice::full(&w.w), Slice::full(&w.b), Slice::full(y)], groups);
    }

    fn run_ln(&self, enc: &mut wgpu::CommandEncoder, x: Slice<'_>, norm: &NormW, y: Slice<'_>, rows: usize) {
        let (gx, gy) = grid_rows(rows as u32);
        let params = [rows as u32, norm.dim as u32, 0, 0, LN_EPS.to_bits(), 0, rows as u32, gx];
        self.dispatch(enc, &self.dev.k.layernorm, params, [x, Slice::full(&norm.g), Slice::full(&norm.b), y], [gx, gy, 1]);
    }

    fn run_inorm_gelu(&self, enc: &mut wgpu::CommandEncoder, bufs: [&wgpu::Buffer; 3], shape: (u32, u32, u32)) {
        let [buf, stats, partial] = bufs;
        let (batch, hw, c) = shape;
        let tiles = hw.div_ceil(16).clamp(1, 64);
        let gx = c.div_ceil(128);
        let p = [hw, c, tiles, batch, 0, 0, 0, 0];
        let d = Slice::full(&self.dev.dummy);
        self.dispatch(enc, &self.k.inorm_mean_tile, p, [Slice::full(buf), d, d, Slice::full(partial)], [gx, tiles, batch]);
        self.dispatch(enc, &self.k.inorm_mean_reduce, p, [Slice::full(partial), d, d, Slice::full(stats)], [gx, 1, batch]);
        self.dispatch(enc, &self.k.inorm_var_tile, p, [Slice::full(buf), Slice::full(stats), d, Slice::full(partial)], [gx, tiles, batch]);
        self.dispatch(enc, &self.k.inorm_var_reduce, p, [Slice::full(partial), d, d, Slice::full(stats)], [gx, 1, batch]);
        let (ix, iy) = grid_1d(batch * hw * c);
        self.dispatch(enc, &self.k.inorm_gelu, p, [Slice::full(stats), d, d, Slice::full(buf)], [ix, iy, 1]);
    }

    fn run_cbr(&self, w: &Conv3W, bufs: [&wgpu::Buffer; 4], batch: usize, side: usize) {
        let [src, dst, stats, partial] = bufs;
        let mut enc = self.dev.device.create_command_encoder(&Default::default());
        self.run_conv3(&mut enc, src, w, dst, batch, side);
        self.run_inorm_gelu(&mut enc, [dst, stats, partial], (batch as u32, (side * side) as u32, w.c_out as u32));
        self.flush(enc);
    }

    fn run_matmul_raw(&self, enc: &mut wgpu::CommandEncoder, bufs: [Slice<'_>; 4], mnk: (usize, usize, usize)) {
        let mm = &self.k.mm;
        let (m, n, k) = mnk;
        let params = [m as u32, n as u32, k as u32, 1, 0, 0, 0, 0];
        let groups = [n.div_ceil(mm.tile.bn()) as u32, m.div_ceil(mm.tile.bm()) as u32, 1];
        self.dispatch(enc, &mm.pipeline, params, bufs, groups);
    }

    fn run_mha(
        &self,
        enc: &mut wgpu::CommandEncoder,
        mha: &MhaW,
        io: [Slice<'_>; 4], // [q_in, k_in, v_in, out]
        lens: (usize, usize),
        residual: bool,
        scratch: &[&wgpu::Buffer; 6], // [qp, kp, vp, vt, scores, attn_o]
    ) {
        let [q_in, k_in, v_in, out] = io;
        let (lq, lk) = lens;
        let d = Slice::full(&self.dev.dummy);
        self.run_linear(enc, [q_in, Slice::floats(scratch[0], 0, lq * DEC_DIM)], &mha.wq, lq, false, false);
        self.run_linear(enc, [k_in, Slice::floats(scratch[1], 0, lk * DEC_DIM)], &mha.wk, lk, false, false);
        self.run_linear(enc, [v_in, Slice::floats(scratch[2], 0, lk * DEC_DIM)], &mha.wv, lk, false, false);

        // Transpose V [Lk, 128] -> V_T [128, Lk] so P [q_chunk, Lk] · V_Tᵀ [Lk, 128] is a standard GEMM!
        let (tx, ty) = grid_1d((lk * DEC_DIM) as u32);
        self.dispatch(
            enc,
            &self.k.transpose_2d,
            [lk as u32, DEC_DIM as u32, 0, 0, 0, 0, 0, 0],
            [Slice::floats(scratch[2], 0, lk * DEC_DIM), d, d, Slice::floats(scratch[3], 0, lk * DEC_DIM)],
            [tx, ty, 1],
        );

        let scale: f32 = (DEC_DIM as f32).sqrt().recip();
        let k_slice = Slice::floats(scratch[1], 0, lk * DEC_DIM);
        let vt_slice = Slice::floats(scratch[3], 0, lk * DEC_DIM);
        let z_bias = Slice::full(&self.zeros_sdpa);

        let mut q0 = 0usize;
        while q0 < lq {
            let qn = (lq - q0).min(SDPA_Q_CHUNK);
            let q_chunk = Slice::floats(scratch[0], q0 * DEC_DIM, qn * DEC_DIM);
            let s_chunk = Slice::floats(scratch[4], 0, qn * lk);
            let o_chunk = Slice::floats(scratch[5], q0 * DEC_DIM, qn * DEC_DIM);
            self.run_matmul_raw(enc, [q_chunk, k_slice, z_bias, s_chunk], (qn, lk, DEC_DIM));
            let (sx, sy) = grid_rows(qn as u32);
            self.dispatch(enc, &self.k.softmax_scale_rows, [qn as u32, lk as u32, scale.to_bits(), sx, 0, 0, 0, 0], [d, d, d, s_chunk], [sx, sy, 1]);
            self.run_matmul_raw(enc, [s_chunk, vt_slice, z_bias, o_chunk], (qn, DEC_DIM, lk));
            q0 += qn;
        }

        self.run_linear(enc, [Slice::floats(scratch[5], 0, lq * DEC_DIM), out], &mha.out_proj, lq, false, residual);
    }

    fn run_mclm(&self, e5: &wgpu::Buffer) -> wgpu::Buffer {
        const HW: usize = 16 * 16;
        const L_POOLS: usize = 276;
        let d = Slice::full(&self.dev.dummy);
        let pools = storage_buf(&self.dev.device, "ben2-mclm-pools", L_POOLS * DEC_DIM);
        let g_q = storage_buf(&self.dev.device, "ben2-mclm-gq", HW * DEC_DIM);
        let p_k = storage_buf(&self.dev.device, "ben2-mclm-pk", L_POOLS * DEC_DIM);
        let qp = storage_buf(&self.dev.device, "ben2-mclm-qp", HW * DEC_DIM);
        let kp = storage_buf(&self.dev.device, "ben2-mclm-kp", L_POOLS * DEC_DIM);
        let vp = storage_buf(&self.dev.device, "ben2-mclm-vp", L_POOLS * DEC_DIM);
        let vt = storage_buf(&self.dev.device, "ben2-mclm-vt", L_POOLS * DEC_DIM);
        let scores = storage_buf(&self.dev.device, "ben2-mclm-sc", HW * L_POOLS);
        let attn_o = storage_buf(&self.dev.device, "ben2-mclm-ao", HW * DEC_DIM);
        let g_buf = storage_buf(&self.dev.device, "ben2-mclm-g", HW * DEC_DIM);
        let g1 = storage_buf(&self.dev.device, "ben2-mclm-g1", HW * DEC_DIM);
        let g_mlp = storage_buf(&self.dev.device, "ben2-mclm-gmlp", HW * DEC_DIM * 2);
        let g_chunks = storage_buf(&self.dev.device, "ben2-mclm-gch", 4 * 64 * DEC_DIM);
        let loc_buf = storage_buf(&self.dev.device, "ben2-mclm-loc", 4 * HW * DEC_DIM);
        let l1 = storage_buf(&self.dev.device, "ben2-mclm-l1", 4 * HW * DEC_DIM);
        let l_mlp = storage_buf(&self.dev.device, "ben2-mclm-lmlp", 4 * HW * DEC_DIM * 2);
        let out = storage_buf(&self.dev.device, "ben2-mclm-out", 5 * HW * DEC_DIM);

        let mut enc = self.dev.device.create_command_encoder(&Default::default());
        let glb_off = 4 * HW * DEC_DIM;

        // 1. pools = mclm_pool(e5[0..4]); g_q = e5[4] + g_pos; p_k = pools + p_pos
        let (gx, gy) = grid_1d((L_POOLS * DEC_DIM) as u32);
        self.dispatch(&mut enc, &self.k.mclm_pool, [0; 8], [Slice::full(e5), d, d, Slice::full(&pools)], [gx, gy, 1]);
        let (gx, gy) = grid_1d((HW * DEC_DIM) as u32);
        self.dispatch(
            &mut enc,
            &self.k.add_elem,
            [(HW * DEC_DIM) as u32, glb_off as u32, 0, 0, 0, 0, 0, 0],
            [Slice::full(e5), Slice::full(&self.mclm.g_pos), d, Slice::full(&g_q)],
            [gx, gy, 1],
        );
        let (gx, gy) = grid_1d((L_POOLS * DEC_DIM) as u32);
        self.dispatch(
            &mut enc,
            &self.k.add_elem,
            [(L_POOLS * DEC_DIM) as u32, 0, 0, 0, 0, 0, 0, 0],
            [Slice::full(&pools), Slice::full(&self.mclm.p_pos), d, Slice::full(&p_k)],
            [gx, gy, 1],
        );

        // 2. g_buf = e5[4] + attn[0](g_q, p_k, pools) -> norm1 -> FFN -> norm2 -> out[4]
        enc.copy_buffer_to_buffer(e5, (glb_off * 4) as u64, &g_buf, 0, (HW * DEC_DIM * 4) as u64);
        self.run_mha(
            &mut enc,
            &self.mclm.attn[0],
            [Slice::full(&g_q), Slice::full(&p_k), Slice::full(&pools), Slice::full(&g_buf)],
            (HW, L_POOLS),
            true,
            &[&qp, &kp, &vp, &vt, &scores, &attn_o],
        );
        self.run_ln(&mut enc, Slice::full(&g_buf), &self.mclm.norm1, Slice::full(&g1), HW);
        self.run_linear(&mut enc, [Slice::full(&g1), Slice::full(&g_mlp)], &self.mclm.lin1, HW, true, false);
        self.run_linear(&mut enc, [Slice::full(&g_mlp), Slice::full(&g1)], &self.mclm.lin2, HW, false, true);
        self.run_ln(&mut enc, Slice::full(&g1), &self.mclm.norm2, Slice::floats(&out, glb_off, HW * DEC_DIM), HW);

        // 3. Split g2 -> g_chunks [4, 64, 128]; run 4 local cross-attentions -> norm1 -> FFN -> norm2 -> out[0..4]
        let (gx, gy) = grid_1d((4 * 64 * DEC_DIM) as u32);
        self.dispatch(
            &mut enc,
            &self.k.mclm_split_glb,
            [0; 8],
            [Slice::floats(&out, glb_off, HW * DEC_DIM), d, d, Slice::full(&g_chunks)],
            [gx, gy, 1],
        );
        enc.copy_buffer_to_buffer(e5, 0, &loc_buf, 0, (4 * HW * DEC_DIM * 4) as u64);
        for i in 0..4 {
            let qi = Slice::floats(e5, i * HW * DEC_DIM, HW * DEC_DIM);
            let kvi = Slice::floats(&g_chunks, i * 64 * DEC_DIM, 64 * DEC_DIM);
            let oi = Slice::floats(&loc_buf, i * HW * DEC_DIM, HW * DEC_DIM);
            self.run_mha(&mut enc, &self.mclm.attn[i + 1], [qi, kvi, kvi, oi], (HW, 64), true, &[&qp, &kp, &vp, &vt, &scores, &attn_o]);
        }
        self.run_ln(&mut enc, Slice::full(&loc_buf), &self.mclm.norm1, Slice::full(&l1), 4 * HW);
        self.run_linear(&mut enc, [Slice::full(&l1), Slice::full(&l_mlp)], &self.mclm.lin3, 4 * HW, true, false);
        self.run_linear(&mut enc, [Slice::full(&l_mlp), Slice::full(&l1)], &self.mclm.lin4, 4 * HW, false, true);
        self.run_ln(&mut enc, Slice::full(&l1), &self.mclm.norm2, Slice::floats(&out, 0, 4 * HW * DEC_DIM), 4 * HW);
        self.flush(enc);
        out
    }

    fn run_mcrm(&self, mcrm: &McrmW, x: &wgpu::Buffer, side: usize) -> wgpu::Buffer {
        let hw = side * side;
        let l_tot = (side / 2) * (side / 2) + (side / 4) * (side / 4) + (side / 8) * (side / 8);
        let d = Slice::full(&self.dev.dummy);

        let sal = storage_buf(&self.dev.device, "ben2-mcrm-sal", hw);
        let loc_gated = storage_buf(&self.dev.device, "ben2-mcrm-locg", 4 * hw * DEC_DIM);
        let pools = storage_buf(&self.dev.device, "ben2-mcrm-pools", 4 * l_tot * DEC_DIM);
        let qp = storage_buf(&self.dev.device, "ben2-mcrm-qp", hw * DEC_DIM);
        let kp = storage_buf(&self.dev.device, "ben2-mcrm-kp", l_tot * DEC_DIM);
        let vp = storage_buf(&self.dev.device, "ben2-mcrm-vp", l_tot * DEC_DIM);
        let vt = storage_buf(&self.dev.device, "ben2-mcrm-vt", l_tot * DEC_DIM);
        let scores = storage_buf(&self.dev.device, "ben2-mcrm-sc", hw.min(SDPA_Q_CHUNK) * l_tot);
        let attn_o = storage_buf(&self.dev.device, "ben2-mcrm-ao", hw * DEC_DIM);

        let mut enc = self.dev.device.create_command_encoder(&Default::default());
        let (gx, gy) = grid_1d(hw as u32);
        self.dispatch(
            &mut enc,
            &self.k.mcrm_sal_sigmoid,
            [hw as u32, 0, 0, 0, 0, 0, 0, 0],
            [Slice::full(x), Slice::full(&mcrm.sal_w), Slice::full(&mcrm.sal_b), Slice::full(&sal)],
            [gx, gy, 1],
        );
        let (gx, gy) = grid_1d((4 * hw * DEC_DIM) as u32);
        self.dispatch(
            &mut enc,
            &self.k.mcrm_gate_loc,
            [side as u32, side as u32, 0, 0, 0, 0, 0, 0],
            [Slice::full(x), Slice::full(&sal), d, Slice::full(&loc_gated)],
            [gx, gy, 1],
        );
        let (gx, gy) = grid_1d((4 * l_tot * DEC_DIM) as u32);
        self.dispatch(
            &mut enc,
            &self.k.mcrm_pool,
            [side as u32, l_tot as u32, 0, 0, 0, 0, 0, 0],
            [Slice::full(x), d, d, Slice::full(&pools)],
            [gx, gy, 1],
        );
        self.flush(enc);
        drop(sal);

        // Run each quadrant's cross-attention in its own submission so 128² SDPA stays responsive.
        for i in 0..4 {
            let mut enc = self.dev.device.create_command_encoder(&Default::default());
            let qi = Slice::floats(&loc_gated, i * hw * DEC_DIM, hw * DEC_DIM);
            let kvi = Slice::floats(&pools, i * l_tot * DEC_DIM, l_tot * DEC_DIM);
            self.run_mha(&mut enc, &mcrm.attn[i], [qi, kvi, kvi, qi], (hw, l_tot), true, &[&qp, &kp, &vp, &vt, &scores, &attn_o]);
            self.flush(enc);
        }
        drop(pools);
        drop(qp);
        drop(kp);
        drop(vp);
        drop(vt);
        drop(scores);
        drop(attn_o);

        let src1 = storage_buf(&self.dev.device, "ben2-mcrm-src1", 4 * hw * DEC_DIM);
        let mlp = storage_buf(&self.dev.device, "ben2-mcrm-mlp", 4 * hw * DEC_DIM * 2);
        let out = storage_buf(&self.dev.device, "ben2-mcrm-out", 5 * hw * DEC_DIM);
        let mut enc = self.dev.device.create_command_encoder(&Default::default());
        self.run_ln(&mut enc, Slice::full(&loc_gated), &mcrm.norm1, Slice::full(&src1), 4 * hw);
        self.run_linear(&mut enc, [Slice::full(&src1), Slice::full(&mlp)], &mcrm.lin3, 4 * hw, true, false);
        self.run_linear(&mut enc, [Slice::full(&mlp), Slice::full(&src1)], &mcrm.lin4, 4 * hw, false, true);
        // Reuse `loc_gated` as `src2` (norm2 output) before merging with `glb`
        self.run_ln(&mut enc, Slice::full(&src1), &mcrm.norm2, Slice::full(&loc_gated), 4 * hw);
        let (gx, gy) = grid_1d((5 * hw * DEC_DIM) as u32);
        self.dispatch(
            &mut enc,
            &self.k.mcrm_merge_glb,
            [side as u32, side as u32, 0, 0, 0, 0, 0, 0],
            [Slice::full(&loc_gated), Slice::full(x), d, Slice::full(&out)],
            [gx, gy, 1],
        );
        self.flush(enc);
        out
    }

    fn read_floats(&self, src: &wgpu::Buffer, count: usize) -> Result<Vec<f32>, String> {
        let bytes = (count * 4) as u64;
        let staging = self.dev.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ben2-readback"),
            size: bytes,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut enc = self.dev.device.create_command_encoder(&Default::default());
        enc.copy_buffer_to_buffer(src, 0, &staging, 0, bytes);
        let sub = self.dev.queue.submit(Some(enc.finish()));

        let slice = staging.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        let waited = self.dev.device.poll(wgpu::PollType::Wait { submission_index: Some(sub), timeout: Some(TIMEOUT) });
        let mapped = if waited.is_ok() {
            rx.recv_timeout(TIMEOUT).map_err(|_| "BEN2 GPU readback timed out".to_string())
        } else {
            Err("BEN2 GPU poll timed out".into())
        };
        let res = (|| {
            waited.map_err(|e| format!("BEN2 GPU wait failed: {e}"))?;
            match &mapped {
                Ok(Ok(())) => {}
                Ok(Err(e)) => return Err(format!("BEN2 GPU map failed: {e}")),
                Err(e) => return Err(e.clone()),
            }
            let range = slice.get_mapped_range().map_err(|e| format!("BEN2 GPU map range failed: {e}"))?;
            Ok(bytemuck::cast_slice(&range).to_vec())
        })();
        if matches!(mapped, Ok(Ok(()))) {
            staging.unmap();
        }
        res
    }
}

impl Ben2Accel for Ben2Gpu {
    fn forward(&self, pixels: &[f32]) -> Result<Vec<f32>, String> {
        const S1024: usize = BEN2_INPUT;
        const S512: usize = BEN2_MASK_SIDE;
        const S256: usize = 256;
        if pixels.len() != 3 * S1024 * S1024 {
            return Err(format!("unexpected BEN2 pixels len {} (expected {})", pixels.len(), 3 * S1024 * S1024));
        }
        let d = Slice::full(&self.dev.dummy);
        let stats = storage_buf(&self.dev.device, "ben2-stats", 5 * 384 * 2);
        let partial = storage_buf(&self.dev.device, "ben2-partial", 5 * 64 * 384);

        // 0. Upload pixels [3, 1024, 1024] once; extract patch_embed im2col [5*128*128, 48] + proj + norm -> seq (f0)
        let pix_nchw = upload(self.dev, "ben2-pixels-nchw", pixels);
        let im2col = storage_buf(&self.dev.device, "ben2-patch-im2col", 5 * 128 * 128 * 48);
        let seq0_raw = storage_buf(&self.dev.device, "ben2-seq0-raw", 5 * 128 * 128 * DEC_DIM);
        let mut seq = storage_buf(&self.dev.device, "ben2-seq", 5 * 128 * 128 * DEC_DIM);
        {
            let mut enc = self.dev.device.create_command_encoder(&Default::default());
            let (gx, gy) = grid_1d((5 * 128 * 128 * 48) as u32);
            self.dispatch(&mut enc, &self.k.patch_im2col, [0; 8], [Slice::full(&pix_nchw), d, d, Slice::full(&im2col)], [gx, gy, 1]);
            self.run_linear(&mut enc, [Slice::full(&im2col), Slice::full(&seq0_raw)], &self.patch_proj, 5 * 128 * 128, false, false);
            self.run_ln(&mut enc, Slice::full(&seq0_raw), &self.patch_norm, Slice::full(&seq), 5 * 128 * 128);
            self.flush(enc);
        }
        drop(im2col);
        drop(seq0_raw);

        // Project f0 immediately -> e1 [5, 128, 128, 128]
        let mut e_levels: Vec<wgpu::Buffer> = Vec::with_capacity(5);
        let e1 = storage_buf(&self.dev.device, "ben2-e1", 5 * 128 * 128 * DEC_DIM);
        self.run_cbr(&self.out_projs[0], [&seq, &e1, &stats, &partial], 5, 128);
        e_levels.push(e1);

        // 1. 4 Swin stages + immediate out_projs[1..=4] -> e2..e5
        for (si, st) in self.stages.iter().enumerate() {
            let rows = 5 * st.hw * st.hw;
            let b_win = 5 * st.n_win;
            let win_toks = b_win * SWIN_WINDOW * SWIN_WINDOW;

            let xn = storage_buf(&self.dev.device, "ben2-swin-xn", rows * st.dim);
            let wins = storage_buf(&self.dev.device, "ben2-swin-wins", win_toks * st.dim);
            let qkv = storage_buf(&self.dev.device, "ben2-swin-qkv", win_toks * st.dim * 3);
            let attn_out = storage_buf(&self.dev.device, "ben2-swin-ao", win_toks * st.dim);
            let mlp_h = storage_buf(&self.dev.device, "ben2-swin-mlph", rows * st.dim * 4);

            for blk in &st.blocks {
                let mut enc = self.dev.device.create_command_encoder(&Default::default());
                let sh = u32::from(blk.shifted);
                self.run_ln(&mut enc, Slice::full(&seq), &blk.norm1, Slice::full(&xn), rows);
                let (gx, gy) = grid_1d((win_toks * st.dim) as u32);
                self.dispatch(
                    &mut enc,
                    &self.k.swin_win_part,
                    [st.hw as u32, st.hw as u32, st.dim as u32, sh, 5, 0, 0, 0],
                    [Slice::full(&xn), d, d, Slice::full(&wins)],
                    [gx, gy, 1],
                );
                self.run_linear(&mut enc, [Slice::full(&wins), Slice::full(&qkv)], &blk.qkv, win_toks, false, false);
                let mask_slice = if blk.shifted { Slice::full(&st.attn_mask) } else { d };
                self.dispatch(
                    &mut enc,
                    &self.k.swin_attn,
                    [b_win as u32, st.heads as u32, st.n_win as u32, sh, 0, 0, 0, 0],
                    [Slice::full(&qkv), Slice::full(&blk.rel_bias), mask_slice, Slice::full(&attn_out)],
                    [(3 * b_win) as u32, st.heads as u32, 1],
                );
                // Reuse `wins` as `proj` output
                self.run_linear(&mut enc, [Slice::full(&attn_out), Slice::full(&wins)], &blk.proj, win_toks, false, false);
                let (gx, gy) = grid_1d((rows * st.dim) as u32);
                self.dispatch(
                    &mut enc,
                    &self.k.swin_win_unpart_add,
                    [st.hw as u32, st.hw as u32, st.dim as u32, sh, 5, 0, 0, 0],
                    [Slice::full(&wins), d, d, Slice::full(&seq)],
                    [gx, gy, 1],
                );
                self.run_ln(&mut enc, Slice::full(&seq), &blk.norm2, Slice::full(&xn), rows);
                self.run_linear(&mut enc, [Slice::full(&xn), Slice::full(&mlp_h)], &blk.fc1, rows, true, false);
                self.run_linear(&mut enc, [Slice::full(&mlp_h), Slice::full(&seq)], &blk.fc2, rows, false, true);
                self.flush(enc);
            }
            drop(wins);
            drop(qkv);
            drop(attn_out);
            drop(mlp_h);

            // Stage norm -> out_projs[si + 1] -> e_{si + 2} (reuse `xn` for normed stage output)
            {
                let mut enc = self.dev.device.create_command_encoder(&Default::default());
                self.run_ln(&mut enc, Slice::full(&seq), &st.norm, Slice::full(&xn), rows);
                self.flush(enc);
            }
            let e_out = storage_buf(&self.dev.device, "ben2-ei", rows * DEC_DIM);
            self.run_cbr(&self.out_projs[si + 1], [&xn, &e_out, &stats, &partial], 5, st.hw);
            e_levels.push(e_out);
            drop(xn);

            // PatchMerging downsample into next stage
            if let Some(down) = &st.downsample {
                let nhw = st.hw / 2;
                let nrows = 5 * nhw * nhw;
                let cat = storage_buf(&self.dev.device, "ben2-pm-cat", nrows * 4 * st.dim);
                let cat_n = storage_buf(&self.dev.device, "ben2-pm-catn", nrows * 4 * st.dim);
                let nxt = storage_buf(&self.dev.device, "ben2-seq-next", nrows * 2 * st.dim);
                let mut enc = self.dev.device.create_command_encoder(&Default::default());
                let (gx, gy) = grid_1d((nrows * 4 * st.dim) as u32);
                self.dispatch(
                    &mut enc,
                    &self.k.swin_patch_merge,
                    [st.hw as u32, st.hw as u32, st.dim as u32, 5, 0, 0, 0, 0],
                    [Slice::full(&seq), d, d, Slice::full(&cat)],
                    [gx, gy, 1],
                );
                self.run_ln(&mut enc, Slice::full(&cat), &down.norm, Slice::full(&cat_n), nrows);
                self.run_linear(&mut enc, [Slice::full(&cat_n), Slice::full(&nxt)], &down.reduction, nrows, false, false);
                self.flush(enc);
                seq = nxt;
            }
        }
        drop(seq);

        // Pop e5, e4, e3, e2, e1
        let e5_in = e_levels.pop().ok_or("missing e5")?;
        let e4_in = e_levels.pop().ok_or("missing e4")?;
        let e3_in = e_levels.pop().ok_or("missing e3")?;
        let e2_in = e_levels.pop().ok_or("missing e2")?;
        let e1_in = e_levels.pop().ok_or("missing e1")?;

        // 2. Mclm on e5 (16²)
        let e5 = self.run_mclm(&e5_in);
        drop(e5_in);

        // 3. Multi-scale decoder: (e4 + up(e5)) -> dec4 -> conv4 -> ... -> e1
        let mut cur = e5;
        let dec_specs: [(wgpu::Buffer, usize, usize, usize); 4] = [(e4_in, 16, 32, 3), (e3_in, 32, 64, 2), (e2_in, 64, 128, 1), (e1_in, 128, 128, 0)];
        for (ei, prev_side, side, idx) in dec_specs {
            let sum_buf = storage_buf(&self.dev.device, "ben2-dec-sum", 5 * side * side * DEC_DIM);
            {
                let mut enc = self.dev.device.create_command_encoder(&Default::default());
                let (gx, gy) = grid_1d((5 * side * side * DEC_DIM) as u32);
                if prev_side == side {
                    self.dispatch(
                        &mut enc,
                        &self.k.add_elem,
                        [(5 * side * side * DEC_DIM) as u32, 0, 0, 0, 0, 0, 0, 0],
                        [Slice::full(&ei), Slice::full(&cur), d, Slice::full(&sum_buf)],
                        [gx, gy, 1],
                    );
                } else {
                    self.dispatch(
                        &mut enc,
                        &self.k.upsample_bilinear,
                        [prev_side as u32, prev_side as u32, side as u32, side as u32, DEC_DIM as u32, 5, 1, 0],
                        [Slice::full(&cur), Slice::full(&ei), d, Slice::full(&sum_buf)],
                        [gx, gy, 1],
                    );
                }
                self.flush(enc);
            }
            drop(cur);
            drop(ei);
            let mcrm_out = self.run_mcrm(&self.decs[idx], &sum_buf, side);
            drop(sum_buf);
            let conv_out = storage_buf(&self.dev.device, "ben2-dec-conv", 5 * side * side * DEC_DIM);
            self.run_cbr(&self.convs[idx], [&mcrm_out, &conv_out, &stats, &partial], 5, side);
            cur = conv_out;
        }

        // 4. out_cat [256, 256, 128] = stitch(e1[0..4]) + bilinear(e1[4], 256)
        let out_cat = storage_buf(&self.dev.device, "ben2-outcat", S256 * S256 * DEC_DIM);
        {
            let mut enc = self.dev.device.create_command_encoder(&Default::default());
            let (gx, gy) = grid_1d((S256 * S256 * DEC_DIM) as u32);
            self.dispatch(&mut enc, &self.k.stitch_add_upsample_glb, [0; 8], [Slice::full(&cur), d, d, Slice::full(&out_cat)], [gx, gy, 1]);
            self.flush(enc);
        }
        drop(cur);

        // 5. High-res decoder head: insmask_head -> shallow -> up1 -> up2 -> output -> avg_pool2
        let h1 = storage_buf(&self.dev.device, "ben2-ins1", S256 * S256 * 384);
        self.run_cbr(&self.ins_c1, [&out_cat, &h1, &stats, &partial], 1, S256);
        drop(out_cat);

        let h2 = storage_buf(&self.dev.device, "ben2-ins2", S256 * S256 * 384);
        self.run_cbr(&self.ins_c2, [&h1, &h2, &stats, &partial], 1, S256);
        drop(h1);

        let h_ins = storage_buf(&self.dev.device, "ben2-ins3", S256 * S256 * DEC_DIM);
        {
            let mut enc = self.dev.device.create_command_encoder(&Default::default());
            self.run_conv3(&mut enc, &h2, &self.ins_c3, &h_ins, 1, S256);
            self.flush(enc);
        }
        drop(h2);

        // shallow: pixels [3, 1024, 1024] -> NHWC [1024, 1024, 4] -> conv3 -> [1024, 1024, 128]
        let pix_nhwc = storage_buf(&self.dev.device, "ben2-pix-nhwc", S1024 * S1024 * 4);
        {
            let mut enc = self.dev.device.create_command_encoder(&Default::default());
            let (gx, gy) = grid_1d((S1024 * S1024 * 4) as u32);
            self.dispatch(
                &mut enc,
                &self.k.nchw_to_nhwc,
                [S1024 as u32, S1024 as u32, 3, 4, 0, 0, 0, 0],
                [Slice::full(&pix_nchw), d, d, Slice::full(&pix_nhwc)],
                [gx, gy, 1],
            );
            self.flush(enc);
        }
        drop(pix_nchw);

        let shallow_1024 = storage_buf(&self.dev.device, "ben2-shallow-1024", S1024 * S1024 * DEC_DIM);
        {
            let mut enc = self.dev.device.create_command_encoder(&Default::default());
            self.run_conv3(&mut enc, &pix_nhwc, &self.shallow, &shallow_1024, 1, S1024);
            self.flush(enc);
        }
        drop(pix_nhwc);

        let shallow_256 = storage_buf(&self.dev.device, "ben2-shallow-256", S256 * S256 * DEC_DIM);
        let shallow_512 = storage_buf(&self.dev.device, "ben2-shallow-512", S512 * S512 * DEC_DIM);
        {
            let mut enc = self.dev.device.create_command_encoder(&Default::default());
            let (gx, gy) = grid_1d((S256 * S256 * DEC_DIM) as u32);
            self.dispatch(
                &mut enc,
                &self.k.upsample_bilinear,
                [S1024 as u32, S1024 as u32, S256 as u32, S256 as u32, DEC_DIM as u32, 1, 0, 0],
                [Slice::full(&shallow_1024), d, d, Slice::full(&shallow_256)],
                [gx, gy, 1],
            );
            let (gx, gy) = grid_1d((S512 * S512 * DEC_DIM) as u32);
            self.dispatch(
                &mut enc,
                &self.k.upsample_bilinear,
                [S1024 as u32, S1024 as u32, S512 as u32, S512 as u32, DEC_DIM as u32, 1, 0, 0],
                [Slice::full(&shallow_1024), d, d, Slice::full(&shallow_512)],
                [gx, gy, 1],
            );
            self.flush(enc);
        }

        let fo_512_in = storage_buf(&self.dev.device, "ben2-fo-512-in", S512 * S512 * DEC_DIM);
        {
            let mut enc = self.dev.device.create_command_encoder(&Default::default());
            let (gx, gy) = grid_1d((S512 * S512 * DEC_DIM) as u32);
            self.dispatch(
                &mut enc,
                &self.k.add_upsample_2x,
                [S256 as u32, S256 as u32, DEC_DIM as u32, 0, 0, 0, 0, 0],
                [Slice::full(&h_ins), Slice::full(&shallow_256), d, Slice::full(&fo_512_in)],
                [gx, gy, 1],
            );
            self.flush(enc);
        }
        drop(h_ins);
        drop(shallow_256);

        let fo_512 = storage_buf(&self.dev.device, "ben2-fo-512", S512 * S512 * DEC_DIM);
        self.run_cbr(&self.up1, [&fo_512_in, &fo_512, &stats, &partial], 1, S512);
        drop(fo_512_in);

        // Reuse `shallow_1024` as `fo_1024_in`
        {
            let mut enc = self.dev.device.create_command_encoder(&Default::default());
            let (gx, gy) = grid_1d((S1024 * S1024 * DEC_DIM) as u32);
            self.dispatch(
                &mut enc,
                &self.k.add_upsample_2x,
                [S512 as u32, S512 as u32, DEC_DIM as u32, 0, 0, 0, 0, 0],
                [Slice::full(&fo_512), Slice::full(&shallow_512), d, Slice::full(&shallow_1024)],
                [gx, gy, 1],
            );
            self.flush(enc);
        }
        drop(fo_512);
        drop(shallow_512);

        let fo_1024 = storage_buf(&self.dev.device, "ben2-fo-1024", S1024 * S1024 * DEC_DIM);
        self.run_cbr(&self.up2, [&shallow_1024, &fo_1024, &stats, &partial], 1, S1024);
        drop(shallow_1024);

        // output: 128 -> 1 at 1024² (stride = 1!) -> avg_pool2_ch0 -> 512² readback
        let out_1024 = storage_buf(&self.dev.device, "ben2-out-1024", S1024 * S1024);
        let out_512 = storage_buf(&self.dev.device, "ben2-out-512", S512 * S512);
        {
            let mut enc = self.dev.device.create_command_encoder(&Default::default());
            self.run_conv3(&mut enc, &fo_1024, &self.output, &out_1024, 1, S1024);
            let (gx, gy) = grid_1d((S512 * S512) as u32);
            self.dispatch(
                &mut enc,
                &self.k.avg_pool2_ch0,
                [S512 as u32, S512 as u32, 1, 0, 0, 0, 0, 0],
                [Slice::full(&out_1024), d, d, Slice::full(&out_512)],
                [gx, gy, 1],
            );
            self.flush(enc);
        }
        drop(fo_1024);
        drop(out_1024);

        self.read_floats(&out_512, S512 * S512)
    }
}
