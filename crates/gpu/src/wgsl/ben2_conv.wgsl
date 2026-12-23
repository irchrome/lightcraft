// Batch-aware A-tile loader for 3 x 3 padding-1 stride-1 convolutions in `BEN2`,
// spliced into `sam3_matmul.wgsl` in place of its dense `load_a`.
//
//   X  [batch * side², cin]  NHWC, cin a multiple of 4, side a power of 2
//   A  [batch * side², 9 * cin]  virtual im2col matrix
//   W  [cout, 9 * cin]  weights in (tap = ky * 3 + kx, ci) order
//
// `p.side` holds `side` (power of 2); `p.pad` holds `log2(side)` (so pixel/batch indexing uses shifts).

fn load_a(m0: u32, k0: u32, e: u32) -> vec4<f32> {
    let m = m0 + e / KV;
    let kq = k0 / 4u + e % KV;
    let k4 = p.k / 4u;
    if (m >= p.m || kq >= k4) {
        return vec4<f32>(0.0);
    }
    let sh = p.pad;
    let side = p.side;
    let side_mask = side - 1u;
    let hw_sh = sh + sh;
    let hw_mask = (1u << hw_sh) - 1u;
    let b = m >> hw_sh;
    let pix = m & hw_mask;
    let c4 = k4 / 9u;
    let tap = kq / c4;
    let ci4 = kq - tap * c4;
    let ty = u32(tap >= 3u) + u32(tap >= 6u);
    let tx = tap - ty * 3u;
    let row = i32(pix >> sh) + i32(ty) - 1;
    let col = i32(pix & side_mask) + i32(tx) - 1;
    if (row < 0 || col < 0 || row >= i32(side) || col >= i32(side)) {
        return vec4<f32>(0.0);
    }
    return x[(((b << hw_sh) + (u32(row) << sh) + u32(col)) * c4) + ci4];
}
