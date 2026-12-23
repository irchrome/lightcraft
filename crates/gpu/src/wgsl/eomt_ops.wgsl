// Small elementwise, patch im2col, transposed-conv unshuffle, and depthwise 3×3 kernels for `EoMT`.
// Shares the 5-binding layout of `sam3_ops.wgsl`:
//   binding 0: uniform P (8 × u32)
//   binding 1: src0 (read)
//   binding 2: src1 (read)
//   binding 3: src2 (read)
//   binding 4: dst  (read_write)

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

// Extract `[1600, 768]` patch im2col rows from NCHW `[3, 640, 640]` pixels (patch = 16, grid = 40).
// Matches `patch_embeddings.projection.weight` [768, 3, 16, 16].
@compute @workgroup_size(256)
fn eomt_patch_im2col(@builtin(workgroup_id) wg: vec3<u32>, @builtin(num_workgroups) nw: vec3<u32>, @builtin(local_invocation_index) lid: u32) {
    let total = 1600u * 768u;
    let idx = lin_idx(wg, nw, lid);
    if (idx >= total) {
        return;
    }
    let k = idx % 768u;
    let tok = idx / 768u;
    let ch = k / 256u;
    let rem = k % 256u;
    let ky = rem / 16u;
    let kx = rem % 16u;
    let py = (tok / 40u) * 16u + ky;
    let px = (tok % 40u) * 16u + kx;
    dst[idx] = src0[(ch * 640u + py) * 640u + px];
}

// LayerScale residual add in place: dst[i] += src0[i] * src1[i % c].
// p.a = total, p.b = c
@compute @workgroup_size(256)
fn layer_scale_add(@builtin(workgroup_id) wg: vec3<u32>, @builtin(num_workgroups) nw: vec3<u32>, @builtin(local_invocation_index) lid: u32) {
    let idx = lin_idx(wg, nw, lid);
    if (idx >= p.a) {
        return;
    }
    dst[idx] += src0[idx] * src1[idx % p.b];
}

// Unshuffle 2×2 stride-2 transposed-conv matmul output `[ih * iw, 4 * c]` -> `[2 * ih, 2 * iw, c]` NHWC.
// Input column order per pixel is `(ky * 2 + kx) * c + ch`.
// p.a = ih, p.b = iw, p.c = c
@compute @workgroup_size(256)
fn unshuffle_2x(@builtin(workgroup_id) wg: vec3<u32>, @builtin(num_workgroups) nw: vec3<u32>, @builtin(local_invocation_index) lid: u32) {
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
    let oy = pix / ow;
    let ox = pix % ow;
    let iy = oy >> 1u;
    let ix = ox >> 1u;
    let q = (oy & 1u) * 2u + (ox & 1u);
    dst[idx] = src0[(iy * iw + ix) * (4u * c) + q * c + ch];
}

// Depthwise 3×3 padding-1 convolution on NHWC `src0` [h, w, c] with weights `src1` [9, c] (tap * c + ch).
// p.a = h, p.b = w, p.c = c
@compute @workgroup_size(256)
fn dw_conv3x3(@builtin(workgroup_id) wg: vec3<u32>, @builtin(num_workgroups) nw: vec3<u32>, @builtin(local_invocation_index) lid: u32) {
    let h = p.a;
    let w = p.b;
    let c = p.c;
    let total = h * w * c;
    let idx = lin_idx(wg, nw, lid);
    if (idx >= total) {
        return;
    }
    let ch = idx % c;
    let pix = idx / c;
    let y = i32(pix / w);
    let x = i32(pix % w);
    let hi = i32(h);
    let wi = i32(w);
    var acc = 0.0;
    for (var dy: i32 = -1; dy <= 1; dy++) {
        let sy = y + dy;
        if (sy < 0 || sy >= hi) {
            continue;
        }
        let tap_y = u32(dy + 1) * 3u;
        let row_base = u32(sy) * w;
        for (var dx: i32 = -1; dx <= 1; dx++) {
            let sx = x + dx;
            if (sx < 0 || sx >= wi) {
                continue;
            }
            let tap = tap_y + u32(dx + 1);
            acc = fma(src0[(row_base + u32(sx)) * c + ch], src1[tap * c + ch], acc);
        }
    }
    dst[idx] = acc;
}
