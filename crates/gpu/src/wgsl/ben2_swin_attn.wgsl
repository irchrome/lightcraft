// Swin-Base 12x12 window attention (head_dim = 32, N = 144) with precomputed relative
// position bias and optional shifted-window mask, flash style (online softmax, 4 KB shared mem).
// All 16 scores per K-tile stay in scalar registers (no indexed local array spills).

struct P {
    b_win: u32,
    heads: u32,
    n_win: u32,
    shifted: u32,
    _p4: u32,
    _p5: u32,
    _p6: u32,
    _p7: u32,
}

@group(0) @binding(0) var<uniform> p: P;
@group(0) @binding(1) var<storage, read> qkv: array<vec4<f32>>;
@group(0) @binding(2) var<storage, read> rel_bias: array<f32>;
@group(0) @binding(3) var<storage, read> mask: array<f32>;
@group(0) @binding(4) var<storage, read_write> out: array<vec4<f32>>;

const N_TOK: u32 = 144u;
const D4: u32 = 8u;
const KB: u32 = 16u;
const INV_SQRT_32: f32 = 0.1767766952966369;

var<workgroup> Ks: array<vec4<f32>, KB * D4>;
var<workgroup> Vs: array<vec4<f32>, KB * D4>;

fn score_k(
    q0: vec4<f32>, q1: vec4<f32>, q2: vec4<f32>, q3: vec4<f32>,
    q4: vec4<f32>, q5: vec4<f32>, q6: vec4<f32>, q7: vec4<f32>,
    j: u32, rb_idx: u32, mk_idx: u32, shifted: u32,
) -> f32 {
    let kb = j * D4;
    let d = q0 * Ks[kb + 0u] + q1 * Ks[kb + 1u] + q2 * Ks[kb + 2u] + q3 * Ks[kb + 3u]
          + q4 * Ks[kb + 4u] + q5 * Ks[kb + 5u] + q6 * Ks[kb + 6u] + q7 * Ks[kb + 7u];
    var s = d.x + d.y + d.z + d.w + rel_bias[rb_idx];
    if (shifted != 0u) {
        s += mask[mk_idx];
    }
    return s;
}

@compute @workgroup_size(64)
fn main(@builtin(workgroup_id) wg: vec3<u32>, @builtin(local_invocation_index) lid: u32) {
    let win = wg.x / 3u;
    let chunk = wg.x % 3u;
    let head = wg.y;
    if (win >= p.b_win || head >= p.heads) {
        return;
    }
    let qi = chunk * 64u + lid;
    let valid_q = qi < N_TOK;
    let h4 = p.heads * D4;
    let s4 = 3u * h4;
    let tok_base = win * N_TOK;
    let hc = head * D4;

    var q0 = vec4<f32>(0.0); var q1 = vec4<f32>(0.0); var q2 = vec4<f32>(0.0); var q3 = vec4<f32>(0.0);
    var q4 = vec4<f32>(0.0); var q5 = vec4<f32>(0.0); var q6 = vec4<f32>(0.0); var q7 = vec4<f32>(0.0);
    if (valid_q) {
        let qa = (tok_base + qi) * s4 + hc;
        q0 = qkv[qa + 0u] * INV_SQRT_32; q1 = qkv[qa + 1u] * INV_SQRT_32;
        q2 = qkv[qa + 2u] * INV_SQRT_32; q3 = qkv[qa + 3u] * INV_SQRT_32;
        q4 = qkv[qa + 4u] * INV_SQRT_32; q5 = qkv[qa + 5u] * INV_SQRT_32;
        q6 = qkv[qa + 6u] * INV_SQRT_32; q7 = qkv[qa + 7u] * INV_SQRT_32;
    }

    var o0 = vec4<f32>(0.0); var o1 = vec4<f32>(0.0); var o2 = vec4<f32>(0.0); var o3 = vec4<f32>(0.0);
    var o4 = vec4<f32>(0.0); var o5 = vec4<f32>(0.0); var o6 = vec4<f32>(0.0); var o7 = vec4<f32>(0.0);
    var m = -3.0e38;
    var l = 0.0;

    let rb_row = (head * N_TOK + min(qi, N_TOK - 1u)) * N_TOK;
    let mk_row = ((win % p.n_win) * N_TOK + min(qi, N_TOK - 1u)) * N_TOK;

    for (var k0 = 0u; k0 < N_TOK; k0 += KB) {
        for (var e = lid; e < KB * D4; e += 64u) {
            let kt = tok_base + k0 + e / D4;
            let kc = hc + e % D4;
            Ks[e] = qkv[kt * s4 + h4 + kc];
            Vs[e] = qkv[kt * s4 + 2u * h4 + kc];
        }
        workgroupBarrier();

        if (valid_q) {
            let s0  = score_k(q0, q1, q2, q3, q4, q5, q6, q7,  0u, rb_row + k0 +  0u, mk_row + k0 +  0u, p.shifted);
            let s1  = score_k(q0, q1, q2, q3, q4, q5, q6, q7,  1u, rb_row + k0 +  1u, mk_row + k0 +  1u, p.shifted);
            let s2  = score_k(q0, q1, q2, q3, q4, q5, q6, q7,  2u, rb_row + k0 +  2u, mk_row + k0 +  2u, p.shifted);
            let s3  = score_k(q0, q1, q2, q3, q4, q5, q6, q7,  3u, rb_row + k0 +  3u, mk_row + k0 +  3u, p.shifted);
            let s4v = score_k(q0, q1, q2, q3, q4, q5, q6, q7,  4u, rb_row + k0 +  4u, mk_row + k0 +  4u, p.shifted);
            let s5  = score_k(q0, q1, q2, q3, q4, q5, q6, q7,  5u, rb_row + k0 +  5u, mk_row + k0 +  5u, p.shifted);
            let s6  = score_k(q0, q1, q2, q3, q4, q5, q6, q7,  6u, rb_row + k0 +  6u, mk_row + k0 +  6u, p.shifted);
            let s7  = score_k(q0, q1, q2, q3, q4, q5, q6, q7,  7u, rb_row + k0 +  7u, mk_row + k0 +  7u, p.shifted);
            let s8  = score_k(q0, q1, q2, q3, q4, q5, q6, q7,  8u, rb_row + k0 +  8u, mk_row + k0 +  8u, p.shifted);
            let s9  = score_k(q0, q1, q2, q3, q4, q5, q6, q7,  9u, rb_row + k0 +  9u, mk_row + k0 +  9u, p.shifted);
            let s10 = score_k(q0, q1, q2, q3, q4, q5, q6, q7, 10u, rb_row + k0 + 10u, mk_row + k0 + 10u, p.shifted);
            let s11 = score_k(q0, q1, q2, q3, q4, q5, q6, q7, 11u, rb_row + k0 + 11u, mk_row + k0 + 11u, p.shifted);
            let s12 = score_k(q0, q1, q2, q3, q4, q5, q6, q7, 12u, rb_row + k0 + 12u, mk_row + k0 + 12u, p.shifted);
            let s13 = score_k(q0, q1, q2, q3, q4, q5, q6, q7, 13u, rb_row + k0 + 13u, mk_row + k0 + 13u, p.shifted);
            let s14 = score_k(q0, q1, q2, q3, q4, q5, q6, q7, 14u, rb_row + k0 + 14u, mk_row + k0 + 14u, p.shifted);
            let s15 = score_k(q0, q1, q2, q3, q4, q5, q6, q7, 15u, rb_row + k0 + 15u, mk_row + k0 + 15u, p.shifted);

            let top = max(m, max(
                max(max(max(s0, s1), max(s2, s3)), max(max(s4v, s5), max(s6, s7))),
                max(max(max(s8, s9), max(s10, s11)), max(max(s12, s13), max(s14, s15))),
            ));
            let fix = exp(m - top);
            l *= fix;
            o0 *= fix; o1 *= fix; o2 *= fix; o3 *= fix;
            o4 *= fix; o5 *= fix; o6 *= fix; o7 *= fix;

            let w0  = exp(s0  - top); let w1  = exp(s1  - top); let w2  = exp(s2  - top); let w3  = exp(s3  - top);
            let w4  = exp(s4v - top); let w5  = exp(s5  - top); let w6  = exp(s6  - top); let w7  = exp(s7  - top);
            let w8  = exp(s8  - top); let w9  = exp(s9  - top); let w10 = exp(s10 - top); let w11 = exp(s11 - top);
            let w12 = exp(s12 - top); let w13 = exp(s13 - top); let w14 = exp(s14 - top); let w15 = exp(s15 - top);
            l += (w0 + w1 + w2 + w3) + (w4 + w5 + w6 + w7) + (w8 + w9 + w10 + w11) + (w12 + w13 + w14 + w15);

            o0 = fma(vec4<f32>(w0), Vs[0u], fma(vec4<f32>(w1), Vs[8u], fma(vec4<f32>(w2), Vs[16u], fma(vec4<f32>(w3), Vs[24u],
                 fma(vec4<f32>(w4), Vs[32u], fma(vec4<f32>(w5), Vs[40u], fma(vec4<f32>(w6), Vs[48u], fma(vec4<f32>(w7), Vs[56u], o0))))))));
            o0 = fma(vec4<f32>(w8), Vs[64u], fma(vec4<f32>(w9), Vs[72u], fma(vec4<f32>(w10), Vs[80u], fma(vec4<f32>(w11), Vs[88u],
                 fma(vec4<f32>(w12), Vs[96u], fma(vec4<f32>(w13), Vs[104u], fma(vec4<f32>(w14), Vs[112u], fma(vec4<f32>(w15), Vs[120u], o0))))))));

            o1 = fma(vec4<f32>(w0), Vs[1u], fma(vec4<f32>(w1), Vs[9u], fma(vec4<f32>(w2), Vs[17u], fma(vec4<f32>(w3), Vs[25u],
                 fma(vec4<f32>(w4), Vs[33u], fma(vec4<f32>(w5), Vs[41u], fma(vec4<f32>(w6), Vs[49u], fma(vec4<f32>(w7), Vs[57u], o1))))))));
            o1 = fma(vec4<f32>(w8), Vs[65u], fma(vec4<f32>(w9), Vs[73u], fma(vec4<f32>(w10), Vs[81u], fma(vec4<f32>(w11), Vs[89u],
                 fma(vec4<f32>(w12), Vs[97u], fma(vec4<f32>(w13), Vs[105u], fma(vec4<f32>(w14), Vs[113u], fma(vec4<f32>(w15), Vs[121u], o1))))))));

            o2 = fma(vec4<f32>(w0), Vs[2u], fma(vec4<f32>(w1), Vs[10u], fma(vec4<f32>(w2), Vs[18u], fma(vec4<f32>(w3), Vs[26u],
                 fma(vec4<f32>(w4), Vs[34u], fma(vec4<f32>(w5), Vs[42u], fma(vec4<f32>(w6), Vs[50u], fma(vec4<f32>(w7), Vs[58u], o2))))))));
            o2 = fma(vec4<f32>(w8), Vs[66u], fma(vec4<f32>(w9), Vs[74u], fma(vec4<f32>(w10), Vs[82u], fma(vec4<f32>(w11), Vs[90u],
                 fma(vec4<f32>(w12), Vs[98u], fma(vec4<f32>(w13), Vs[106u], fma(vec4<f32>(w14), Vs[114u], fma(vec4<f32>(w15), Vs[122u], o2))))))));

            o3 = fma(vec4<f32>(w0), Vs[3u], fma(vec4<f32>(w1), Vs[11u], fma(vec4<f32>(w2), Vs[19u], fma(vec4<f32>(w3), Vs[27u],
                 fma(vec4<f32>(w4), Vs[35u], fma(vec4<f32>(w5), Vs[43u], fma(vec4<f32>(w6), Vs[51u], fma(vec4<f32>(w7), Vs[59u], o3))))))));
            o3 = fma(vec4<f32>(w8), Vs[67u], fma(vec4<f32>(w9), Vs[75u], fma(vec4<f32>(w10), Vs[83u], fma(vec4<f32>(w11), Vs[91u],
                 fma(vec4<f32>(w12), Vs[99u], fma(vec4<f32>(w13), Vs[107u], fma(vec4<f32>(w14), Vs[115u], fma(vec4<f32>(w15), Vs[123u], o3))))))));

            o4 = fma(vec4<f32>(w0), Vs[4u], fma(vec4<f32>(w1), Vs[12u], fma(vec4<f32>(w2), Vs[20u], fma(vec4<f32>(w3), Vs[28u],
                 fma(vec4<f32>(w4), Vs[36u], fma(vec4<f32>(w5), Vs[44u], fma(vec4<f32>(w6), Vs[52u], fma(vec4<f32>(w7), Vs[60u], o4))))))));
            o4 = fma(vec4<f32>(w8), Vs[68u], fma(vec4<f32>(w9), Vs[76u], fma(vec4<f32>(w10), Vs[84u], fma(vec4<f32>(w11), Vs[92u],
                 fma(vec4<f32>(w12), Vs[100u], fma(vec4<f32>(w13), Vs[108u], fma(vec4<f32>(w14), Vs[116u], fma(vec4<f32>(w15), Vs[124u], o4))))))));

            o5 = fma(vec4<f32>(w0), Vs[5u], fma(vec4<f32>(w1), Vs[13u], fma(vec4<f32>(w2), Vs[21u], fma(vec4<f32>(w3), Vs[29u],
                 fma(vec4<f32>(w4), Vs[37u], fma(vec4<f32>(w5), Vs[45u], fma(vec4<f32>(w6), Vs[53u], fma(vec4<f32>(w7), Vs[61u], o5))))))));
            o5 = fma(vec4<f32>(w8), Vs[69u], fma(vec4<f32>(w9), Vs[77u], fma(vec4<f32>(w10), Vs[85u], fma(vec4<f32>(w11), Vs[93u],
                 fma(vec4<f32>(w12), Vs[101u], fma(vec4<f32>(w13), Vs[109u], fma(vec4<f32>(w14), Vs[117u], fma(vec4<f32>(w15), Vs[125u], o5))))))));

            o6 = fma(vec4<f32>(w0), Vs[6u], fma(vec4<f32>(w1), Vs[14u], fma(vec4<f32>(w2), Vs[22u], fma(vec4<f32>(w3), Vs[30u],
                 fma(vec4<f32>(w4), Vs[38u], fma(vec4<f32>(w5), Vs[46u], fma(vec4<f32>(w6), Vs[54u], fma(vec4<f32>(w7), Vs[62u], o6))))))));
            o6 = fma(vec4<f32>(w8), Vs[70u], fma(vec4<f32>(w9), Vs[78u], fma(vec4<f32>(w10), Vs[86u], fma(vec4<f32>(w11), Vs[94u],
                 fma(vec4<f32>(w12), Vs[102u], fma(vec4<f32>(w13), Vs[110u], fma(vec4<f32>(w14), Vs[118u], fma(vec4<f32>(w15), Vs[126u], o6))))))));

            o7 = fma(vec4<f32>(w0), Vs[7u], fma(vec4<f32>(w1), Vs[15u], fma(vec4<f32>(w2), Vs[23u], fma(vec4<f32>(w3), Vs[31u],
                 fma(vec4<f32>(w4), Vs[39u], fma(vec4<f32>(w5), Vs[47u], fma(vec4<f32>(w6), Vs[55u], fma(vec4<f32>(w7), Vs[63u], o7))))))));
            o7 = fma(vec4<f32>(w8), Vs[71u], fma(vec4<f32>(w9), Vs[79u], fma(vec4<f32>(w10), Vs[87u], fma(vec4<f32>(w11), Vs[95u],
                 fma(vec4<f32>(w12), Vs[103u], fma(vec4<f32>(w13), Vs[111u], fma(vec4<f32>(w14), Vs[119u], fma(vec4<f32>(w15), Vs[127u], o7))))))));

            m = top;
        }
        workgroupBarrier();
    }

    if (valid_q) {
        let inv_l = 1.0 / l;
        let oa = (tok_base + qi) * h4 + hc;
        out[oa + 0u] = o0 * inv_l; out[oa + 1u] = o1 * inv_l;
        out[oa + 2u] = o2 * inv_l; out[oa + 3u] = o3 * inv_l;
        out[oa + 4u] = o4 * inv_l; out[oa + 5u] = o5 * inv_l;
        out[oa + 6u] = o6 * inv_l; out[oa + 7u] = o7 * inv_l;
    }
}
