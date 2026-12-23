// Elementwise, layout, Swin window/patch, batched InstanceNorm+GELU, Mclm/Mcrm, upsample, and
// output-pool kernels for full-`wgpu` `BEN2`. Shares the 5-binding layout of `sam3_ops.wgsl`:
//   binding 0: uniform P (8 × u32)
//   binding 1: src0 (read)
//   binding 2: src1 (read)
//   binding 3: src2 (read)
//   binding 4: dst  (read_write)
// All feature tensors are NHWC (channels innermost, f32).

struct P {
    a: u32,
    b: u32,
    c: u32,
    d: u32,
    e: u32,
    f: u32,
    g: u32,
    h: u32,
}

@group(0) @binding(0) var<uniform> p: P;
@group(0) @binding(1) var<storage, read> src0: array<f32>;
@group(0) @binding(2) var<storage, read> src1: array<f32>;
@group(0) @binding(3) var<storage, read> src2: array<f32>;
@group(0) @binding(4) var<storage, read_write> dst: array<f32>;

fn lin_idx(wg: vec3<u32>, nw: vec3<u32>, lid: u32) -> u32 {
    return (wg.y * nw.x + wg.x) * 256u + lid;
}

// Abramowitz & Stegun 7.1.26 erf approximation (max error < 1.5e-7).
fn erf_approx(x: f32) -> f32 {
    let s = select(-1.0, 1.0, x >= 0.0);
    let ax = abs(x);
    let t = 1.0 / (1.0 + 0.3275911 * ax);
    let poly = (((((1.061405429 * t - 1.453152027) * t) + 1.421413741) * t - 0.284496736) * t + 0.254829592) * t;
    return s * (1.0 - poly * exp(-ax * ax));
}

fn gelu_erf(x: f32) -> f32 {
    return 0.5 * x * (1.0 + erf_approx(x * 0.7071067811865475));
}

// ---------------------------------------------------------------------------------------------------------------------
// Input preprocessing & Swin patch / window helpers

// Extract `[5 * 128 * 128, 48]` patch_embed im2col rows directly from NCHW `[3, 1024, 1024]` pixels:
// batches 0..4 are the 4 quadrants (512×512 each), batch 4 is `avg_pool2d(2)` (512×512).
// Each patch is 3 channels × 4 × 4 pixels (row-major matching `patch_embed.proj.weight` [128, 3, 4, 4]).
@compute @workgroup_size(256)
fn ben2_patch_im2col(@builtin(workgroup_id) wg: vec3<u32>, @builtin(num_workgroups) nw: vec3<u32>, @builtin(local_invocation_index) lid: u32) {
    let total = 5u * 128u * 128u * 48u;
    let idx = lin_idx(wg, nw, lid);
    if (idx >= total) {
        return;
    }
    let k = idx % 48u;
    let tok = idx / 48u;
    let ch = k / 16u;
    let rem_k = k % 16u;
    let ky = rem_k / 4u;
    let kx = rem_k % 4u;
    let b = tok / (128u * 128u);
    let pix = tok % (128u * 128u);
    let py = (pix / 128u) * 4u + ky;
    let px = (pix % 128u) * 4u + kx;
    let plane = ch * 1024u * 1024u;
    if (b < 4u) {
        let qy = (b / 2u) * 512u + py;
        let qx = (b % 2u) * 512u + px;
        dst[idx] = src0[plane + qy * 1024u + qx];
    } else {
        let y0 = py * 2u;
        let x0 = px * 2u;
        let r0 = plane + y0 * 1024u + x0;
        let r1 = r0 + 1024u;
        dst[idx] = 0.25 * (src0[r0] + src0[r0 + 1u] + src0[r1] + src0[r1 + 1u]);
    }
}

// NCHW [c_in, h, w] -> NHWC [h, w, c_pad] (zero-padded for c >= c_in).
// p.a = h, p.b = w, p.c = c_in, p.d = c_pad
@compute @workgroup_size(256)
fn nchw_to_nhwc(@builtin(workgroup_id) wg: vec3<u32>, @builtin(num_workgroups) nw: vec3<u32>, @builtin(local_invocation_index) lid: u32) {
    let hw = p.a * p.b;
    let total = hw * p.d;
    let idx = lin_idx(wg, nw, lid);
    if (idx >= total) {
        return;
    }
    let ch = idx % p.d;
    let pix = idx / p.d;
    dst[idx] = select(0.0, src0[ch * hw + pix], ch < p.c);
}

// Fused pad + optional `roll_neg(6, 6)` + 12×12 window partition:
// src0: [batch, h, w, c] -> dst: [batch * nh * nw * 144, c].
// p.a = h, p.b = w, p.c = c, p.d = shifted (0/1), p.e = batch
@compute @workgroup_size(256)
fn swin_win_part(@builtin(workgroup_id) wg: vec3<u32>, @builtin(num_workgroups) nw: vec3<u32>, @builtin(local_invocation_index) lid: u32) {
    let h = p.a;
    let w = p.b;
    let c = p.c;
    let hp = ((h + 11u) / 12u) * 12u;
    let wp = ((w + 11u) / 12u) * 12u;
    let nh = hp / 12u;
    let n_wx = wp / 12u;
    let n_win = nh * n_wx;
    let total = p.e * n_win * 144u * c;
    let idx = lin_idx(wg, nw, lid);
    if (idx >= total) {
        return;
    }
    let ch = idx % c;
    let tok = idx / c;
    let local = tok % 144u;
    let wg_id = tok / 144u;
    let bi = wg_id / n_win;
    let wi = wg_id % n_win;
    let py = (wi / n_wx) * 12u + local / 12u;
    let px = (wi % n_wx) * 12u + local % 12u;
    let sy = select(py, (py + 6u) % hp, p.d != 0u);
    let sx = select(px, (px + 6u) % wp, p.d != 0u);
    dst[idx] = select(0.0, src0[((bi * h + sy) * w + sx) * c + ch], sy < h && sx < w);
}

// Fused 12×12 window reverse + optional `roll_pos(6, 6)` + crop + residual add into dst:
// src0: [batch * nh * nw * 144, c], dst: [batch, h, w, c] (updated in place: dst += unpart(src0)).
// p.a = h, p.b = w, p.c = c, p.d = shifted (0/1), p.e = batch
@compute @workgroup_size(256)
fn swin_win_unpart_add(@builtin(workgroup_id) wg: vec3<u32>, @builtin(num_workgroups) nw: vec3<u32>, @builtin(local_invocation_index) lid: u32) {
    let h = p.a;
    let w = p.b;
    let c = p.c;
    let hp = ((h + 11u) / 12u) * 12u;
    let wp = ((w + 11u) / 12u) * 12u;
    let nh = hp / 12u;
    let n_wx = wp / 12u;
    let n_win = nh * n_wx;
    let hw = h * w;
    let total = p.e * hw * c;
    let idx = lin_idx(wg, nw, lid);
    if (idx >= total) {
        return;
    }
    let ch = idx % c;
    let pix_g = idx / c;
    let bi = pix_g / hw;
    let pix = pix_g % hw;
    let y = pix / w;
    let x = pix % w;
    let uy = select(y, (y + hp - 6u) % hp, p.d != 0u);
    let ux = select(x, (x + wp - 6u) % wp, p.d != 0u);
    let wi = (uy / 12u) * n_wx + (ux / 12u);
    let local = (uy % 12u) * 12u + (ux % 12u);
    let tok = (bi * n_win + wi) * 144u + local;
    dst[idx] += src0[tok * c + ch];
}

// Swin PatchMerging gather (even H, W): [batch, h, w, c] -> [batch, h/2, w/2, 4*c]
// Order: [x(2y,2x), x(2y+1,2x), x(2y,2x+1), x(2y+1,2x+1)].
// p.a = h, p.b = w, p.c = c, p.d = batch
@compute @workgroup_size(256)
fn swin_patch_merge(@builtin(workgroup_id) wg: vec3<u32>, @builtin(num_workgroups) nw: vec3<u32>, @builtin(local_invocation_index) lid: u32) {
    let h = p.a;
    let w = p.b;
    let c = p.c;
    let oh = h / 2u;
    let ow = w / 2u;
    let c4 = 4u * c;
    let total = p.d * oh * ow * c4;
    let idx = lin_idx(wg, nw, lid);
    if (idx >= total) {
        return;
    }
    let oc = idx % c4;
    let pix_g = idx / c4;
    let q = oc / c;
    let ch = oc % c;
    let bi = pix_g / (oh * ow);
    let pix = pix_g % (oh * ow);
    let oy = pix / ow;
    let ox = pix % ow;
    let dy = q & 1u;
    let dx = q >> 1u;
    dst[idx] = src0[((bi * h + 2u * oy + dy) * w + (2u * ox + dx)) * c + ch];
}

// ---------------------------------------------------------------------------------------------------------------------
// Batched coalesced InstanceNorm2d + GELU (erf)

// Pass 1a: tile sum over H*W for each (batch, channel).
// Grid: (ceil(c / 128), T, batch). p.a = hw, p.b = c, p.c = T, p.d = batch.
@compute @workgroup_size(128)
fn inorm_mean_tile(@builtin(workgroup_id) wg: vec3<u32>, @builtin(local_invocation_index) lid: u32) {
    let ch = wg.x * 128u + lid;
    let hw = p.a;
    let c = p.b;
    let tiles = p.c;
    let bi = wg.z;
    if (ch >= c || bi >= p.d) {
        return;
    }
    let chunk = (hw + tiles - 1u) / tiles;
    let start = wg.y * chunk;
    let end = min(start + chunk, hw);
    let b_base = bi * hw * c;
    var sum = 0.0;
    for (var pix = start; pix < end; pix++) {
        sum += src0[b_base + pix * c + ch];
    }
    dst[(bi * tiles + wg.y) * c + ch] = sum;
}

// Pass 1b: reduce partial [batch, T, c] -> stats [(bi * c + ch) * 2] = mean.
@compute @workgroup_size(128)
fn inorm_mean_reduce(@builtin(workgroup_id) wg: vec3<u32>, @builtin(local_invocation_index) lid: u32) {
    let ch = wg.x * 128u + lid;
    let hw = p.a;
    let c = p.b;
    let tiles = p.c;
    let bi = wg.z;
    if (ch >= c || bi >= p.d) {
        return;
    }
    let p_base = bi * tiles * c;
    var sum = 0.0;
    for (var t = 0u; t < tiles; t++) {
        sum += src0[p_base + t * c + ch];
    }
    dst[(bi * c + ch) * 2u] = sum / f32(hw);
}

// Pass 2a: tile sum of (x - mean)^2 over H*W for each (batch, channel).
@compute @workgroup_size(128)
fn inorm_var_tile(@builtin(workgroup_id) wg: vec3<u32>, @builtin(local_invocation_index) lid: u32) {
    let ch = wg.x * 128u + lid;
    let hw = p.a;
    let c = p.b;
    let tiles = p.c;
    let bi = wg.z;
    if (ch >= c || bi >= p.d) {
        return;
    }
    let mean = src1[(bi * c + ch) * 2u];
    let chunk = (hw + tiles - 1u) / tiles;
    let start = wg.y * chunk;
    let end = min(start + chunk, hw);
    let b_base = bi * hw * c;
    var sum = 0.0;
    for (var pix = start; pix < end; pix++) {
        let d = src0[b_base + pix * c + ch] - mean;
        sum += d * d;
    }
    dst[(bi * tiles + wg.y) * c + ch] = sum;
}

// Pass 2b: reduce partial [batch, T, c] -> stats [(bi * c + ch) * 2 + 1] = inv_std.
@compute @workgroup_size(128)
fn inorm_var_reduce(@builtin(workgroup_id) wg: vec3<u32>, @builtin(local_invocation_index) lid: u32) {
    let ch = wg.x * 128u + lid;
    let hw = p.a;
    let c = p.b;
    let tiles = p.c;
    let bi = wg.z;
    if (ch >= c || bi >= p.d) {
        return;
    }
    let p_base = bi * tiles * c;
    var sum = 0.0;
    for (var t = 0u; t < tiles; t++) {
        sum += src0[p_base + t * c + ch];
    }
    dst[(bi * c + ch) * 2u + 1u] = inverseSqrt(sum / f32(hw) + 1e-5);
}

// Pass 3: in-place InstanceNorm + GELU (erf) on dst [batch, hw, c], reading stats from src0.
// p.a = hw, p.b = c, p.d = batch
@compute @workgroup_size(256)
fn inorm_gelu(@builtin(workgroup_id) wg: vec3<u32>, @builtin(num_workgroups) nw: vec3<u32>, @builtin(local_invocation_index) lid: u32) {
    let b_stride = p.a * p.b;
    let total = p.d * b_stride;
    let idx = lin_idx(wg, nw, lid);
    if (idx >= total) {
        return;
    }
    let bi = idx / b_stride;
    let ch = idx % p.b;
    let sb = (bi * p.b + ch) * 2u;
    let y = (dst[idx] - src0[sb]) * src0[sb + 1u];
    dst[idx] = gelu_erf(y);
}

// ---------------------------------------------------------------------------------------------------------------------
// Elementwise, Mclm, Mcrm, upsampling, and output pooling

// dst[i] = src0[i + p.b] + src1[i + p.c] (p.a = count)
@compute @workgroup_size(256)
fn add_elem(@builtin(workgroup_id) wg: vec3<u32>, @builtin(num_workgroups) nw: vec3<u32>, @builtin(local_invocation_index) lid: u32) {
    let idx = lin_idx(wg, nw, lid);
    if (idx >= p.a) {
        return;
    }
    dst[idx] = src0[idx + p.b] + src1[idx + p.c];
}

// Mclm multi-scale avg pool on stitched 32×32 `loc` (first 4 items of e5 [5, 16, 16, 128]) -> pools [276, 128].
// Tokens 0..256: 2×2 pool (16×16); 256..272: 8×8 pool (4×4); 272..276: 16×16 pool (2×2).
@compute @workgroup_size(256)
fn mclm_pool(@builtin(workgroup_id) wg: vec3<u32>, @builtin(num_workgroups) nw: vec3<u32>, @builtin(local_invocation_index) lid: u32) {
    let c = 128u;
    let total = 276u * c;
    let idx = lin_idx(wg, nw, lid);
    if (idx >= total) {
        return;
    }
    let ch = idx % c;
    let tok = idx / c;
    var k: u32;
    var grid: u32;
    var local_t: u32;
    if (tok < 256u) {
        k = 2u; grid = 16u; local_t = tok;
    } else if (tok < 272u) {
        k = 8u; grid = 4u; local_t = tok - 256u;
    } else {
        k = 16u; grid = 2u; local_t = tok - 272u;
    }
    let gy = (local_t / grid) * k;
    let gx = (local_t % grid) * k;
    var sum = 0.0;
    for (var dy = 0u; dy < k; dy++) {
        let sy = gy + dy;
        let qy = sy / 16u;
        let ly = sy % 16u;
        for (var dx = 0u; dx < k; dx++) {
            let sx = gx + dx;
            let qx = sx / 16u;
            let lx = sx % 16u;
            let q = qy * 2u + qx;
            sum += src0[((q * 16u + ly) * 16u + lx) * c + ch];
        }
    }
    dst[idx] = sum / f32(k * k);
}

// Split Mclm `g2` [16, 16, 128] into 4 sub-quadrants [4, 64, 128] (8×8 each).
@compute @workgroup_size(256)
fn mclm_split_glb(@builtin(workgroup_id) wg: vec3<u32>, @builtin(num_workgroups) nw: vec3<u32>, @builtin(local_invocation_index) lid: u32) {
    let c = 128u;
    let total = 4u * 64u * c;
    let idx = lin_idx(wg, nw, lid);
    if (idx >= total) {
        return;
    }
    let ch = idx % c;
    let tok = idx / c;
    let q = tok / 64u;
    let lt = tok % 64u;
    let y = (q / 2u) * 8u + lt / 8u;
    let x = (q % 2u) * 8u + lt % 8u;
    dst[idx] = src0[(y * 16u + x) * c + ch];
}

// Mcrm saliency map: 1×1 conv (128 -> 1) + sigmoid on `glb` (item 4 of src0 [5, H, W, 128]).
// src0: x [5, H, W, 128], src1: sal_w [128], src2: sal_b [1], dst: sal_att [H * W].
// p.a = hw
@compute @workgroup_size(256)
fn mcrm_sal_sigmoid(@builtin(workgroup_id) wg: vec3<u32>, @builtin(num_workgroups) nw: vec3<u32>, @builtin(local_invocation_index) lid: u32) {
    let hw = p.a;
    let pix = lin_idx(wg, nw, lid);
    if (pix >= hw) {
        return;
    }
    let base = (4u * hw + pix) * 128u;
    var acc = src2[0];
    for (var ch = 0u; ch < 128u; ch++) {
        acc = fma(src0[base + ch], src1[ch], acc);
    }
    dst[pix] = 1.0 / (1.0 + exp(-acc));
}

// Mcrm gate local quadrants by 2× nearest-upsampled `sal_att`:
// src0: x [5, H, W, 128], src1: sal_att [H * W], dst: loc_gated [4, H, W, 128].
// p.a = h, p.b = w
@compute @workgroup_size(256)
fn mcrm_gate_loc(@builtin(workgroup_id) wg: vec3<u32>, @builtin(num_workgroups) nw: vec3<u32>, @builtin(local_invocation_index) lid: u32) {
    let h = p.a;
    let w = p.b;
    let hw = h * w;
    let total = 4u * hw * 128u;
    let idx = lin_idx(wg, nw, lid);
    if (idx >= total) {
        return;
    }
    let pix_g = idx / 128u;
    let q = pix_g / hw;
    let pix = pix_g % hw;
    let y = pix / w;
    let x = pix % w;
    let ay = ((q / 2u) * h + y) >> 1u;
    let ax = ((q % 2u) * w + x) >> 1u;
    dst[idx] = src0[idx] * src1[ay * w + ax];
}

// Mcrm multi-scale pool of `glb` (item 4 of src0 [5, H, W, 128]) split into 4 quadrants:
// dst: pools [4, L_tot, 128] where L_tot = (H/2)^2 + (H/4)^2 + (H/8)^2.
// p.a = h (== w), p.b = l_tot
@compute @workgroup_size(256)
fn mcrm_pool(@builtin(workgroup_id) wg: vec3<u32>, @builtin(num_workgroups) nw: vec3<u32>, @builtin(local_invocation_index) lid: u32) {
    let h = p.a;
    let l_tot = p.b;
    let c = 128u;
    let total = 4u * l_tot * c;
    let idx = lin_idx(wg, nw, lid);
    if (idx >= total) {
        return;
    }
    let ch = idx % c;
    let tok_g = idx / c;
    let q = tok_g / l_tot;
    let tok = tok_g % l_tot;
    let s1 = h / 2u;
    let s2 = h / 4u;
    let s3 = h / 8u;
    let n1 = s1 * s1;
    let n2 = s2 * s2;
    var k: u32;
    var grid: u32;
    var lt: u32;
    if (tok < n1) {
        k = 1u; grid = s1; lt = tok;
    } else if (tok < n1 + n2) {
        k = 2u; grid = s2; lt = tok - n1;
    } else {
        k = 4u; grid = s3; lt = tok - n1 - n2;
    }
    let oy = (q / 2u) * s1 + (lt / grid) * k;
    let ox = (q % 2u) * s1 + (lt % grid) * k;
    let glb_base = 4u * h * h;
    var sum = 0.0;
    for (var dy = 0u; dy < k; dy++) {
        for (var dx = 0u; dx < k; dx++) {
            sum += src0[(glb_base + (oy + dy) * h + (ox + dx)) * c + ch];
        }
    }
    dst[idx] = sum / f32(k * k);
}

// Mcrm finalize: writes dst[0..4] = src0 (loc_out [4, H, W, 128]) and
// dst[4] = src1[4] (glb) + nearest_0.5x(stitched(src0)) into [5, H, W, 128].
// p.a = h, p.b = w
@compute @workgroup_size(256)
fn mcrm_merge_glb(@builtin(workgroup_id) wg: vec3<u32>, @builtin(num_workgroups) nw: vec3<u32>, @builtin(local_invocation_index) lid: u32) {
    let h = p.a;
    let w = p.b;
    let hw = h * w;
    let c = 128u;
    let total = 5u * hw * c;
    let idx = lin_idx(wg, nw, lid);
    if (idx >= total) {
        return;
    }
    let ch = idx % c;
    let pix_g = idx / c;
    let bi = pix_g / hw;
    if (bi < 4u) {
        dst[idx] = src0[idx];
    } else {
        let pix = pix_g % hw;
        let y = pix / w;
        let x = pix % w;
        let sy = 2u * y;
        let sx = 2u * x;
        let qy = sy / h;
        let qx = sx / w;
        let ly = sy - qy * h;
        let lx = sx - qx * w;
        let q = qy * 2u + qx;
        dst[idx] = src1[idx] + src0[((q * h + ly) * w + lx) * c + ch];
    }
}

// Batched PyTorch/candle `upsample_bilinear2d(oh, ow, align_corners=false)` on NHWC
// [batch, ih, iw, c] -> [batch, oh, ow, c], optionally adding `src1` when `p.g != 0`.
// p.a = ih, p.b = iw, p.c = oh, p.d = ow, p.e = c, p.f = batch, p.g = add_src1 (0/1)
@compute @workgroup_size(256)
fn upsample_bilinear(@builtin(workgroup_id) wg: vec3<u32>, @builtin(num_workgroups) nw: vec3<u32>, @builtin(local_invocation_index) lid: u32) {
    let ih = p.a;
    let iw = p.b;
    let oh = p.c;
    let ow = p.d;
    let c = p.e;
    let ohw = oh * ow;
    let ihw = ih * iw;
    let total = p.f * ohw * c;
    let idx = lin_idx(wg, nw, lid);
    if (idx >= total) {
        return;
    }
    let ch = idx % c;
    let pix_g = idx / c;
    let bi = pix_g / ohw;
    let pix = pix_g % ohw;
    let oy = pix / ow;
    let ox = pix % ow;
    let sy = clamp((f32(oy) + 0.5) * (f32(ih) / f32(oh)) - 0.5, 0.0, f32(ih - 1u));
    let sx = clamp((f32(ox) + 0.5) * (f32(iw) / f32(ow)) - 0.5, 0.0, f32(iw - 1u));
    let y0 = u32(floor(sy));
    let x0 = u32(floor(sx));
    let y1 = min(y0 + 1u, ih - 1u);
    let x1 = min(x0 + 1u, iw - 1u);
    let fy = sy - f32(y0);
    let fx = sx - f32(x0);
    let b_in = bi * ihw;
    let v00 = src0[(b_in + y0 * iw + x0) * c + ch];
    let v01 = src0[(b_in + y0 * iw + x1) * c + ch];
    let v10 = src0[(b_in + y1 * iw + x0) * c + ch];
    let v11 = src0[(b_in + y1 * iw + x1) * c + ch];
    let top = v00 + (v01 - v00) * fx;
    let bot = v10 + (v11 - v10) * fx;
    var val = top + (bot - top) * fy;
    if (p.g != 0u) {
        val += src1[idx];
    }
    dst[idx] = val;
}

// Stitch `e1[0..4]` [4, 128, 128, 128] into [256, 256, 128] + bilinear upsample of `e1[4]`.
// src0: e1 [5, 128, 128, 128], dst: out_cat [256, 256, 128].
@compute @workgroup_size(256)
fn stitch_add_upsample_glb(@builtin(workgroup_id) wg: vec3<u32>, @builtin(num_workgroups) nw: vec3<u32>, @builtin(local_invocation_index) lid: u32) {
    let c = 128u;
    let total = 256u * 256u * c;
    let idx = lin_idx(wg, nw, lid);
    if (idx >= total) {
        return;
    }
    let ch = idx % c;
    let pix = idx / c;
    let oy = pix / 256u;
    let ox = pix % 256u;
    let q = (oy / 128u) * 2u + (ox / 128u);
    let loc_val = src0[((q * 128u + (oy % 128u)) * 128u + (ox % 128u)) * c + ch];

    let sy = clamp((f32(oy) + 0.5) * 0.5 - 0.5, 0.0, 127.0);
    let sx = clamp((f32(ox) + 0.5) * 0.5 - 0.5, 0.0, 127.0);
    let y0 = u32(floor(sy));
    let x0 = u32(floor(sx));
    let y1 = min(y0 + 1u, 127u);
    let x1 = min(x0 + 1u, 127u);
    let fy = sy - f32(y0);
    let fx = sx - f32(x0);
    let gb = 4u * 128u * 128u;
    let v00 = src0[(gb + y0 * 128u + x0) * c + ch];
    let v01 = src0[(gb + y0 * 128u + x1) * c + ch];
    let v10 = src0[(gb + y1 * 128u + x0) * c + ch];
    let v11 = src0[(gb + y1 * 128u + x1) * c + ch];
    let top = v00 + (v01 - v00) * fx;
    let bot = v10 + (v11 - v10) * fx;
    dst[idx] = loc_val + top + (bot - top) * fy;
}

// Fused `(src0 + src1).upsample_nearest2d(2 * ih, 2 * iw)` on NHWC [ih, iw, c] -> [2*ih, 2*iw, c].
// p.a = ih, p.b = iw, p.c = c
@compute @workgroup_size(256)
fn add_upsample_2x(@builtin(workgroup_id) wg: vec3<u32>, @builtin(num_workgroups) nw: vec3<u32>, @builtin(local_invocation_index) lid: u32) {
    let ih = p.a;
    let iw = p.b;
    let c = p.c;
    let oh = ih * 2u;
    let ow = iw * 2u;
    let total = oh * ow * c;
    let idx = lin_idx(wg, nw, lid);
    if (idx >= total) {
        return;
    }
    let ch = idx % c;
    let pix = idx / c;
    let iy = (pix / ow) >> 1u;
    let ix = (pix % ow) >> 1u;
    let ipix = (iy * iw + ix) * c + ch;
    dst[idx] = src0[ipix] + src1[ipix];
}

// 2D transpose: src0 [rows, cols] -> dst [cols, rows]. p.a = rows, p.b = cols.
@compute @workgroup_size(256)
fn transpose_2d(@builtin(workgroup_id) wg: vec3<u32>, @builtin(num_workgroups) nw: vec3<u32>, @builtin(local_invocation_index) lid: u32) {
    let rows = p.a;
    let cols = p.b;
    let total = rows * cols;
    let idx = lin_idx(wg, nw, lid);
    if (idx >= total) {
        return;
    }
    let r = idx / cols;
    let c = idx % cols;
    dst[c * rows + r] = src0[idx];
}

var<workgroup> sm_red: array<f32, 256>;

// In-place scaled row softmax on dst [rows, cols]: dst[r, :] = softmax(dst[r, :] * scale).
// One workgroup (256 threads) per row. p.a = rows, p.b = cols, p.c = scale_bits, p.d = grid_x.
@compute @workgroup_size(256)
fn softmax_scale_rows(@builtin(workgroup_id) wg: vec3<u32>, @builtin(local_invocation_index) lid: u32) {
    let row = wg.y * p.d + wg.x;
    if (row >= p.a) {
        return;
    }
    let cols = p.b;
    let scale = bitcast<f32>(p.c);
    let base = row * cols;

    var mx = -3.0e38;
    for (var i = lid; i < cols; i += 256u) {
        let v = dst[base + i] * scale;
        dst[base + i] = v;
        mx = max(mx, v);
    }
    sm_red[lid] = mx;
    workgroupBarrier();
    for (var s = 128u; s > 0u; s >>= 1u) {
        if (lid < s) {
            sm_red[lid] = max(sm_red[lid], sm_red[lid + s]);
        }
        workgroupBarrier();
    }
    let row_max = sm_red[0];
    workgroupBarrier();

    var sum = 0.0;
    for (var i = lid; i < cols; i += 256u) {
        let e = exp(dst[base + i] - row_max);
        dst[base + i] = e;
        sum += e;
    }
    sm_red[lid] = sum;
    workgroupBarrier();
    for (var s = 128u; s > 0u; s >>= 1u) {
        if (lid < s) {
            sm_red[lid] += sm_red[lid + s];
        }
        workgroupBarrier();
    }
    let inv_sum = 1.0 / sm_red[0];
    workgroupBarrier();

    for (var i = lid; i < cols; i += 256u) {
        dst[base + i] *= inv_sum;
    }
}

// 2x2 average pool of channel 0 from NHWC [2*oh, 2*ow, stride] -> [oh * ow].
// p.a = oh, p.b = ow, p.c = stride
@compute @workgroup_size(256)
fn avg_pool2_ch0(@builtin(workgroup_id) wg: vec3<u32>, @builtin(num_workgroups) nw: vec3<u32>, @builtin(local_invocation_index) lid: u32) {
    let oh = p.a;
    let ow = p.b;
    let stride = p.c;
    let total = oh * ow;
    let idx = lin_idx(wg, nw, lid);
    if (idx >= total) {
        return;
    }
    let oy = idx / ow;
    let ox = idx % ow;
    let iw = ow * 2u;
    let p00 = ((oy * 2u) * iw + (ox * 2u)) * stride;
    let p01 = p00 + stride;
    let p10 = p00 + iw * stride;
    let p11 = p10 + stride;
    dst[idx] = 0.25 * (src0[p00] + src0[p01] + src0[p10] + src0[p11]);
}
