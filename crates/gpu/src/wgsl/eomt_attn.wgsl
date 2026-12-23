// Multi-head flash self-attention for `EoMT` (head_dim = 64, arbitrary token count e.g. 1605 / 1805).
// Same unrolled online-softmax template pattern as `sam3_attention.wgsl`, scaling Q by 1/sqrt(64) on load.
//
//   qkv  [tokens, 3 * hidden]  as vec4<f32> (per token: q | k | v)
//   out  [tokens, hidden]      as vec4<f32>
//
// Dispatch: (ceil(tokens / 64), heads, 1), workgroup_size(64).

struct P {
    tokens: u32,
    stride: u32,
    hidden: u32,
    _p3: u32,
    _p4: u32,
    _p5: u32,
    _p6: u32,
    _p7: u32,
}

@group(0) @binding(0) var<uniform> p: P;
@group(0) @binding(1) var<storage, read> qkv: array<vec4<f32>>;
@group(0) @binding(4) var<storage, read_write> out: array<vec4<f32>>;

const D4: u32 = 16u;
const KB: u32 = {{KB}}u;
const INV_SQRT_64: f32 = 0.125;

var<workgroup> Ks: array<vec4<f32>, KB * D4>;
var<workgroup> Vs: array<vec4<f32>, KB * D4>;

@compute @workgroup_size(64)
fn main(@builtin(workgroup_id) wg: vec3<u32>, @builtin(local_invocation_index) lid: u32) {
    let head = wg.y;
    let qw = wg.x * 64u;
    let tq = qw + lid;
    let valid_q = tq < p.tokens;
    let s4 = p.stride / 4u;
    let h4 = p.hidden / 4u;
    if (qw >= p.tokens) {
        return;
    }
    let qa = min(tq, p.tokens - 1u) * s4 + head * D4;

{{DECL}}
    var m = -3.0e38;
    var l = 0.0;

    for (var k0 = 0u; k0 < p.tokens; k0 += KB) {
        for (var e = lid; e < KB * D4; e += 64u) {
            let kt = k0 + e / D4;
            let c = head * D4 + e % D4;
            if (kt < p.tokens) {
                Ks[e] = qkv[kt * s4 + h4 + c];
                Vs[e] = qkv[kt * s4 + 2u * h4 + c];
            } else {
                Ks[e] = vec4<f32>(0.0);
                Vs[e] = vec4<f32>(0.0);
            }
        }
        workgroupBarrier();

        if (valid_q) {
            var top = m;
{{SCORES}}
            let fix = exp(m - top);
            l *= fix;
{{RESCALE}}
{{ACCUMULATE}}
            m = top;
        }
        workgroupBarrier();
    }

    if (valid_q) {
        let r = 1.0 / l;
        let oa = tq * h4 + head * D4;
{{STORE}}
    }
}
