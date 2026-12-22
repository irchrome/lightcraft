// Elementwise, layout, InstanceNorm+GELU, upsample, and output-pool kernels for `BEN2`'s wgpu decoder head.
// All feature tensors are NHWC (channels innermost, f32).

struct P {
    a: u32,
    b: u32,
    c: u32,
    d: u32,
    e: u32,
    f: u32,
    _p0: u32,
    _p1: u32,
}

@group(0) @binding(0) var<uniform> p: P;
@group(0) @binding(1) var<storage, read> src0: array<f32>;
@group(0) @binding(2) var<storage, read> src1: array<f32>;
@group(0) @binding(3) var<storage, read_write> dst: array<f32>;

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

// Coalesced Pass 1a of InstanceNorm2d: tile sum over H*W.
// Grid: (ceil(c / 128), T) where T = p.c. Workgroup size: 128 (adjacent threads read adjacent channels!).
// src0: NHWC [h, w, c], dst: partial [T * c]. p.a = hw, p.b = c, p.c = T.
@compute @workgroup_size(128)
fn inorm_mean_tile(@builtin(workgroup_id) wg: vec3<u32>, @builtin(local_invocation_index) lid: u32) {
    let ch = wg.x * 128u + lid;
    let hw = p.a;
    let c = p.b;
    let tiles = p.c;
    if (ch >= c) {
        return;
    }
    let chunk = (hw + tiles - 1u) / tiles;
    let start = wg.y * chunk;
    let end = min(start + chunk, hw);
    var sum = 0.0;
    for (var pix = start; pix < end; pix++) {
        sum += src0[pix * c + ch];
    }
    dst[wg.y * c + ch] = sum;
}

// Coalesced Pass 1b: reduce partial [T * c] -> stats[2 * ch] = mean.
// src0: partial [T * c], dst: stats [2 * c]. p.a = hw, p.b = c, p.c = T.
@compute @workgroup_size(128)
fn inorm_mean_reduce(@builtin(workgroup_id) wg: vec3<u32>, @builtin(local_invocation_index) lid: u32) {
    let ch = wg.x * 128u + lid;
    let hw = p.a;
    let c = p.b;
    let tiles = p.c;
    if (ch >= c) {
        return;
    }
    var sum = 0.0;
    for (var t = 0u; t < tiles; t++) {
        sum += src0[t * c + ch];
    }
    dst[2u * ch] = sum / f32(hw);
}

// Coalesced Pass 2a: tile sum of (x - mean)^2 over H*W.
// src0: NHWC [h, w, c], src1: stats [2 * c], dst: partial [T * c]. p.a = hw, p.b = c, p.c = T.
@compute @workgroup_size(128)
fn inorm_var_tile(@builtin(workgroup_id) wg: vec3<u32>, @builtin(local_invocation_index) lid: u32) {
    let ch = wg.x * 128u + lid;
    let hw = p.a;
    let c = p.b;
    let tiles = p.c;
    if (ch >= c) {
        return;
    }
    let mean = src1[2u * ch];
    let chunk = (hw + tiles - 1u) / tiles;
    let start = wg.y * chunk;
    let end = min(start + chunk, hw);
    var sum = 0.0;
    for (var pix = start; pix < end; pix++) {
        let d = src0[pix * c + ch] - mean;
        sum += d * d;
    }
    dst[wg.y * c + ch] = sum;
}

// Coalesced Pass 2b: reduce partial [T * c] -> stats[2 * ch + 1] = inv_std.
// src0: partial [T * c], dst: stats [2 * c]. p.a = hw, p.b = c, p.c = T.
@compute @workgroup_size(128)
fn inorm_var_reduce(@builtin(workgroup_id) wg: vec3<u32>, @builtin(local_invocation_index) lid: u32) {
    let ch = wg.x * 128u + lid;
    let hw = p.a;
    let c = p.b;
    let tiles = p.c;
    if (ch >= c) {
        return;
    }
    var sum = 0.0;
    for (var t = 0u; t < tiles; t++) {
        sum += src0[t * c + ch];
    }
    dst[2u * ch + 1u] = inverseSqrt(sum / f32(hw) + 1e-5);
}

// Pass 3 of InstanceNorm2d + GELU (erf): in-place on dst (NHWC [h, w, c]), reading stats from src0.
// p.a = hw, p.b = c
@compute @workgroup_size(256)
fn inorm_gelu(@builtin(workgroup_id) wg: vec3<u32>, @builtin(num_workgroups) nw: vec3<u32>, @builtin(local_invocation_index) lid: u32) {
    let total = p.a * p.b;
    let idx = lin_idx(wg, nw, lid);
    if (idx >= total) {
        return;
    }
    let ch = idx % p.b;
    let y = (dst[idx] - src0[2u * ch]) * src0[2u * ch + 1u];
    dst[idx] = gelu_erf(y);
}

// PyTorch/candle `upsample_bilinear2d(oh, ow, align_corners=false)` on NHWC [ih, iw, c] -> [oh, ow, c].
// p.a = ih, p.b = iw, p.c = oh, p.d = ow, p.e = c
@compute @workgroup_size(256)
fn upsample_bilinear(@builtin(workgroup_id) wg: vec3<u32>, @builtin(num_workgroups) nw: vec3<u32>, @builtin(local_invocation_index) lid: u32) {
    let ih = p.a;
    let iw = p.b;
    let oh = p.c;
    let ow = p.d;
    let c = p.e;
    let total = oh * ow * c;
    let idx = lin_idx(wg, nw, lid);
    if (idx >= total) {
        return;
    }
    let ch = idx % c;
    let pix = idx / c;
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
    let v00 = src0[(y0 * iw + x0) * c + ch];
    let v01 = src0[(y0 * iw + x1) * c + ch];
    let v10 = src0[(y1 * iw + x0) * c + ch];
    let v11 = src0[(y1 * iw + x1) * c + ch];
    let top = v00 + (v01 - v00) * fx;
    let bot = v10 + (v11 - v10) * fx;
    dst[idx] = top + (bot - top) * fy;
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
