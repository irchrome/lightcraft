//! Full `EoMT` (`tue-mps/coco_panoptic_eomt_base_640_2x`, MIT) panoptic segmentation on the GPU
//! (`wgpu` compute / WGSL): runs patch embedding, all 12 ViT-Base layers (with query injection at
//! layer 9), final LayerNorm, class predictor, 3-layer mask MLP, both `ScaleLayer`s (stride-2
//! transposed conv via GEMM + unshuffle, depthwise 3×3 conv, 2D channel LayerNorm), and the final
//! `[200, 768] × [25600, 768]ᵀ` mask-logit matmul on the shared compute device of [`crate::sam3`].

use std::path::Path;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use lightcraft_segment::WeightReader;
use lightcraft_segment::eomt::{EOMT_INPUT, EomtAccel};
use wgpu::util::DeviceExt;

use crate::sam3::{Dev, Matmul, Tile, dev as sam3_dev, matmul_source_with, pipeline, upload};

const TIMEOUT: Duration = Duration::from_secs(120);
const MAX_GROUPS_X: u32 = 65_535;
const GRID: usize = 40;
const PATCH_TOKENS: usize = GRID * GRID; // 1600
const HIDDEN: usize = 768;
const INTERMEDIATE: usize = 3072;
const HEADS: usize = 12;
const HEAD_DIM: usize = 64;
const LAYERS: usize = 12;
const QUERY_START: usize = 9;
const QUERIES: usize = 200;
const REGISTERS: usize = 4;
const PREFIX_TOKS: usize = 1 + REGISTERS; // 5
const BASE_TOKS: usize = PREFIX_TOKS + PATCH_TOKENS; // 1605
const FULL_TOKS: usize = QUERIES + BASE_TOKS; // 1805
const NUM_CLASSES: usize = 134; // 133 + no-object
const LOGIT_GRID: usize = 160;
const LN_EPS: f32 = 1e-6;
const SENTINEL_TENSOR: &str = "class_predictor.weight";
/// Register-blocked F32 GEMM tile (`BM=128, BN=128, BK=8`, 12.29 KB shared mem).
const EOMT_TILE: Tile = Tile { rows: 8, cols: 8, bk: 8 };

// ---------------------------------------------------------------------------------------------------------------------
// compiled EoMT kernels

struct EomtKernels {
    mm: Matmul,
    attn: wgpu::ComputePipeline,
    patch_im2col: wgpu::ComputePipeline,
    layer_scale_add: wgpu::ComputePipeline,
    unshuffle_2x: wgpu::ComputePipeline,
    dw_conv3x3: wgpu::ComputePipeline,
}

static KERNELS: OnceLock<Result<EomtKernels, String>> = OnceLock::new();

fn attn_keys(backend: wgpu::Backend) -> u32 {
    if backend == wgpu::Backend::Dx12 { 8 } else { 16 }
}

fn attention_source(keys: u32) -> String {
    use std::fmt::Write;
    let d4 = (HEAD_DIM / 4) as u32;
    let (mut decl, mut scores, mut rescale, mut acc, mut store) = (String::new(), String::new(), String::new(), String::new(), String::new());
    for c in 0..d4 {
        let _ = writeln!(decl, "    let q{c} = select(vec4<f32>(0.0), qkv[qa + {c}u] * INV_SQRT_64, valid_q);\n    var o{c} = vec4<f32>(0.0);");
        let _ = writeln!(rescale, "            o{c} *= fix;");
        let _ = writeln!(store, "        out[oa + {c}u] = o{c} * r;");
    }
    for j in 0..keys {
        let terms: Vec<String> = (0..d4).map(|c| format!("q{c} * Ks[{}u]", j * d4 + c)).collect();
        let _ = writeln!(
            scores,
            "            let d{j} = {};\n            let s{j} = select(-3.0e38, d{j}.x + d{j}.y + d{j}.z + d{j}.w, k0 + {j}u < p.tokens);\n            top = max(top, s{j});",
            terms.join(" + ")
        );
        let _ = writeln!(acc, "            {{\n                let w = select(0.0, exp(s{j} - top), k0 + {j}u < p.tokens);\n                l += w;");
        for c in 0..d4 {
            let _ = writeln!(acc, "                o{c} = fma(vec4<f32>(w), Vs[{}u], o{c});", j * d4 + c);
        }
        let _ = writeln!(acc, "            }}");
    }
    include_str!("wgsl/eomt_attn.wgsl")
        .replace("{{KB}}", &keys.to_string())
        .replace("{{DECL}}", &decl)
        .replace("{{SCORES}}", &scores)
        .replace("{{RESCALE}}", &rescale)
        .replace("{{ACCUMULATE}}", &acc)
        .replace("{{STORE}}", &store)
}

fn eomt_kernels(dev: &'static Dev) -> Result<&'static EomtKernels, String> {
    KERNELS
        .get_or_init(|| {
            let validation = dev.device.push_error_scope(wgpu::ErrorFilter::Validation);
            let pipe = |label: &str, src: &str, entry: &str| pipeline(&dev.device, &dev.pipeline_layout, label, src, entry);
            let mm_src = matmul_source_with(EOMT_TILE, false, None);
            let attn_src = attention_source(attn_keys(dev.info.backend));
            let ops_mod = dev.device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("eomt ops"),
                source: wgpu::ShaderSource::Wgsl(include_str!("wgsl/eomt_ops.wgsl").into()),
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
            let k = EomtKernels {
                mm: Matmul { pipeline: pipe("eomt matmul", &mm_src, "main"), tile: EOMT_TILE },
                attn: pipe("eomt attn", &attn_src, "main"),
                patch_im2col: op("eomt_patch_im2col"),
                layer_scale_add: op("layer_scale_add"),
                unshuffle_2x: op("unshuffle_2x"),
                dw_conv3x3: op("dw_conv3x3"),
            };
            if let Some(e) = pollster::block_on(validation.pop()) {
                return Err(format!("{}: EoMT kernels did not compile ({e})", dev.info.name));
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
    bias_rows: usize,
}

struct NormW {
    g: wgpu::Buffer,
    b: wgpu::Buffer,
    dim: usize,
}

struct LayerW {
    norm1: NormW,
    qkv: LinearW,
    out_proj: LinearW,
    ls1: wgpu::Buffer,
    norm2: NormW,
    fc1: LinearW,
    fc2: LinearW,
    ls2: wgpu::Buffer,
}

struct ScaleW {
    conv1_t: LinearW, // [4 * 768, 768] + bias repeated 4×
    dw_w: wgpu::Buffer,
    ln2d: NormW,
}

struct Loader<'a> {
    dev: &'static Dev,
    reader: &'a WeightReader,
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
        Ok(LinearW { w: upload(self.dev, prefix, &w), b: upload(self.dev, prefix, &b), n, k, bias_rows: 1 })
    }

    fn norm(&self, prefix: &str, dim: usize) -> Result<NormW, String> {
        let g = self.read(&format!("{prefix}.weight"), &[dim])?;
        let b = self.read(&format!("{prefix}.bias"), &[dim])?;
        Ok(NormW { g: upload(self.dev, prefix, &g), b: upload(self.dev, prefix, &b), dim })
    }

    fn layer(&self, i: usize) -> Result<LayerW, String> {
        let p = format!("layers.{i}");
        let a = format!("{p}.attention");
        let mut qkv_w = Vec::with_capacity(3 * HIDDEN * HIDDEN);
        let mut qkv_b = Vec::with_capacity(3 * HIDDEN);
        for name in ["q_proj", "k_proj", "v_proj"] {
            qkv_w.extend(self.read(&format!("{a}.{name}.weight"), &[HIDDEN, HIDDEN])?);
            qkv_b.extend(self.read(&format!("{a}.{name}.bias"), &[HIDDEN])?);
        }
        let qkv =
            LinearW { w: upload(self.dev, "eomt-qkv-w", &qkv_w), b: upload(self.dev, "eomt-qkv-b", &qkv_b), n: 3 * HIDDEN, k: HIDDEN, bias_rows: 1 };
        let ls1 = self.read(&format!("{p}.layer_scale1.lambda1"), &[HIDDEN])?;
        let ls2 = self.read(&format!("{p}.layer_scale2.lambda1"), &[HIDDEN])?;
        Ok(LayerW {
            norm1: self.norm(&format!("{p}.norm1"), HIDDEN)?,
            qkv,
            out_proj: self.linear(&format!("{a}.out_proj"), HIDDEN, HIDDEN)?,
            ls1: upload(self.dev, "eomt-ls1", &ls1),
            norm2: self.norm(&format!("{p}.norm2"), HIDDEN)?,
            fc1: self.linear(&format!("{p}.mlp.fc1"), HIDDEN, INTERMEDIATE)?,
            fc2: self.linear(&format!("{p}.mlp.fc2"), INTERMEDIATE, HIDDEN)?,
            ls2: upload(self.dev, "eomt-ls2", &ls2),
        })
    }

    fn scale_layer(&self, i: usize) -> Result<ScaleW, String> {
        let p = format!("upscale_block.block.{i}");
        let w = self.read(&format!("{p}.conv1.weight"), &[HIDDEN, HIDDEN, 2, 2])?;
        let b = self.read(&format!("{p}.conv1.bias"), &[HIDDEN])?;
        let mut wt = vec![0.0f32; 4 * HIDDEN * HIDDEN];
        for ci in 0..HIDDEN {
            for co in 0..HIDDEN {
                for q in 0..4 {
                    wt[(q * HIDDEN + co) * HIDDEN + ci] = w[(ci * HIDDEN + co) * 4 + q];
                }
            }
        }
        let b4 = b.repeat(4);
        let conv1_t =
            LinearW { w: upload(self.dev, "eomt-up-w", &wt), b: upload(self.dev, "eomt-up-b", &b4), n: 4 * HIDDEN, k: HIDDEN, bias_rows: 1 };
        let dw_raw = self.read(&format!("{p}.conv2.weight"), &[HIDDEN, 1, 3, 3])?;
        let mut dw_packed = vec![0.0f32; 9 * HIDDEN];
        for ch in 0..HIDDEN {
            for tap in 0..9 {
                dw_packed[tap * HIDDEN + ch] = dw_raw[ch * 9 + tap];
            }
        }
        Ok(ScaleW { conv1_t, dw_w: upload(self.dev, "eomt-dw-w", &dw_packed), ln2d: self.norm(&format!("{p}.layernorm2d"), HIDDEN)? })
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// GPU model

struct EomtGpu {
    dev: &'static Dev,
    k: &'static EomtKernels,
    patch_proj: LinearW, // bias_rows = 1600 (pre-baked patch_bias + pos_embed!)
    prefix_5: wgpu::Buffer,
    query: wgpu::Buffer,
    layers: Vec<LayerW>,
    layernorm: NormW,
    class_predictor: LinearW,
    mask_fc1: LinearW,
    mask_fc2: LinearW,
    mask_fc3: LinearW,
    upscale: Vec<ScaleW>,
    zeros_mask: wgpu::Buffer,
}

/// Build a full-model `wgpu` GPU accelerator for `EoMT` from its model directory.
pub fn accel(dir: &Path) -> Result<Arc<dyn EomtAccel>, String> {
    let dev = sam3_dev()?;
    let k = eomt_kernels(dev)?;
    let reader = WeightReader::open_checkpoint(dir).map_err(|e| e.to_string())?;
    if reader.shape(SENTINEL_TENSOR).is_none() {
        return Err(format!("{} is not an EoMT checkpoint (missing `{SENTINEL_TENSOR}`)", dir.display()));
    }
    let loader = Loader { dev, reader: &reader };

    let pw = loader.read("embeddings.patch_embeddings.projection.weight", &[HIDDEN, 3, 16, 16])?;
    let pb = loader.read("embeddings.patch_embeddings.projection.bias", &[HIDDEN])?;
    let mut pos = loader.read("embeddings.position_embeddings.weight", &[PATCH_TOKENS, HIDDEN])?;
    for row in pos.as_chunks_mut::<HIDDEN>().0 {
        for (p, &b) in row.iter_mut().zip(&pb) {
            *p += b;
        }
    }
    let patch_proj =
        LinearW { w: upload(dev, "eomt-patch-w", &pw), b: upload(dev, "eomt-patch-bpos", &pos), n: HIDDEN, k: 3 * 16 * 16, bias_rows: PATCH_TOKENS };

    let mut prefix = loader.read("embeddings.cls_token", &[1, 1, HIDDEN])?;
    prefix.extend(loader.read("embeddings.register_tokens", &[1, REGISTERS, HIDDEN])?);
    let prefix_5 = upload_copy_src(dev, "eomt-prefix", &prefix);
    let query_data = loader.read("query.weight", &[QUERIES, HIDDEN])?;
    let query = upload_copy_src(dev, "eomt-query", &query_data);

    let layers = (0..LAYERS).map(|i| loader.layer(i)).collect::<Result<Vec<_>, _>>()?;
    let layernorm = loader.norm("layernorm", HIDDEN)?;
    let class_predictor = loader.linear("class_predictor", HIDDEN, NUM_CLASSES)?;
    let mask_fc1 = loader.linear("mask_head.fc1", HIDDEN, HIDDEN)?;
    let mask_fc2 = loader.linear("mask_head.fc2", HIDDEN, HIDDEN)?;
    let mask_fc3 = loader.linear("mask_head.fc3", HIDDEN, HIDDEN)?;
    let upscale = vec![loader.scale_layer(0)?, loader.scale_layer(1)?];
    let zeros_mask = upload(dev, "eomt-zeros-mask", &vec![0.0f32; LOGIT_GRID * LOGIT_GRID]);

    log::info!("eomt: full wgpu model ready on {} ({:?})", dev.info.name, dev.info.backend);
    Ok(Arc::new(EomtGpu {
        dev,
        k,
        patch_proj,
        prefix_5,
        query,
        layers,
        layernorm,
        class_predictor,
        mask_fc1,
        mask_fc2,
        mask_fc3,
        upscale,
        zeros_mask,
    }))
}

// ---------------------------------------------------------------------------------------------------------------------
// dispatch & execution helpers

fn upload_copy_src(dev: &Dev, label: &str, data: &[f32]) -> wgpu::Buffer {
    let bytes: &[u8] = bytemuck::cast_slice(data);
    let b = dev.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size: (bytes.len() as u64).next_multiple_of(4).max(16),
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    if !bytes.is_empty() {
        dev.queue.write_buffer(&b, 0, bytes);
    }
    b
}

fn storage_buf(device: &wgpu::Device, label: &str, floats: usize) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size: (floats.max(4) * 4) as u64,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    })
}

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

impl EomtGpu {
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

    fn run_linear(&self, enc: &mut wgpu::CommandEncoder, xy: [Slice<'_>; 2], w: &LinearW, m: usize, gelu: bool) {
        let [x, y] = xy;
        let mm = &self.k.mm;
        let params = [m as u32, w.n as u32, w.k as u32, w.bias_rows as u32, u32::from(gelu), 0, 0, 0];
        let groups = [w.n.div_ceil(mm.tile.bn()) as u32, m.div_ceil(mm.tile.bm()) as u32, 1];
        self.dispatch(enc, &mm.pipeline, params, [x, Slice::full(&w.w), Slice::full(&w.b), y], groups);
    }

    fn run_ln(&self, enc: &mut wgpu::CommandEncoder, xy: [Slice<'_>; 2], norm: &NormW, rows: usize) {
        let [x, y] = xy;
        let (gx, gy) = grid_rows(rows as u32);
        let params = [rows as u32, norm.dim as u32, 0, 0, LN_EPS.to_bits(), 0, rows as u32, gx];
        self.dispatch(enc, &self.dev.k.layernorm, params, [x, Slice::full(&norm.g), Slice::full(&norm.b), y], [gx, gy, 1]);
    }

    fn read_pair(&self, a: (&wgpu::Buffer, usize), b: (&wgpu::Buffer, usize)) -> Result<(Vec<f32>, Vec<f32>), String> {
        let bytes_a = (a.1 * 4) as u64;
        let bytes_b = (b.1 * 4) as u64;
        let total_bytes = bytes_a + bytes_b;
        let staging = self.dev.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("eomt-readback"),
            size: total_bytes,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut enc = self.dev.device.create_command_encoder(&Default::default());
        enc.copy_buffer_to_buffer(a.0, 0, &staging, 0, bytes_a);
        enc.copy_buffer_to_buffer(b.0, 0, &staging, bytes_a, bytes_b);
        let sub = self.dev.queue.submit(Some(enc.finish()));

        let slice = staging.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        let waited = self.dev.device.poll(wgpu::PollType::Wait { submission_index: Some(sub), timeout: Some(TIMEOUT) });
        let mapped = if waited.is_ok() {
            rx.recv_timeout(TIMEOUT).map_err(|_| "EoMT GPU readback timed out".to_string())
        } else {
            Err("EoMT GPU poll timed out".into())
        };
        let res = (|| {
            waited.map_err(|e| format!("EoMT GPU wait failed: {e}"))?;
            match &mapped {
                Ok(Ok(())) => {}
                Ok(Err(e)) => return Err(format!("EoMT GPU map failed: {e}")),
                Err(e) => return Err(e.clone()),
            }
            let range = slice.get_mapped_range().map_err(|e| format!("EoMT GPU map range failed: {e}"))?;
            let all: &[f32] = bytemuck::cast_slice(&range);
            Ok((all[..a.1].to_vec(), all[a.1..a.1 + b.1].to_vec()))
        })();
        if matches!(mapped, Ok(Ok(()))) {
            staging.unmap();
        }
        res
    }
}

impl EomtAccel for EomtGpu {
    fn forward_raw(&self, pixels: &[f32]) -> Result<(Vec<f32>, Vec<f32>), String> {
        if pixels.len() != 3 * EOMT_INPUT * EOMT_INPUT {
            return Err(format!("unexpected EoMT pixels len {} (expected {})", pixels.len(), 3 * EOMT_INPUT * EOMT_INPUT));
        }
        let d = Slice::full(&self.dev.dummy);

        // 0. Patch embed into `hidden[205..1805]`, prefix (cls + 4 registers) into `hidden[200..205]`
        let pix_buf = upload(self.dev, "eomt-pixels", pixels);
        let im2col = storage_buf(&self.dev.device, "eomt-im2col", PATCH_TOKENS * 768);
        let hidden = storage_buf(&self.dev.device, "eomt-hidden", FULL_TOKS * HIDDEN);
        {
            let mut enc = self.dev.device.create_command_encoder(&Default::default());
            let (gx, gy) = grid_1d((PATCH_TOKENS * 768) as u32);
            self.dispatch(&mut enc, &self.k.patch_im2col, [0; 8], [Slice::full(&pix_buf), d, d, Slice::full(&im2col)], [gx, gy, 1]);
            enc.copy_buffer_to_buffer(&self.prefix_5, 0, &hidden, (QUERIES * HIDDEN * 4) as u64, (PREFIX_TOKS * HIDDEN * 4) as u64);
            self.run_linear(
                &mut enc,
                [Slice::full(&im2col), Slice::floats(&hidden, (QUERIES + PREFIX_TOKS) * HIDDEN, PATCH_TOKENS * HIDDEN)],
                &self.patch_proj,
                PATCH_TOKENS,
                false,
            );
            self.dev.queue.submit(Some(enc.finish()));
        }
        drop(pix_buf);
        drop(im2col);

        // 1. 12 ViT-Base layers (layers 0..9 on [200..1805], layers 9..12 on [0..1805] after injecting queries)
        let norm_buf = storage_buf(&self.dev.device, "eomt-norm", FULL_TOKS * HIDDEN);
        let qkv_buf = storage_buf(&self.dev.device, "eomt-qkv", FULL_TOKS * 3 * HIDDEN);
        let attn_buf = storage_buf(&self.dev.device, "eomt-attn", FULL_TOKS * HIDDEN);
        let mlp_h = storage_buf(&self.dev.device, "eomt-mlph", FULL_TOKS * INTERMEDIATE);

        for (i, layer) in self.layers.iter().enumerate() {
            let mut enc = self.dev.device.create_command_encoder(&Default::default());
            if i == QUERY_START {
                enc.copy_buffer_to_buffer(&self.query, 0, &hidden, 0, (QUERIES * HIDDEN * 4) as u64);
            }
            let (tok_start, tokens) = if i < QUERY_START { (QUERIES, BASE_TOKS) } else { (0, FULL_TOKS) };
            let x_slice = Slice::floats(&hidden, tok_start * HIDDEN, tokens * HIDDEN);
            let n_slice = Slice::floats(&norm_buf, 0, tokens * HIDDEN);
            let qkv_slice = Slice::floats(&qkv_buf, 0, tokens * 3 * HIDDEN);
            let ao_slice = Slice::floats(&attn_buf, 0, tokens * HIDDEN);
            let mlp_slice = Slice::floats(&mlp_h, 0, tokens * INTERMEDIATE);

            self.run_ln(&mut enc, [x_slice, n_slice], &layer.norm1, tokens);
            self.run_linear(&mut enc, [n_slice, qkv_slice], &layer.qkv, tokens, false);
            self.dispatch(
                &mut enc,
                &self.k.attn,
                [tokens as u32, (3 * HIDDEN) as u32, HIDDEN as u32, 0, 0, 0, 0, 0],
                [qkv_slice, d, d, ao_slice],
                [tokens.div_ceil(64) as u32, HEADS as u32, 1],
            );
            // Reuse `norm_buf` for `out_proj` output -> `x += out_proj * ls1`
            self.run_linear(&mut enc, [ao_slice, n_slice], &layer.out_proj, tokens, false);
            let (gx, gy) = grid_1d((tokens * HIDDEN) as u32);
            self.dispatch(
                &mut enc,
                &self.k.layer_scale_add,
                [(tokens * HIDDEN) as u32, HIDDEN as u32, 0, 0, 0, 0, 0, 0],
                [n_slice, Slice::full(&layer.ls1), d, x_slice],
                [gx, gy, 1],
            );

            self.run_ln(&mut enc, [x_slice, n_slice], &layer.norm2, tokens);
            self.run_linear(&mut enc, [n_slice, mlp_slice], &layer.fc1, tokens, true);
            self.run_linear(&mut enc, [mlp_slice, n_slice], &layer.fc2, tokens, false);
            self.dispatch(
                &mut enc,
                &self.k.layer_scale_add,
                [(tokens * HIDDEN) as u32, HIDDEN as u32, 0, 0, 0, 0, 0, 0],
                [n_slice, Slice::full(&layer.ls2), d, x_slice],
                [gx, gy, 1],
            );
            self.dev.queue.submit(Some(enc.finish()));
        }
        drop(qkv_buf);
        drop(attn_buf);
        drop(mlp_h);

        // 2. Final layernorm -> `norm_buf` [1805, 768]
        {
            let mut enc = self.dev.device.create_command_encoder(&Default::default());
            self.run_ln(&mut enc, [Slice::full(&hidden), Slice::full(&norm_buf)], &self.layernorm, FULL_TOKS);
            self.dev.queue.submit(Some(enc.finish()));
        }
        drop(hidden);

        // 3. Class logits + 3-layer mask MLP on q_tok = norm_buf[0..200]
        let class_logits = storage_buf(&self.dev.device, "eomt-class-logits", QUERIES * NUM_CLASSES);
        let qm1 = storage_buf(&self.dev.device, "eomt-qm1", QUERIES * HIDDEN);
        let qm2 = storage_buf(&self.dev.device, "eomt-qm2", QUERIES * HIDDEN);
        let q_tok = Slice::floats(&norm_buf, 0, QUERIES * HIDDEN);
        {
            let mut enc = self.dev.device.create_command_encoder(&Default::default());
            self.run_linear(&mut enc, [q_tok, Slice::full(&class_logits)], &self.class_predictor, QUERIES, false);
            self.run_linear(&mut enc, [q_tok, Slice::full(&qm1)], &self.mask_fc1, QUERIES, true);
            self.run_linear(&mut enc, [Slice::full(&qm1), Slice::full(&qm2)], &self.mask_fc2, QUERIES, true);
            self.run_linear(&mut enc, [Slice::full(&qm2), Slice::full(&qm1)], &self.mask_fc3, QUERIES, false);
            self.dev.queue.submit(Some(enc.finish()));
        }
        drop(qm2);

        // 4. Two ScaleLayers: 40² -> 80² -> 160² (NHWC [H*W, 768])
        let mut up_buf = storage_buf(&self.dev.device, "eomt-up-40", PATCH_TOKENS * HIDDEN);
        {
            let mut enc = self.dev.device.create_command_encoder(&Default::default());
            enc.copy_buffer_to_buffer(&norm_buf, ((QUERIES + PREFIX_TOKS) * HIDDEN * 4) as u64, &up_buf, 0, (PATCH_TOKENS * HIDDEN * 4) as u64);
            self.dev.queue.submit(Some(enc.finish()));
        }
        drop(norm_buf);

        let mut side = GRID;
        for blk in &self.upscale {
            let next_side = side * 2;
            let tconv_out = storage_buf(&self.dev.device, "eomt-tconv", side * side * 4 * HIDDEN);
            let unshuf = storage_buf(&self.dev.device, "eomt-unshuf", next_side * next_side * HIDDEN);
            let dw_out = storage_buf(&self.dev.device, "eomt-dw", next_side * next_side * HIDDEN);
            let mut enc = self.dev.device.create_command_encoder(&Default::default());
            self.run_linear(&mut enc, [Slice::full(&up_buf), Slice::full(&tconv_out)], &blk.conv1_t, side * side, true);
            let (gx, gy) = grid_1d((next_side * next_side * HIDDEN) as u32);
            self.dispatch(
                &mut enc,
                &self.k.unshuffle_2x,
                [side as u32, side as u32, HIDDEN as u32, 0, 0, 0, 0, 0],
                [Slice::full(&tconv_out), d, d, Slice::full(&unshuf)],
                [gx, gy, 1],
            );
            self.dispatch(
                &mut enc,
                &self.k.dw_conv3x3,
                [next_side as u32, next_side as u32, HIDDEN as u32, 0, 0, 0, 0, 0],
                [Slice::full(&unshuf), Slice::full(&blk.dw_w), d, Slice::full(&dw_out)],
                [gx, gy, 1],
            );
            // Reuse `unshuf` as `ln2d` output
            self.run_ln(&mut enc, [Slice::full(&dw_out), Slice::full(&unshuf)], &blk.ln2d, next_side * next_side);
            self.dev.queue.submit(Some(enc.finish()));
            up_buf = unshuf;
            side = next_side;
        }

        // 5. Mask logits: q_mask [200, 768] · up_buf [25600, 768]ᵀ -> [200, 25600]
        let mask_logits = storage_buf(&self.dev.device, "eomt-mask-logits", QUERIES * LOGIT_GRID * LOGIT_GRID);
        {
            let mut enc = self.dev.device.create_command_encoder(&Default::default());
            let mm = &self.k.mm;
            let (m, n, k_dim) = (QUERIES, LOGIT_GRID * LOGIT_GRID, HIDDEN);
            let params = [m as u32, n as u32, k_dim as u32, 1, 0, 0, 0, 0];
            let groups = [n.div_ceil(mm.tile.bn()) as u32, m.div_ceil(mm.tile.bm()) as u32, 1];
            self.dispatch(
                &mut enc,
                &mm.pipeline,
                params,
                [Slice::full(&qm1), Slice::full(&up_buf), Slice::full(&self.zeros_mask), Slice::full(&mask_logits)],
                groups,
            );
            self.dev.queue.submit(Some(enc.finish()));
        }
        drop(qm1);
        drop(up_buf);

        self.read_pair((&mask_logits, QUERIES * LOGIT_GRID * LOGIT_GRID), (&class_logits, QUERIES * NUM_CLASSES))
    }
}
