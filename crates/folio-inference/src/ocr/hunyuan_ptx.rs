//! Pure PTX 8.0 Tensor Core + Bandwidth-Optimal Decode GEMV kernels for HunyuanOCR (`Q8_0`).
//!
//! JIT-compiled directly by Windows `nvcuda.dll` (SM >= 8.0) with zero CUDA Toolkit / cuBLAS
//! dependencies.

use std::fmt::Write;

pub(crate) fn build_hunyuan_ptx() -> String {
    let mut ptx = String::with_capacity(128 * 1024);
    ptx.push_str(".version 8.0\n.target sm_80\n.address_size 64\n\n");
    ptx.push_str(KERNEL_DEQUANT_SOA_Q8_F16);
    emit_gemm_f16_64x128_f32acc(&mut ptx, "hy_gemm_f16_64x128", false);
    emit_gemm_f16_64x128_f32acc(&mut ptx, "hy_gemm_f16_64x128_res", true);
    ptx.push_str(KERNEL_ADD_BIAS_F16);
    ptx.push_str(KERNEL_ADD_BIAS_RES_F16);
    ptx.push_str(KERNEL_ADD_BIAS_POS_F16);
    ptx.push_str(KERNEL_GELU_TANH_BIAS_F16);
    ptx.push_str(KERNEL_LAYERNORM_F16);
    ptx.push_str(KERNEL_RMSNORM_F16);
    ptx.push_str(KERNEL_VIT_ATTN_F16);
    ptx.push_str(KERNEL_SPATIAL_MERGE_2X2_F16);
    ptx.push_str(KERNEL_APPEND_NEWLINE_F16);
    ptx.push_str(KERNEL_WRAP_IMG_TOKENS_F16);
    ptx.push_str(KERNEL_XDROPE_QK_NORM_F16);
    ptx.push_str(KERNEL_COPY_KV_F16);
    ptx.push_str(KERNEL_CAUSAL_GQA_PREFILL_F16);
    ptx.push_str(KERNEL_GQA_DECODE_ATTN_F16);
    ptx.push_str(KERNEL_SWIGLU_F16);
    ptx.push_str(KERNEL_EMBED_LOOKUP_Q8_F16);
    ptx.push_str(KERNEL_GEMV_QKV_Q8_F16);
    ptx.push_str(KERNEL_GEMV_GATE_UP_SWIGLU_Q8_F16);
    emit_gemv_q8_smem(&mut ptx, "hy_gemv_q8_f16_res", GemvOut::F16Res);
    emit_gemv_q8_smem(&mut ptx, "hy_gemv_q8_f32", GemvOut::F32);
    ptx.push_str(KERNEL_ARGMAX_F32_STAGE1);
    ptx.push_str(KERNEL_ARGMAX_F32_STAGE2);
    ptx
}

const KERNEL_DEQUANT_SOA_Q8_F16: &str = r#"
.visible .entry hy_dequant_soa_q8_f16(
    .param .u64 pQs,
    .param .u64 pD,
    .param .u64 pOut,
    .param .u32 pN8
) {
    .reg .u64 %rQs, %rD, %rOut, %off;
    .reg .u32 %n8, %idx, %blk, %q0, %q1, %s0;
    .reg .s32 %i0, %i1, %i2, %i3;
    .reg .b16 %dh;
    .reg .f32 %df, %f0, %f1, %f2, %f3;
    .reg .b32 %h0, %h1, %h2, %h3;
    .reg .pred %p0;

    ld.param.u64 %rQs, [pQs];
    ld.param.u64 %rD, [pD];
    ld.param.u64 %rOut, [pOut];
    ld.param.u32 %n8, [pN8];

    mov.u32 %idx, %ctaid.x;
    mov.u32 %s0, %tid.x;
    mad.lo.u32 %idx, %idx, 256, %s0;
    setp.ge.u32 %p0, %idx, %n8;
    @%p0 bra DONE;

    shr.u32 %blk, %idx, 2;
    cvt.u64.u32 %off, %blk;
    shl.b64 %off, %off, 1;
    add.u64 %off, %rD, %off;
    ld.global.nc.u16 %dh, [%off];
    cvt.f32.f16 %df, %dh;

    cvt.u64.u32 %off, %idx;
    shl.b64 %off, %off, 3;
    add.u64 %off, %rQs, %off;
    ld.global.nc.v2.u32 {%q0, %q1}, [%off];

    bfe.s32 %i0, %q0, 0, 8;
    bfe.s32 %i1, %q0, 8, 8;
    bfe.s32 %i2, %q0, 16, 8;
    bfe.s32 %i3, %q0, 24, 8;
    cvt.rn.f32.s32 %f0, %i0; mul.f32 %f0, %f0, %df;
    cvt.rn.f32.s32 %f1, %i1; mul.f32 %f1, %f1, %df;
    cvt.rn.f32.s32 %f2, %i2; mul.f32 %f2, %f2, %df;
    cvt.rn.f32.s32 %f3, %i3; mul.f32 %f3, %f3, %df;
    cvt.rn.f16x2.f32 %h0, %f1, %f0;
    cvt.rn.f16x2.f32 %h1, %f3, %f2;

    bfe.s32 %i0, %q1, 0, 8;
    bfe.s32 %i1, %q1, 8, 8;
    bfe.s32 %i2, %q1, 16, 8;
    bfe.s32 %i3, %q1, 24, 8;
    cvt.rn.f32.s32 %f0, %i0; mul.f32 %f0, %f0, %df;
    cvt.rn.f32.s32 %f1, %i1; mul.f32 %f1, %f1, %df;
    cvt.rn.f32.s32 %f2, %i2; mul.f32 %f2, %f2, %df;
    cvt.rn.f32.s32 %f3, %i3; mul.f32 %f3, %f3, %df;
    cvt.rn.f16x2.f32 %h2, %f1, %f0;
    cvt.rn.f16x2.f32 %h3, %f3, %f2;

    cvt.u64.u32 %off, %idx;
    shl.b64 %off, %off, 4;
    add.u64 %off, %rOut, %off;
    st.global.v4.u32 [%off], {%h0, %h1, %h2, %h3};
DONE:
    ret;
}
"#;

/// 2-stage `cp.async` + `ldmatrix` + FP32-accumulating `mma.sync.aligned.m16n8k16` GEMM.
/// Tile: 64x128x32 in 30720 B static shared memory. Computes `C = A * B^T` (optional `+ R`).
/// Requires `K % 32 == 0` and `N % 128 == 0`; supports arbitrary `M >= 1`.
fn emit_gemm_f16_64x128_f32acc(out: &mut String, name: &str, add_res: bool) {
    let res_param = if add_res { "\n    .param .u64 pR," } else { "" };
    let res_load = if add_res { "\n    ld.param.u64 %rR, [pR];" } else { "" };
    let _ = writeln!(
        out,
        r#"
.visible .entry {name}(
    .param .u64 pA,
    .param .u64 pB,
    .param .u64 pC,{res_param}
    .param .u32 pM,
    .param .u32 pN,
    .param .u32 pK
) {{
    .shared .align 16 .b8 smem[30720];

    .reg .u64 %rA, %rB, %rC, %rR, %gA0, %gB0, %gB1, %gC, %gR, %off64, %tmp64;
    .reg .u32 %M, %N, %K, %bx, %by, %ltid, %warp, %lane, %wy, %wx;
    .reg .u32 %row_base, %col_base, %k_idx, %stage, %next_stage;
    .reg .u32 %sA_base, %sB_base, %s_off, %s_ptr;
    .reg .u32 %ld_row, %ld_col, %g_row, %g_col, %t1, %t2, %t3, %t4, %t5, %t6;
    .reg .u32 %sA_rd0, %sA_rd1, %sB_rd0, %sB_rd1;
    .reg .b32 %a<8>, %b<8>, %h0, %h1;
    .reg .f32 %c<32>;
    .reg .pred %p<6>;

    ld.param.u64 %rA, [pA];
    ld.param.u64 %rB, [pB];
    ld.param.u64 %rC, [pC];{res_load}
    ld.param.u32 %M, [pM];
    ld.param.u32 %N, [pN];
    ld.param.u32 %K, [pK];

    mov.u32 %bx, %ctaid.x;
    mov.u32 %by, %ctaid.y;
    mov.u32 %ltid, %tid.x;
    shr.u32 %warp, %ltid, 5;
    and.b32 %lane, %ltid, 31;
    shr.u32 %wy, %warp, 2;
    and.b32 %wx, %warp, 3;

    shl.b32 %col_base, %bx, 7;
    shl.b32 %row_base, %by, 6;"#
    );
    for i in 0..32 {
        let _ = writeln!(out, "    mov.f32 %c{i}, 0f00000000;");
    }
    out.push_str(
        r#"
    shr.u32 %ld_row, %ltid, 2;
    and.b32 %t1, %ltid, 3;
    shl.b32 %ld_col, %t1, 3;
    mul.lo.u32 %t2, %ld_row, 80;
    shl.b32 %t3, %ld_col, 1;
    add.u32 %s_off, %t2, %t3;

    and.b32 %t1, %lane, 15;
    shr.u32 %t2, %lane, 4; shl.b32 %t2, %t2, 4;
    shl.b32 %t3, %wy, 5; add.u32 %t3, %t3, %t1;
    mul.lo.u32 %t3, %t3, 80;
    add.u32 %sA_rd0, %t3, %t2;
    add.u32 %sA_rd1, %sA_rd0, 1280;

    shr.u32 %t4, %lane, 4; shl.b32 %t4, %t4, 3;
    and.b32 %t5, %lane, 7; or.b32 %t4, %t4, %t5;
    shr.u32 %t5, %lane, 3; and.b32 %t5, %t5, 1; shl.b32 %t5, %t5, 4;
    shl.b32 %t6, %wx, 5; add.u32 %t4, %t4, %t6;
    mul.lo.u32 %t4, %t4, 80;
    add.u32 %sB_rd0, %t4, %t5;
    add.u32 %sB_rd1, %sB_rd0, 1280;

    add.u32 %g_row, %row_base, %ld_row;
    setp.lt.u32 %p1, %g_row, %M;
    mul.wide.u32 %off64, %g_row, %K;
    cvt.u64.u32 %tmp64, %ld_col;
    add.u64 %off64, %off64, %tmp64; shl.b64 %off64, %off64, 1;
    add.u64 %gA0, %rA, %off64;

    add.u32 %g_col, %col_base, %ld_row;
    mul.wide.u32 %off64, %g_col, %K;
    add.u64 %off64, %off64, %tmp64; shl.b64 %off64, %off64, 1;
    add.u64 %gB0, %rB, %off64;

    add.u32 %g_col, %g_col, 64;
    mul.wide.u32 %off64, %g_col, %K;
    add.u64 %off64, %off64, %tmp64; shl.b64 %off64, %off64, 1;
    add.u64 %gB1, %rB, %off64;

    mov.u32 %sA_base, smem;
    add.u32 %sB_base, %sA_base, 5120;
    add.u32 %s_ptr, %sA_base, %s_off;
    @%p1 cp.async.cg.shared.global [%s_ptr], [%gA0], 16;
    @!%p1 st.shared.v4.u32 [%s_ptr], {0, 0, 0, 0};
    add.u32 %s_ptr, %sB_base, %s_off;
    cp.async.cg.shared.global [%s_ptr], [%gB0], 16;
    cp.async.cg.shared.global [%s_ptr + 5120], [%gB1], 16;
    cp.async.commit_group;
    add.u64 %gA0, %gA0, 64;
    add.u64 %gB0, %gB0, 64; add.u64 %gB1, %gB1, 64;

    mov.u32 %k_idx, 0;
    mov.u32 %stage, 0;

K_LOOP:
    add.u32 %t1, %k_idx, 32;
    setp.lt.u32 %p3, %t1, %K;
    xor.b32 %next_stage, %stage, 1;
    @!%p3 bra SKIP_PREFETCH;

    mov.u32 %sA_base, smem;
    mul.lo.u32 %t2, %next_stage, 15360;
    add.u32 %sA_base, %sA_base, %t2;
    add.u32 %sB_base, %sA_base, 5120;
    add.u32 %s_ptr, %sA_base, %s_off;
    @%p1 cp.async.cg.shared.global [%s_ptr], [%gA0], 16;
    @!%p1 st.shared.v4.u32 [%s_ptr], {0, 0, 0, 0};
    add.u32 %s_ptr, %sB_base, %s_off;
    cp.async.cg.shared.global [%s_ptr], [%gB0], 16;
    cp.async.cg.shared.global [%s_ptr + 5120], [%gB1], 16;
    cp.async.commit_group;
    add.u64 %gA0, %gA0, 64;
    add.u64 %gB0, %gB0, 64; add.u64 %gB1, %gB1, 64;
    cp.async.wait_group 1;
    bra SYNC_COMPUTE;

SKIP_PREFETCH:
    cp.async.wait_group 0;

SYNC_COMPUTE:
    bar.sync 0;

    mov.u32 %sA_base, smem;
    mul.lo.u32 %t2, %stage, 15360;
    add.u32 %sA_base, %sA_base, %t2;
    add.u32 %sB_base, %sA_base, 5120;
"#,
    );
    for k_sub in 0..2 {
        let kb = k_sub * 32;
        for mi in 0..2 {
            let ao = mi * 4;
            let _ = writeln!(
                out,
                "    add.u32 %s_ptr, %sA_base, %sA_rd{mi}; ldmatrix.sync.aligned.m8n8.x4.shared.b16 {{%a{ao}, %a{}, %a{}, %a{}}}, [%s_ptr + {kb}];",
                ao + 1, ao + 2, ao + 3
            );
        }
        let _ = writeln!(
            out,
            "    add.u32 %s_ptr, %sB_base, %sB_rd0; ldmatrix.sync.aligned.m8n8.x4.shared.b16 {{%b0, %b1, %b2, %b3}}, [%s_ptr + {kb}];"
        );
        let _ = writeln!(
            out,
            "    add.u32 %s_ptr, %sB_base, %sB_rd1; ldmatrix.sync.aligned.m8n8.x4.shared.b16 {{%b4, %b5, %b6, %b7}}, [%s_ptr + {kb}];"
        );
        for mi in 0..2 {
            let ao = mi * 4;
            for ni in 0..4 {
                let bo = ni * 2;
                let ci = (mi * 4 + ni) * 4;
                let _ = writeln!(
                    out,
                    "    mma.sync.aligned.m16n8k16.row.col.f32.f16.f16.f32 {{%c{ci}, %c{}, %c{}, %c{}}}, {{%a{ao}, %a{}, %a{}, %a{}}}, {{%b{bo}, %b{}}}, {{%c{ci}, %c{}, %c{}, %c{}}};",
                    ci + 1, ci + 2, ci + 3,
                    ao + 1, ao + 2, ao + 3,
                    bo + 1,
                    ci + 1, ci + 2, ci + 3
                );
            }
        }
    }
    out.push_str(
        r#"
    mov.u32 %stage, %next_stage;
    add.u32 %k_idx, %k_idx, 32;
    setp.lt.u32 %p4, %k_idx, %K;
    @%p4 bar.sync 0;
    @%p4 bra K_LOOP;

    shr.u32 %t1, %lane, 2;
    and.b32 %t2, %lane, 3; shl.b32 %t2, %t2, 1;
    shl.b32 %t3, %wy, 5; add.u32 %t3, %t3, %row_base; add.u32 %t3, %t3, %t1;
    shl.b32 %t4, %wx, 5; add.u32 %t4, %t4, %col_base; add.u32 %t4, %t4, %t2;
"#,
    );
    for mi in 0..2 {
        for (half, r_off) in [(0usize, mi * 16), (1usize, mi * 16 + 8)] {
            let res_ptr = if add_res { "\n    add.u64 %gR, %rR, %off64;" } else { "" };
            let _ = writeln!(
                out,
                r#"
    add.u32 %g_row, %t3, {r_off};
    setp.lt.u32 %p5, %g_row, %M;
    @!%p5 bra SKIP_ST_{mi}_{half};
    mul.wide.u32 %off64, %g_row, %N;
    cvt.u64.u32 %tmp64, %t4;
    add.u64 %off64, %off64, %tmp64;
    shl.b64 %off64, %off64, 1;
    add.u64 %gC, %rC, %off64;{res_ptr}"#
            );
            for ni in 0..4 {
                let ci = (mi * 4 + ni) * 4 + half * 2;
                let boff = ni * 16;
                let _ = writeln!(out, "    cvt.rn.f16x2.f32 %h0, %c{}, %c{ci};", ci + 1);
                if add_res {
                    let _ = writeln!(out, "    ld.global.u32 %h1, [%gR + {boff}];");
                    let _ = writeln!(out, "    add.rn.f16x2 %h0, %h0, %h1;");
                }
                let _ = writeln!(out, "    st.global.u32 [%gC + {boff}], %h0;");
            }
            let _ = writeln!(out, "SKIP_ST_{mi}_{half}:");
        }
    }
    out.push_str("    ret;\n}\n");
}

const KERNEL_ADD_BIAS_F16: &str = r#"
.visible .entry hy_add_bias_f16(
    .param .u64 pX,
    .param .u64 pBias,
    .param .u32 pM,
    .param .u32 pN
) {
    .reg .u64 %rX, %rB, %off, %boff;
    .reg .u32 %M, %N, %tot, %idx, %col, %ltid;
    .reg .b16 %hx;
    .reg .f32 %fx, %fb;
    .reg .pred %p0;

    ld.param.u64 %rX, [pX];
    ld.param.u64 %rB, [pBias];
    ld.param.u32 %M, [pM];
    ld.param.u32 %N, [pN];

    mul.lo.u32 %tot, %M, %N;
    mov.u32 %idx, %ctaid.x;
    mov.u32 %ltid, %tid.x;
    mad.lo.u32 %idx, %idx, 256, %ltid;
    setp.ge.u32 %p0, %idx, %tot;
    @%p0 bra DONE;

    rem.u32 %col, %idx, %N;
    cvt.u64.u32 %off, %idx; shl.b64 %off, %off, 1; add.u64 %rX, %rX, %off;
    ld.global.u16 %hx, [%rX];
    cvt.f32.f16 %fx, %hx;

    cvt.u64.u32 %boff, %col; shl.b64 %boff, %boff, 2; add.u64 %rB, %rB, %boff;
    ld.global.nc.f32 %fb, [%rB];

    add.f32 %fx, %fx, %fb;
    cvt.rn.f16.f32 %hx, %fx;
    st.global.u16 [%rX], %hx;
DONE:
    ret;
}
"#;

const KERNEL_ADD_BIAS_RES_F16: &str = r#"
.visible .entry hy_add_bias_res_f16(
    .param .u64 pX,
    .param .u64 pBias,
    .param .u64 pRes,
    .param .u64 pOut,
    .param .u32 pM,
    .param .u32 pN
) {
    .reg .u64 %rX, %rB, %rR, %rO, %off, %boff;
    .reg .u32 %M, %N, %tot, %idx, %col, %ltid;
    .reg .b16 %hx, %hr;
    .reg .f32 %fx, %fb, %fr;
    .reg .pred %p0;

    ld.param.u64 %rX, [pX];
    ld.param.u64 %rB, [pBias];
    ld.param.u64 %rR, [pRes];
    ld.param.u64 %rO, [pOut];
    ld.param.u32 %M, [pM];
    ld.param.u32 %N, [pN];

    mul.lo.u32 %tot, %M, %N;
    mov.u32 %idx, %ctaid.x;
    mov.u32 %ltid, %tid.x;
    mad.lo.u32 %idx, %idx, 256, %ltid;
    setp.ge.u32 %p0, %idx, %tot;
    @%p0 bra DONE;

    rem.u32 %col, %idx, %N;
    cvt.u64.u32 %off, %idx; shl.b64 %off, %off, 1;
    add.u64 %rX, %rX, %off;
    add.u64 %rR, %rR, %off;
    add.u64 %rO, %rO, %off;
    ld.global.u16 %hx, [%rX];
    ld.global.u16 %hr, [%rR];
    cvt.f32.f16 %fx, %hx;
    cvt.f32.f16 %fr, %hr;

    cvt.u64.u32 %boff, %col; shl.b64 %boff, %boff, 2;
    add.u64 %rB, %rB, %boff;
    ld.global.nc.f32 %fb, [%rB];

    add.f32 %fx, %fx, %fb;
    add.f32 %fx, %fx, %fr;
    cvt.rn.f16.f32 %hx, %fx;
    st.global.u16 [%rO], %hx;
DONE:
    ret;
}
"#;

const KERNEL_ADD_BIAS_POS_F16: &str = r#"
.visible .entry hy_add_bias_pos_f16(
    .param .u64 pX,
    .param .u64 pBias,
    .param .u64 pPos,
    .param .u32 pM,
    .param .u32 pN
) {
    .reg .u64 %rX, %rB, %rP, %off, %off4, %boff;
    .reg .u32 %M, %N, %tot, %idx, %col, %ltid;
    .reg .b16 %hx;
    .reg .f32 %fx, %fb, %fp;
    .reg .pred %p0;

    ld.param.u64 %rX, [pX];
    ld.param.u64 %rB, [pBias];
    ld.param.u64 %rP, [pPos];
    ld.param.u32 %M, [pM];
    ld.param.u32 %N, [pN];

    mul.lo.u32 %tot, %M, %N;
    mov.u32 %idx, %ctaid.x;
    mov.u32 %ltid, %tid.x;
    mad.lo.u32 %idx, %idx, 256, %ltid;
    setp.ge.u32 %p0, %idx, %tot;
    @%p0 bra DONE;

    rem.u32 %col, %idx, %N;
    cvt.u64.u32 %off, %idx; shl.b64 %off, %off, 1;
    add.u64 %rX, %rX, %off;
    ld.global.u16 %hx, [%rX];
    cvt.f32.f16 %fx, %hx;

    cvt.u64.u32 %boff, %col; shl.b64 %boff, %boff, 2;
    add.u64 %rB, %rB, %boff;
    ld.global.nc.f32 %fb, [%rB];

    cvt.u64.u32 %off4, %idx; shl.b64 %off4, %off4, 2;
    add.u64 %rP, %rP, %off4;
    ld.global.nc.f32 %fp, [%rP];

    add.f32 %fx, %fx, %fb;
    add.f32 %fx, %fx, %fp;
    cvt.rn.f16.f32 %hx, %fx;
    st.global.u16 [%rX], %hx;
DONE:
    ret;
}
"#;

const KERNEL_GELU_TANH_BIAS_F16: &str = r#"
.visible .entry hy_gelu_tanh_bias_f16(
    .param .u64 pX,
    .param .u64 pBias,
    .param .u32 pM,
    .param .u32 pStrideN,
    .param .u32 pValidN
) {
    .reg .u64 %rX, %rB, %off, %boff;
    .reg .u32 %M, %N, %VN, %tot, %idx, %col, %ltid;
    .reg .b16 %hx;
    .reg .f32 %x, %fb, %x3, %z, %t, %e, %y;
    .reg .pred %p0, %p1;

    ld.param.u64 %rX, [pX];
    ld.param.u64 %rB, [pBias];
    ld.param.u32 %M, [pM];
    ld.param.u32 %N, [pStrideN];
    ld.param.u32 %VN, [pValidN];

    mul.lo.u32 %tot, %M, %N;
    mov.u32 %idx, %ctaid.x;
    mov.u32 %ltid, %tid.x;
    mad.lo.u32 %idx, %idx, 256, %ltid;
    setp.ge.u32 %p0, %idx, %tot;
    @%p0 bra DONE;

    rem.u32 %col, %idx, %N;
    cvt.u64.u32 %off, %idx; shl.b64 %off, %off, 1;
    add.u64 %rX, %rX, %off;

    setp.ge.u32 %p1, %col, %VN;
    @%p1 bra ZERO_OUT;

    ld.global.u16 %hx, [%rX];
    cvt.f32.f16 %x, %hx;
    cvt.u64.u32 %boff, %col; shl.b64 %boff, %boff, 2;
    add.u64 %rB, %rB, %boff;
    ld.global.nc.f32 %fb, [%rB];
    add.f32 %x, %x, %fb;

    mul.f32 %x3, %x, %x;
    mul.f32 %x3, %x3, %x;
    fma.rn.f32 %z, %x3, 0f3d372713, %x;
    mul.f32 %z, %z, 0f3f4c422a;

    mul.f32 %t, %z, 0f4038aa3b;
    max.f32 %t, %t, 0fc1c80000;
    min.f32 %t, %t, 0f41c80000;
    ex2.approx.f32 %e, %t;
    add.f32 %e, %e, 0f3f800000;
    rcp.rn.f32 %e, %e;
    sub.f32 %y, 0f3f800000, %e;
    mul.f32 %y, %x, %y;
    cvt.rn.f16.f32 %hx, %y;
    st.global.u16 [%rX], %hx;
    ret;

ZERO_OUT:
    mov.b16 %hx, 0;
    st.global.u16 [%rX], %hx;
DONE:
    ret;
}
"#;

const KERNEL_LAYERNORM_F16: &str = r#"
.visible .entry hy_layernorm_f16(
    .param .u64 pIn,
    .param .u64 pW,
    .param .u64 pB,
    .param .u64 pOut,
    .param .u32 pDim,
    .param .f32 pEps
) {
    .shared .f32 s_sum[8];
    .shared .f32 s_sq[8];
    .reg .u64 %rIn, %rW, %rB, %rOut, %row_off, %off, %ptr;
    .reg .u32 %dim, %ltid, %warp, %lane, %c, %row, %sptr;
    .reg .b16 %hx;
    .reg .f32 %eps, %sum, %sq, %v, %o, %mu, %var, %inv, %w, %b, %fdim;
    .reg .pred %p0;

    ld.param.u64 %rIn, [pIn];
    ld.param.u64 %rW, [pW];
    ld.param.u64 %rB, [pB];
    ld.param.u64 %rOut, [pOut];
    ld.param.u32 %dim, [pDim];
    ld.param.f32 %eps, [pEps];

    mov.u32 %row, %ctaid.x;
    mov.u32 %ltid, %tid.x;
    shr.u32 %warp, %ltid, 5;
    and.b32 %lane, %ltid, 31;

    mul.wide.u32 %row_off, %row, %dim;
    shl.b64 %row_off, %row_off, 1;
    add.u64 %rIn, %rIn, %row_off;
    add.u64 %rOut, %rOut, %row_off;

    mov.f32 %sum, 0f00000000;
    mov.u32 %c, %ltid;
LOOP_MEAN:
    setp.ge.u32 %p0, %c, %dim;
    @%p0 bra END_MEAN;
    cvt.u64.u32 %off, %c; shl.b64 %off, %off, 1; add.u64 %ptr, %rIn, %off;
    ld.global.u16 %hx, [%ptr];
    cvt.f32.f16 %v, %hx;
    add.f32 %sum, %sum, %v;
    add.u32 %c, %c, 256;
    bra LOOP_MEAN;
END_MEAN:
    shfl.sync.bfly.b32 %o, %sum, 16, 31, 0xffffffff; add.f32 %sum, %sum, %o;
    shfl.sync.bfly.b32 %o, %sum, 8, 31, 0xffffffff; add.f32 %sum, %sum, %o;
    shfl.sync.bfly.b32 %o, %sum, 4, 31, 0xffffffff; add.f32 %sum, %sum, %o;
    shfl.sync.bfly.b32 %o, %sum, 2, 31, 0xffffffff; add.f32 %sum, %sum, %o;
    shfl.sync.bfly.b32 %o, %sum, 1, 31, 0xffffffff; add.f32 %sum, %sum, %o;
    setp.eq.u32 %p0, %lane, 0;
    @!%p0 bra SKIP_SM1;
    mov.u32 %sptr, s_sum;
    shl.b32 %c, %warp, 2;
    add.u32 %sptr, %sptr, %c;
    st.shared.f32 [%sptr], %sum;
SKIP_SM1:
    bar.sync 0;

    mov.f32 %sum, 0f00000000;
    ld.shared.f32 %o, [s_sum + 0]; add.f32 %sum, %sum, %o;
    ld.shared.f32 %o, [s_sum + 4]; add.f32 %sum, %sum, %o;
    ld.shared.f32 %o, [s_sum + 8]; add.f32 %sum, %sum, %o;
    ld.shared.f32 %o, [s_sum + 12]; add.f32 %sum, %sum, %o;
    ld.shared.f32 %o, [s_sum + 16]; add.f32 %sum, %sum, %o;
    ld.shared.f32 %o, [s_sum + 20]; add.f32 %sum, %sum, %o;
    ld.shared.f32 %o, [s_sum + 24]; add.f32 %sum, %sum, %o;
    ld.shared.f32 %o, [s_sum + 28]; add.f32 %sum, %sum, %o;
    cvt.rn.f32.u32 %fdim, %dim;
    div.rn.f32 %mu, %sum, %fdim;

    mov.f32 %sq, 0f00000000;
    mov.u32 %c, %ltid;
LOOP_VAR:
    setp.ge.u32 %p0, %c, %dim;
    @%p0 bra END_VAR;
    cvt.u64.u32 %off, %c; shl.b64 %off, %off, 1; add.u64 %ptr, %rIn, %off;
    ld.global.u16 %hx, [%ptr];
    cvt.f32.f16 %v, %hx;
    sub.f32 %v, %v, %mu;
    fma.rn.f32 %sq, %v, %v, %sq;
    add.u32 %c, %c, 256;
    bra LOOP_VAR;
END_VAR:
    shfl.sync.bfly.b32 %o, %sq, 16, 31, 0xffffffff; add.f32 %sq, %sq, %o;
    shfl.sync.bfly.b32 %o, %sq, 8, 31, 0xffffffff; add.f32 %sq, %sq, %o;
    shfl.sync.bfly.b32 %o, %sq, 4, 31, 0xffffffff; add.f32 %sq, %sq, %o;
    shfl.sync.bfly.b32 %o, %sq, 2, 31, 0xffffffff; add.f32 %sq, %sq, %o;
    shfl.sync.bfly.b32 %o, %sq, 1, 31, 0xffffffff; add.f32 %sq, %sq, %o;
    setp.eq.u32 %p0, %lane, 0;
    @!%p0 bra SKIP_SM2;
    mov.u32 %sptr, s_sq;
    shl.b32 %c, %warp, 2;
    add.u32 %sptr, %sptr, %c;
    st.shared.f32 [%sptr], %sq;
SKIP_SM2:
    bar.sync 0;

    mov.f32 %sq, 0f00000000;
    ld.shared.f32 %o, [s_sq + 0]; add.f32 %sq, %sq, %o;
    ld.shared.f32 %o, [s_sq + 4]; add.f32 %sq, %sq, %o;
    ld.shared.f32 %o, [s_sq + 8]; add.f32 %sq, %sq, %o;
    ld.shared.f32 %o, [s_sq + 12]; add.f32 %sq, %sq, %o;
    ld.shared.f32 %o, [s_sq + 16]; add.f32 %sq, %sq, %o;
    ld.shared.f32 %o, [s_sq + 20]; add.f32 %sq, %sq, %o;
    ld.shared.f32 %o, [s_sq + 24]; add.f32 %sq, %sq, %o;
    ld.shared.f32 %o, [s_sq + 28]; add.f32 %sq, %sq, %o;
    div.rn.f32 %var, %sq, %fdim;
    add.f32 %var, %var, %eps;
    rsqrt.approx.f32 %inv, %var;

    mov.u32 %c, %ltid;
LOOP_OUT:
    setp.ge.u32 %p0, %c, %dim;
    @%p0 bra DONE;
    cvt.u64.u32 %off, %c; shl.b64 %off, %off, 1; add.u64 %ptr, %rIn, %off;
    ld.global.u16 %hx, [%ptr];
    cvt.f32.f16 %v, %hx;

    cvt.u64.u32 %off, %c; shl.b64 %off, %off, 2;
    add.u64 %ptr, %rW, %off; ld.global.nc.f32 %w, [%ptr];
    add.u64 %ptr, %rB, %off; ld.global.nc.f32 %b, [%ptr];

    sub.f32 %v, %v, %mu;
    mul.f32 %v, %v, %inv;
    fma.rn.f32 %v, %v, %w, %b;
    cvt.rn.f16.f32 %hx, %v;

    cvt.u64.u32 %off, %c; shl.b64 %off, %off, 1; add.u64 %ptr, %rOut, %off;
    st.global.u16 [%ptr], %hx;
    add.u32 %c, %c, 256;
    bra LOOP_OUT;
DONE:
    ret;
}
"#;

const KERNEL_RMSNORM_F16: &str = r#"
.visible .entry hy_rmsnorm_f16(
    .param .u64 pIn,
    .param .u64 pW,
    .param .u64 pOut,
    .param .u32 pDim,
    .param .f32 pEps
) {
    .shared .f32 s_sq[8];
    .reg .u64 %rIn, %rW, %rOut, %row_off, %off, %ptr;
    .reg .u32 %dim, %ltid, %warp, %lane, %c, %row, %sptr;
    .reg .b16 %hx;
    .reg .f32 %eps, %sq, %v, %o, %inv, %w, %fdim;
    .reg .pred %p0;

    ld.param.u64 %rIn, [pIn];
    ld.param.u64 %rW, [pW];
    ld.param.u64 %rOut, [pOut];
    ld.param.u32 %dim, [pDim];
    ld.param.f32 %eps, [pEps];

    mov.u32 %row, %ctaid.x;
    mov.u32 %ltid, %tid.x;
    shr.u32 %warp, %ltid, 5;
    and.b32 %lane, %ltid, 31;

    mul.wide.u32 %row_off, %row, %dim;
    shl.b64 %row_off, %row_off, 1;
    add.u64 %rIn, %rIn, %row_off;
    add.u64 %rOut, %rOut, %row_off;

    mov.f32 %sq, 0f00000000;
    mov.u32 %c, %ltid;
LOOP_SQ:
    setp.ge.u32 %p0, %c, %dim;
    @%p0 bra END_SQ;
    cvt.u64.u32 %off, %c; shl.b64 %off, %off, 1; add.u64 %ptr, %rIn, %off;
    ld.global.u16 %hx, [%ptr];
    cvt.f32.f16 %v, %hx;
    fma.rn.f32 %sq, %v, %v, %sq;
    add.u32 %c, %c, 256;
    bra LOOP_SQ;
END_SQ:
    shfl.sync.bfly.b32 %o, %sq, 16, 31, 0xffffffff; add.f32 %sq, %sq, %o;
    shfl.sync.bfly.b32 %o, %sq, 8, 31, 0xffffffff; add.f32 %sq, %sq, %o;
    shfl.sync.bfly.b32 %o, %sq, 4, 31, 0xffffffff; add.f32 %sq, %sq, %o;
    shfl.sync.bfly.b32 %o, %sq, 2, 31, 0xffffffff; add.f32 %sq, %sq, %o;
    shfl.sync.bfly.b32 %o, %sq, 1, 31, 0xffffffff; add.f32 %sq, %sq, %o;
    setp.eq.u32 %p0, %lane, 0;
    @!%p0 bra SKIP_SM;
    mov.u32 %sptr, s_sq;
    shl.b32 %c, %warp, 2;
    add.u32 %sptr, %sptr, %c;
    st.shared.f32 [%sptr], %sq;
SKIP_SM:
    bar.sync 0;

    mov.f32 %sq, 0f00000000;
    ld.shared.f32 %o, [s_sq + 0]; add.f32 %sq, %sq, %o;
    ld.shared.f32 %o, [s_sq + 4]; add.f32 %sq, %sq, %o;
    ld.shared.f32 %o, [s_sq + 8]; add.f32 %sq, %sq, %o;
    ld.shared.f32 %o, [s_sq + 12]; add.f32 %sq, %sq, %o;
    ld.shared.f32 %o, [s_sq + 16]; add.f32 %sq, %sq, %o;
    ld.shared.f32 %o, [s_sq + 20]; add.f32 %sq, %sq, %o;
    ld.shared.f32 %o, [s_sq + 24]; add.f32 %sq, %sq, %o;
    ld.shared.f32 %o, [s_sq + 28]; add.f32 %sq, %sq, %o;
    cvt.rn.f32.u32 %fdim, %dim;
    div.rn.f32 %sq, %sq, %fdim;
    add.f32 %sq, %sq, %eps;
    rsqrt.approx.f32 %inv, %sq;

    mov.u32 %c, %ltid;
LOOP_OUT:
    setp.ge.u32 %p0, %c, %dim;
    @%p0 bra DONE;
    cvt.u64.u32 %off, %c; shl.b64 %off, %off, 1; add.u64 %ptr, %rIn, %off;
    ld.global.u16 %hx, [%ptr];
    cvt.f32.f16 %v, %hx;

    cvt.u64.u32 %off, %c; shl.b64 %off, %off, 2; add.u64 %ptr, %rW, %off;
    ld.global.nc.f32 %w, [%ptr];

    mul.f32 %v, %v, %inv;
    mul.f32 %v, %v, %w;
    cvt.rn.f16.f32 %hx, %v;

    cvt.u64.u32 %off, %c; shl.b64 %off, %off, 1; add.u64 %ptr, %rOut, %off;
    st.global.u16 [%ptr], %hx;
    add.u32 %c, %c, 256;
    bra LOOP_OUT;
DONE:
    ret;
}
"#;

/// Shared-memory tiled ViT Bidirectional Multi-Head Attention (`16` heads, `head_dim = 72`).
/// Grid: `(ceil(N / 8), 16, 1)`, Block: `(256, 1, 1)` (8 warps = 8 query rows sharing 32-row K/V tiles).
const KERNEL_VIT_ATTN_F16: &str = r#"
.visible .entry hy_vit_attn_f16(
    .param .u64 pQ,
    .param .u64 pK,
    .param .u64 pV,
    .param .u64 pOut,
    .param .u32 pN
) {
    .shared .align 16 .b8 s_k[5120]; // 32 rows * 160 B (80 f16, padded from 72)
    .shared .align 16 .b8 s_v[5120];

    .reg .u64 %rQ, %rK, %rV, %rOut, %off, %qptr, %gptr;
    .reg .u32 %N, %head, %ltid, %bid, %warp, %lane, %qrow, %hbase, %d0, %d2;
    .reg .u32 %ktile, %klen, %lr, %lc8, %grow, %sptr, %j, %koff, %srow;
    .reg .b32 %v0, %v1, %v2, %v3;
    .reg .b16 %h;
    .reg .f32 %q0, %q1, %q2, %k0, %k1, %k2, %fv0, %fv1, %fv2;
    .reg .f32 %o0, %o1, %o2, %dot, %tmp, %score, %m, %m_new, %l, %alpha, %p, %inv_l;
    .reg .pred %p_row, %p_d2, %p_load, %p_tail, %p_j, %p_tile;

    ld.param.u64 %rQ, [pQ];
    ld.param.u64 %rK, [pK];
    ld.param.u64 %rV, [pV];
    ld.param.u64 %rOut, [pOut];
    ld.param.u32 %N, [pN];

    mov.u32 %head, %ctaid.y;
    mov.u32 %ltid, %tid.x;
    mov.u32 %bid, %ctaid.x;
    shr.u32 %warp, %ltid, 5;
    and.b32 %lane, %ltid, 31;
    shl.b32 %qrow, %bid, 3;
    add.u32 %qrow, %qrow, %warp;
    setp.lt.u32 %p_row, %qrow, %N;

    mul.lo.u32 %hbase, %head, 72;
    add.u32 %d0, %hbase, %lane;
    add.u32 %d2, %lane, 64;
    setp.lt.u32 %p_d2, %d2, 72;

    mov.f32 %q0, 0f00000000;
    mov.f32 %q1, 0f00000000;
    mov.f32 %q2, 0f00000000;
    @!%p_row bra SKIP_Q;
    mul.wide.u32 %off, %qrow, 1152;
    cvt.u64.u32 %qptr, %d0;
    add.u64 %off, %off, %qptr;
    shl.b64 %off, %off, 1;
    add.u64 %qptr, %rQ, %off;
    ld.global.nc.u16 %h, [%qptr + 0]; cvt.f32.f16 %q0, %h;
    ld.global.nc.u16 %h, [%qptr + 64]; cvt.f32.f16 %q1, %h;
    @%p_d2 ld.global.nc.u16 %h, [%qptr + 128];
    @%p_d2 cvt.f32.f16 %q2, %h;
    mul.f32 %q0, %q0, 0f3df15e96;
    mul.f32 %q1, %q1, 0f3df15e96;
    mul.f32 %q2, %q2, 0f3df15e96;
SKIP_Q:

    mov.f32 %m, 0fff800000;
    mov.f32 %l, 0f00000000;
    mov.f32 %o0, 0f00000000;
    mov.f32 %o1, 0f00000000;
    mov.f32 %o2, 0f00000000;

    shr.u32 %lr, %ltid, 3;      // 0..31 row within tile
    and.b32 %lc8, %ltid, 7;     // 0..7 chunk of 8 f16 (cols 0..63)
    shl.b32 %koff, %lane, 1;    // lane byte offset in shared row

    mov.u32 %ktile, 0;
TILE_LOOP:
    // Cooperative 16B-vectorized load of K and V tile [ktile..ktile+32)
    add.u32 %grow, %ktile, %lr;
    setp.lt.u32 %p_load, %grow, %N;
    @!%p_load bra SKIP_LD1;

    mul.wide.u32 %off, %grow, 1152;
    shl.b32 %srow, %lc8, 3;
    add.u32 %srow, %srow, %hbase;
    cvt.u64.u32 %gptr, %srow;
    add.u64 %off, %off, %gptr;
    shl.b64 %off, %off, 1;

    mul.lo.u32 %srow, %lr, 160;
    shl.b32 %sptr, %lc8, 4;
    add.u32 %srow, %srow, %sptr;

    add.u64 %gptr, %rK, %off;
    ld.global.nc.v4.u32 {%v0, %v1, %v2, %v3}, [%gptr];
    mov.u32 %sptr, s_k; add.u32 %sptr, %sptr, %srow;
    st.shared.v4.u32 [%sptr], {%v0, %v1, %v2, %v3};

    add.u64 %gptr, %rV, %off;
    ld.global.nc.v4.u32 {%v0, %v1, %v2, %v3}, [%gptr];
    mov.u32 %sptr, s_v; add.u32 %sptr, %sptr, %srow;
    st.shared.v4.u32 [%sptr], {%v0, %v1, %v2, %v3};
SKIP_LD1:

    // Threads 0..31 also load cols 64..71 (16 bytes) for row = ltid
    setp.lt.u32 %p_tail, %ltid, 32;
    @!%p_tail bra SKIP_LD2;
    add.u32 %grow, %ktile, %ltid;
    setp.lt.u32 %p_load, %grow, %N;
    @!%p_load bra SKIP_LD2;

    mul.wide.u32 %off, %grow, 1152;
    add.u32 %srow, %hbase, 64;
    cvt.u64.u32 %gptr, %srow;
    add.u64 %off, %off, %gptr;
    shl.b64 %off, %off, 1;

    mul.lo.u32 %srow, %ltid, 160;
    add.u32 %srow, %srow, 128;

    add.u64 %gptr, %rK, %off;
    ld.global.nc.v4.u32 {%v0, %v1, %v2, %v3}, [%gptr];
    mov.u32 %sptr, s_k; add.u32 %sptr, %sptr, %srow;
    st.shared.v4.u32 [%sptr], {%v0, %v1, %v2, %v3};

    add.u64 %gptr, %rV, %off;
    ld.global.nc.v4.u32 {%v0, %v1, %v2, %v3}, [%gptr];
    mov.u32 %sptr, s_v; add.u32 %sptr, %sptr, %srow;
    st.shared.v4.u32 [%sptr], {%v0, %v1, %v2, %v3};
SKIP_LD2:
    bar.sync 0;

    @!%p_row bra TILE_NEXT;
    sub.u32 %klen, %N, %ktile;
    min.u32 %klen, %klen, 32;
    mov.u32 %j, 0;
    mov.u32 %srow, %koff;
INNER_K:
    mov.u32 %sptr, s_k; add.u32 %sptr, %sptr, %srow;
    ld.shared.u16 %h, [%sptr + 0]; cvt.f32.f16 %k0, %h;
    ld.shared.u16 %h, [%sptr + 64]; cvt.f32.f16 %k1, %h;
    mov.f32 %k2, 0f00000000;
    @%p_d2 ld.shared.u16 %h, [%sptr + 128];
    @%p_d2 cvt.f32.f16 %k2, %h;

    mul.f32 %dot, %q0, %k0;
    fma.rn.f32 %dot, %q1, %k1, %dot;
    fma.rn.f32 %dot, %q2, %k2, %dot;

    shfl.sync.bfly.b32 %tmp, %dot, 16, 31, 0xffffffff; add.f32 %dot, %dot, %tmp;
    shfl.sync.bfly.b32 %tmp, %dot, 8, 31, 0xffffffff; add.f32 %dot, %dot, %tmp;
    shfl.sync.bfly.b32 %tmp, %dot, 4, 31, 0xffffffff; add.f32 %dot, %dot, %tmp;
    shfl.sync.bfly.b32 %tmp, %dot, 2, 31, 0xffffffff; add.f32 %dot, %dot, %tmp;
    shfl.sync.bfly.b32 %tmp, %dot, 1, 31, 0xffffffff; add.f32 %score, %dot, %tmp;

    max.f32 %m_new, %m, %score;
    sub.f32 %tmp, %m, %m_new;
    mul.f32 %tmp, %tmp, 0f3fb8aa3b;
    ex2.approx.f32 %alpha, %tmp;
    sub.f32 %tmp, %score, %m_new;
    mul.f32 %tmp, %tmp, 0f3fb8aa3b;
    ex2.approx.f32 %p, %tmp;

    fma.rn.f32 %l, %l, %alpha, %p;
    mov.f32 %m, %m_new;

    mov.u32 %sptr, s_v; add.u32 %sptr, %sptr, %srow;
    ld.shared.u16 %h, [%sptr + 0]; cvt.f32.f16 %fv0, %h;
    ld.shared.u16 %h, [%sptr + 64]; cvt.f32.f16 %fv1, %h;
    mov.f32 %fv2, 0f00000000;
    @%p_d2 ld.shared.u16 %h, [%sptr + 128];
    @%p_d2 cvt.f32.f16 %fv2, %h;

    mul.f32 %o0, %o0, %alpha; fma.rn.f32 %o0, %p, %fv0, %o0;
    mul.f32 %o1, %o1, %alpha; fma.rn.f32 %o1, %p, %fv1, %o1;
    mul.f32 %o2, %o2, %alpha; fma.rn.f32 %o2, %p, %fv2, %o2;

    add.u32 %srow, %srow, 160;
    add.u32 %j, %j, 1;
    setp.lt.u32 %p_j, %j, %klen;
    @%p_j bra INNER_K;

TILE_NEXT:
    bar.sync 0;
    add.u32 %ktile, %ktile, 32;
    setp.lt.u32 %p_tile, %ktile, %N;
    @%p_tile bra TILE_LOOP;

    @!%p_row bra DONE;
    rcp.rn.f32 %inv_l, %l;
    mul.f32 %o0, %o0, %inv_l;
    mul.f32 %o1, %o1, %inv_l;
    mul.f32 %o2, %o2, %inv_l;

    mul.wide.u32 %off, %qrow, 1152;
    cvt.u64.u32 %qptr, %d0;
    add.u64 %off, %off, %qptr;
    shl.b64 %off, %off, 1;
    add.u64 %qptr, %rOut, %off;
    cvt.rn.f16.f32 %h, %o0; st.global.u16 [%qptr + 0], %h;
    cvt.rn.f16.f32 %h, %o1; st.global.u16 [%qptr + 64], %h;
    cvt.rn.f16.f32 %h, %o2;
    @%p_d2 st.global.u16 [%qptr + 128], %h;
DONE:
    ret;
}
"#;

const KERNEL_SPATIAL_MERGE_2X2_F16: &str = r#"
.visible .entry hy_spatial_merge_2x2_f16(
    .param .u64 pIn,
    .param .u64 pOut,
    .param .u32 pPw,
    .param .u32 pOw,
    .param .u32 pOh
) {
    .reg .u64 %rIn, %rOut, %off, %c64, %ptr;
    .reg .u32 %pw, %ow, %oh, %tot, %idx, %ltid, %blk, %c, %oy, %ox, %py0, %px0, %r00, %r01, %r10, %r11;
    .reg .b16 %h0, %h1, %h2, %h3;
    .reg .pred %p0;

    ld.param.u64 %rIn, [pIn];
    ld.param.u64 %rOut, [pOut];
    ld.param.u32 %pw, [pPw];
    ld.param.u32 %ow, [pOw];
    ld.param.u32 %oh, [pOh];

    mul.lo.u32 %tot, %ow, %oh;
    mul.lo.u32 %tot, %tot, 1152;
    mov.u32 %idx, %ctaid.x;
    mov.u32 %ltid, %tid.x;
    mad.lo.u32 %idx, %idx, 256, %ltid;
    setp.ge.u32 %p0, %idx, %tot;
    @%p0 bra DONE;

    div.u32 %blk, %idx, 1152;
    rem.u32 %c, %idx, 1152;
    div.u32 %oy, %blk, %ow;
    rem.u32 %ox, %blk, %ow;
    shl.b32 %py0, %oy, 1;
    shl.b32 %px0, %ox, 1;

    mad.lo.u32 %r00, %py0, %pw, %px0;
    add.u32 %r01, %r00, 1;
    add.u32 %r10, %r00, %pw;
    add.u32 %r11, %r10, 1;

    cvt.u64.u32 %c64, %c;

    mul.wide.u32 %off, %r00, 1152; add.u64 %off, %off, %c64; shl.b64 %off, %off, 1;
    add.u64 %ptr, %rIn, %off; ld.global.nc.u16 %h0, [%ptr];

    mul.wide.u32 %off, %r01, 1152; add.u64 %off, %off, %c64; shl.b64 %off, %off, 1;
    add.u64 %ptr, %rIn, %off; ld.global.nc.u16 %h1, [%ptr];

    mul.wide.u32 %off, %r10, 1152; add.u64 %off, %off, %c64; shl.b64 %off, %off, 1;
    add.u64 %ptr, %rIn, %off; ld.global.nc.u16 %h2, [%ptr];

    mul.wide.u32 %off, %r11, 1152; add.u64 %off, %off, %c64; shl.b64 %off, %off, 1;
    add.u64 %ptr, %rIn, %off; ld.global.nc.u16 %h3, [%ptr];

    cvt.u64.u32 %off, %idx;
    shl.b64 %off, %off, 3;
    add.u64 %ptr, %rOut, %off;
    st.global.u16 [%ptr + 0], %h0;
    st.global.u16 [%ptr + 2], %h1;
    st.global.u16 [%ptr + 4], %h2;
    st.global.u16 [%ptr + 6], %h3;
DONE:
    ret;
}
"#;

const KERNEL_APPEND_NEWLINE_F16: &str = r#"
.visible .entry hy_append_newline_f16(
    .param .u64 pIn,
    .param .u64 pNl,
    .param .u64 pOut,
    .param .u32 pOw,
    .param .u32 pOh
) {
    .reg .u64 %rIn, %rNl, %rOut, %off, %d64, %ptr;
    .reg .u32 %ow, %oh, %ow1, %tot, %idx, %ltid, %tok, %d, %row, %col, %src_tok;
    .reg .b16 %h;
    .reg .f32 %f;
    .reg .pred %p0, %p_nl;

    ld.param.u64 %rIn, [pIn];
    ld.param.u64 %rNl, [pNl];
    ld.param.u64 %rOut, [pOut];
    ld.param.u32 %ow, [pOw];
    ld.param.u32 %oh, [pOh];

    add.u32 %ow1, %ow, 1;
    mul.lo.u32 %tot, %ow1, %oh;
    mul.lo.u32 %tot, %tot, 4608;
    mov.u32 %idx, %ctaid.x;
    mov.u32 %ltid, %tid.x;
    mad.lo.u32 %idx, %idx, 256, %ltid;
    setp.ge.u32 %p0, %idx, %tot;
    @%p0 bra DONE;

    div.u32 %tok, %idx, 4608;
    rem.u32 %d, %idx, 4608;
    div.u32 %row, %tok, %ow1;
    rem.u32 %col, %tok, %ow1;

    setp.eq.u32 %p_nl, %col, %ow;
    @%p_nl bra DO_NL;

    mad.lo.u32 %src_tok, %row, %ow, %col;
    mul.wide.u32 %off, %src_tok, 4608;
    cvt.u64.u32 %d64, %d;
    add.u64 %off, %off, %d64;
    shl.b64 %off, %off, 1;
    add.u64 %ptr, %rIn, %off;
    ld.global.nc.u16 %h, [%ptr];
    bra WRITE;

DO_NL:
    cvt.u64.u32 %off, %d; shl.b64 %off, %off, 2;
    add.u64 %ptr, %rNl, %off;
    ld.global.nc.f32 %f, [%ptr];
    cvt.rn.f16.f32 %h, %f;

WRITE:
    cvt.u64.u32 %off, %idx; shl.b64 %off, %off, 1;
    add.u64 %ptr, %rOut, %off;
    st.global.u16 [%ptr], %h;
DONE:
    ret;
}
"#;

const KERNEL_WRAP_IMG_TOKENS_F16: &str = r#"
.visible .entry hy_wrap_img_tokens_f16(
    .param .u64 pMid,
    .param .u64 pBeg,
    .param .u64 pEnd,
    .param .u64 pOut,
    .param .u32 pNMid
) {
    .reg .u64 %rMid, %rBeg, %rEnd, %rOut, %off, %ptr;
    .reg .u32 %nmid, %ntot, %tot, %idx, %ltid, %tok, %d, %mid_tok;
    .reg .b16 %h;
    .reg .f32 %f;
    .reg .pred %p0, %p1, %p2;

    ld.param.u64 %rMid, [pMid];
    ld.param.u64 %rBeg, [pBeg];
    ld.param.u64 %rEnd, [pEnd];
    ld.param.u64 %rOut, [pOut];
    ld.param.u32 %nmid, [pNMid];

    add.u32 %ntot, %nmid, 2;
    shl.b32 %tot, %ntot, 10;
    mov.u32 %idx, %ctaid.x;
    mov.u32 %ltid, %tid.x;
    mad.lo.u32 %idx, %idx, 256, %ltid;
    setp.ge.u32 %p0, %idx, %tot;
    @%p0 bra DONE;

    shr.u32 %tok, %idx, 10;
    and.b32 %d, %idx, 1023;
    setp.eq.u32 %p1, %tok, 0;
    @%p1 bra DO_BEG;
    add.u32 %mid_tok, %nmid, 1;
    setp.eq.u32 %p2, %tok, %mid_tok;
    @%p2 bra DO_END;

    sub.u32 %mid_tok, %tok, 1;
    shl.b32 %mid_tok, %mid_tok, 10;
    add.u32 %mid_tok, %mid_tok, %d;
    cvt.u64.u32 %off, %mid_tok; shl.b64 %off, %off, 1;
    add.u64 %ptr, %rMid, %off;
    ld.global.nc.u16 %h, [%ptr];
    bra WRITE;

DO_BEG:
    cvt.u64.u32 %off, %d; shl.b64 %off, %off, 2;
    add.u64 %ptr, %rBeg, %off;
    ld.global.nc.f32 %f, [%ptr];
    cvt.rn.f16.f32 %h, %f;
    bra WRITE;

DO_END:
    cvt.u64.u32 %off, %d; shl.b64 %off, %off, 2;
    add.u64 %ptr, %rEnd, %off;
    ld.global.nc.f32 %f, [%ptr];
    cvt.rn.f16.f32 %h, %f;

WRITE:
    cvt.u64.u32 %off, %idx; shl.b64 %off, %off, 1;
    add.u64 %ptr, %rOut, %off;
    st.global.u16 [%ptr], %h;
DONE:
    ret;
}
"#;

const KERNEL_XDROPE_QK_NORM_F16: &str = r#"
.visible .entry hy_xdrope_qk_norm_f16(
    .param .u64 pQ,
    .param .u64 pK,
    .param .u64 pQNorm,
    .param .u64 pKNorm,
    .param .u64 pPos4,
    .param .u64 pCos,
    .param .u64 pSin,
    .param .f32 pEps
) {
    .shared .f32 s_warp[2];
    .reg .u64 %rBase, %rNorm, %rPos, %rCos, %rSin, %off, %ptr;
    .reg .u32 %tok, %h, %j, %warp, %lane, %sec, %pos, %tidx, %stride_h, %hlocal, %sptr;
    .reg .b16 %h0, %h1;
    .reg .f32 %eps, %x0, %x1, %c, %s, %rx0, %rx1, %sq, %o, %inv, %w0, %w1;
    .reg .pred %is_k, %p0;

    mov.u32 %tok, %ctaid.x;
    mov.u32 %h, %ctaid.y;
    mov.u32 %j, %tid.x;
    shr.u32 %warp, %j, 5;
    and.b32 %lane, %j, 31;

    setp.ge.u32 %is_k, %h, 16;
    @!%is_k ld.param.u64 %rBase, [pQ];
    @!%is_k ld.param.u64 %rNorm, [pQNorm];
    @!%is_k mov.u32 %stride_h, 2048;
    @!%is_k mov.u32 %hlocal, %h;
    @%is_k ld.param.u64 %rBase, [pK];
    @%is_k ld.param.u64 %rNorm, [pKNorm];
    @%is_k mov.u32 %stride_h, 1024;
    @%is_k sub.u32 %hlocal, %h, 16;

    ld.param.u64 %rPos, [pPos4];
    ld.param.u64 %rCos, [pCos];
    ld.param.u64 %rSin, [pSin];
    ld.param.f32 %eps, [pEps];

    shr.u32 %sec, %j, 4;
    shl.b32 %tidx, %tok, 2;
    add.u32 %tidx, %tidx, %sec;
    cvt.u64.u32 %off, %tidx; shl.b64 %off, %off, 2;
    add.u64 %ptr, %rPos, %off;
    ld.global.nc.u32 %pos, [%ptr];

    shl.b32 %tidx, %pos, 6;
    add.u32 %tidx, %tidx, %j;
    cvt.u64.u32 %off, %tidx; shl.b64 %off, %off, 2;
    add.u64 %ptr, %rCos, %off; ld.global.nc.f32 %c, [%ptr];
    add.u64 %ptr, %rSin, %off; ld.global.nc.f32 %s, [%ptr];

    mul.wide.u32 %off, %tok, %stride_h;
    shl.b32 %tidx, %hlocal, 7;
    add.u32 %tidx, %tidx, %j;
    cvt.u64.u32 %ptr, %tidx;
    add.u64 %off, %off, %ptr;
    shl.b64 %off, %off, 1;
    add.u64 %rBase, %rBase, %off;

    ld.global.u16 %h0, [%rBase + 0];
    ld.global.u16 %h1, [%rBase + 128];
    cvt.f32.f16 %x0, %h0;
    cvt.f32.f16 %x1, %h1;

    // 1. Apply XD-RoPE (NeoX half-split)
    mul.f32 %rx0, %x0, %c;
    neg.f32 %o, %s;
    fma.rn.f32 %rx0, %x1, %o, %rx0;
    mul.f32 %rx1, %x0, %s;
    fma.rn.f32 %rx1, %x1, %c, %rx1;

    // 2. Apply per-head RMSNorm across 128 dims
    mul.f32 %sq, %rx0, %rx0;
    fma.rn.f32 %sq, %rx1, %rx1, %sq;
    shfl.sync.bfly.b32 %o, %sq, 16, 31, 0xffffffff; add.f32 %sq, %sq, %o;
    shfl.sync.bfly.b32 %o, %sq, 8, 31, 0xffffffff; add.f32 %sq, %sq, %o;
    shfl.sync.bfly.b32 %o, %sq, 4, 31, 0xffffffff; add.f32 %sq, %sq, %o;
    shfl.sync.bfly.b32 %o, %sq, 2, 31, 0xffffffff; add.f32 %sq, %sq, %o;
    shfl.sync.bfly.b32 %o, %sq, 1, 31, 0xffffffff; add.f32 %sq, %sq, %o;
    setp.eq.u32 %p0, %lane, 0;
    @!%p0 bra SKIP_SW;
    mov.u32 %sptr, s_warp;
    shl.b32 %tidx, %warp, 2;
    add.u32 %sptr, %sptr, %tidx;
    st.shared.f32 [%sptr], %sq;
SKIP_SW:
    bar.sync 0;

    ld.shared.f32 %sq, [s_warp + 0];
    ld.shared.f32 %o, [s_warp + 4];
    add.f32 %sq, %sq, %o;
    mul.f32 %sq, %sq, 0f3c000000;
    add.f32 %sq, %sq, %eps;
    rsqrt.approx.f32 %inv, %sq;

    cvt.u64.u32 %off, %j; shl.b64 %off, %off, 2;
    add.u64 %ptr, %rNorm, %off;
    ld.global.nc.f32 %w0, [%ptr + 0];
    ld.global.nc.f32 %w1, [%ptr + 256];

    mul.f32 %rx0, %rx0, %inv; mul.f32 %rx0, %rx0, %w0;
    mul.f32 %rx1, %rx1, %inv; mul.f32 %rx1, %rx1, %w1;
    cvt.rn.f16.f32 %h0, %rx0;
    cvt.rn.f16.f32 %h1, %rx1;
    st.global.u16 [%rBase + 0], %h0;
    st.global.u16 [%rBase + 128], %h1;
    ret;
}
"#;

const KERNEL_COPY_KV_F16: &str = r#"
.visible .entry hy_copy_kv_f16(
    .param .u64 pKIn,
    .param .u64 pVIn,
    .param .u64 pKCache,
    .param .u64 pVCache,
    .param .u32 pM,
    .param .u32 pDstRow
) {
    .reg .u64 %rKI, %rVI, %rKC, %rVC, %soff, %doff, %sp, %dp;
    .reg .u32 %M, %dst, %tot8, %idx, %ltid, %row, %col8, %drow;
    .reg .b32 %v0, %v1, %v2, %v3;
    .reg .pred %p0;

    ld.param.u64 %rKI, [pKIn];
    ld.param.u64 %rVI, [pVIn];
    ld.param.u64 %rKC, [pKCache];
    ld.param.u64 %rVC, [pVCache];
    ld.param.u32 %M, [pM];
    ld.param.u32 %dst, [pDstRow];

    shl.b32 %tot8, %M, 7;
    mov.u32 %idx, %ctaid.x;
    mov.u32 %ltid, %tid.x;
    mad.lo.u32 %idx, %idx, 256, %ltid;
    setp.ge.u32 %p0, %idx, %tot8;
    @%p0 bra DONE;

    shr.u32 %row, %idx, 7;
    and.b32 %col8, %idx, 127;
    add.u32 %drow, %dst, %row;

    cvt.u64.u32 %soff, %idx; shl.b64 %soff, %soff, 4;
    shl.b32 %drow, %drow, 7; add.u32 %drow, %drow, %col8;
    cvt.u64.u32 %doff, %drow; shl.b64 %doff, %doff, 4;

    add.u64 %sp, %rKI, %soff; ld.global.v4.u32 {%v0, %v1, %v2, %v3}, [%sp];
    add.u64 %dp, %rKC, %doff; st.global.v4.u32 [%dp], {%v0, %v1, %v2, %v3};
    add.u64 %sp, %rVI, %soff; ld.global.v4.u32 {%v0, %v1, %v2, %v3}, [%sp];
    add.u64 %dp, %rVC, %doff; st.global.v4.u32 [%dp], {%v0, %v1, %v2, %v3};
DONE:
    ret;
}
"#;

const KERNEL_CAUSAL_GQA_PREFILL_F16: &str = r#"
.visible .entry hy_causal_gqa_prefill_f16(
    .param .u64 pQ,
    .param .u64 pKCache,
    .param .u64 pVCache,
    .param .u64 pOut,
    .param .u32 pM
) {
    .reg .u64 %rQ, %rK, %rV, %rOut, %off, %kptr, %vptr, %qptr;
    .reg .u32 %M, %hq, %hkv, %ltid, %bid, %warp, %lane, %qrow, %k, %lim, %col_q, %col_kv;
    .reg .b16 %h;
    .reg .f32 %q0, %q1, %q2, %q3, %k0, %k1, %k2, %k3, %v0, %v1, %v2, %v3;
    .reg .f32 %o0, %o1, %o2, %o3, %dot, %tmp, %score, %m, %m_new, %l, %alpha, %p, %inv_l;
    .reg .pred %p_row, %p_loop;

    ld.param.u64 %rQ, [pQ];
    ld.param.u64 %rK, [pKCache];
    ld.param.u64 %rV, [pVCache];
    ld.param.u64 %rOut, [pOut];
    ld.param.u32 %M, [pM];

    mov.u32 %hq, %ctaid.y;
    shr.u32 %hkv, %hq, 1;
    mov.u32 %ltid, %tid.x;
    mov.u32 %bid, %ctaid.x;
    shr.u32 %warp, %ltid, 5;
    and.b32 %lane, %ltid, 31;
    shl.b32 %qrow, %bid, 2;
    add.u32 %qrow, %qrow, %warp;
    setp.ge.u32 %p_row, %qrow, %M;
    @%p_row bra DONE;

    shl.b32 %col_q, %hq, 7; add.u32 %col_q, %col_q, %lane;
    shl.b32 %col_kv, %hkv, 7; add.u32 %col_kv, %col_kv, %lane;

    mul.wide.u32 %off, %qrow, 2048;
    cvt.u64.u32 %qptr, %col_q; add.u64 %off, %off, %qptr; shl.b64 %off, %off, 1;
    add.u64 %qptr, %rQ, %off;
    ld.global.u16 %h, [%qptr + 0]; cvt.f32.f16 %q0, %h;
    ld.global.u16 %h, [%qptr + 64]; cvt.f32.f16 %q1, %h;
    ld.global.u16 %h, [%qptr + 128]; cvt.f32.f16 %q2, %h;
    ld.global.u16 %h, [%qptr + 192]; cvt.f32.f16 %q3, %h;

    mul.f32 %q0, %q0, 0f3db504f3;
    mul.f32 %q1, %q1, 0f3db504f3;
    mul.f32 %q2, %q2, 0f3db504f3;
    mul.f32 %q3, %q3, 0f3db504f3;

    mov.f32 %m, 0fff800000;
    mov.f32 %l, 0f00000000;
    mov.f32 %o0, 0f00000000;
    mov.f32 %o1, 0f00000000;
    mov.f32 %o2, 0f00000000;
    mov.f32 %o3, 0f00000000;

    cvt.u64.u32 %off, %col_kv; shl.b64 %off, %off, 1;
    add.u64 %kptr, %rK, %off;
    add.u64 %vptr, %rV, %off;

    add.u32 %lim, %qrow, 1;
    mov.u32 %k, 0;
K_LOOP:
    ld.global.nc.u16 %h, [%kptr + 0]; cvt.f32.f16 %k0, %h;
    ld.global.nc.u16 %h, [%kptr + 64]; cvt.f32.f16 %k1, %h;
    ld.global.nc.u16 %h, [%kptr + 128]; cvt.f32.f16 %k2, %h;
    ld.global.nc.u16 %h, [%kptr + 192]; cvt.f32.f16 %k3, %h;

    mul.f32 %dot, %q0, %k0;
    fma.rn.f32 %dot, %q1, %k1, %dot;
    fma.rn.f32 %dot, %q2, %k2, %dot;
    fma.rn.f32 %dot, %q3, %k3, %dot;

    shfl.sync.bfly.b32 %tmp, %dot, 16, 31, 0xffffffff; add.f32 %dot, %dot, %tmp;
    shfl.sync.bfly.b32 %tmp, %dot, 8, 31, 0xffffffff; add.f32 %dot, %dot, %tmp;
    shfl.sync.bfly.b32 %tmp, %dot, 4, 31, 0xffffffff; add.f32 %dot, %dot, %tmp;
    shfl.sync.bfly.b32 %tmp, %dot, 2, 31, 0xffffffff; add.f32 %dot, %dot, %tmp;
    shfl.sync.bfly.b32 %tmp, %dot, 1, 31, 0xffffffff; add.f32 %score, %dot, %tmp;

    max.f32 %m_new, %m, %score;
    sub.f32 %tmp, %m, %m_new;
    mul.f32 %tmp, %tmp, 0f3fb8aa3b;
    ex2.approx.f32 %alpha, %tmp;
    sub.f32 %tmp, %score, %m_new;
    mul.f32 %tmp, %tmp, 0f3fb8aa3b;
    ex2.approx.f32 %p, %tmp;

    fma.rn.f32 %l, %l, %alpha, %p;
    mov.f32 %m, %m_new;

    ld.global.nc.u16 %h, [%vptr + 0]; cvt.f32.f16 %v0, %h;
    ld.global.nc.u16 %h, [%vptr + 64]; cvt.f32.f16 %v1, %h;
    ld.global.nc.u16 %h, [%vptr + 128]; cvt.f32.f16 %v2, %h;
    ld.global.nc.u16 %h, [%vptr + 192]; cvt.f32.f16 %v3, %h;

    mul.f32 %o0, %o0, %alpha; fma.rn.f32 %o0, %p, %v0, %o0;
    mul.f32 %o1, %o1, %alpha; fma.rn.f32 %o1, %p, %v1, %o1;
    mul.f32 %o2, %o2, %alpha; fma.rn.f32 %o2, %p, %v2, %o2;
    mul.f32 %o3, %o3, %alpha; fma.rn.f32 %o3, %p, %v3, %o3;

    add.u64 %kptr, %kptr, 2048;
    add.u64 %vptr, %vptr, 2048;
    add.u32 %k, %k, 1;
    setp.lt.u32 %p_loop, %k, %lim;
    @%p_loop bra K_LOOP;

    rcp.rn.f32 %inv_l, %l;
    mul.f32 %o0, %o0, %inv_l;
    mul.f32 %o1, %o1, %inv_l;
    mul.f32 %o2, %o2, %inv_l;
    mul.f32 %o3, %o3, %inv_l;

    mul.wide.u32 %off, %qrow, 2048;
    cvt.u64.u32 %qptr, %col_q; add.u64 %off, %off, %qptr; shl.b64 %off, %off, 1;
    add.u64 %qptr, %rOut, %off;
    cvt.rn.f16.f32 %h, %o0; st.global.u16 [%qptr + 0], %h;
    cvt.rn.f16.f32 %h, %o1; st.global.u16 [%qptr + 64], %h;
    cvt.rn.f16.f32 %h, %o2; st.global.u16 [%qptr + 128], %h;
    cvt.rn.f16.f32 %h, %o3; st.global.u16 [%qptr + 192], %h;
DONE:
    ret;
}
"#;

const KERNEL_GQA_DECODE_ATTN_F16: &str = r#"
.visible .entry hy_gqa_decode_attn_f16(
    .param .u64 pQ,
    .param .u64 pKCache,
    .param .u64 pVCache,
    .param .u64 pOut,
    .param .u32 pSeqLen
) {
    .shared .f32 s_m[8];
    .shared .f32 s_l[8];
    .shared .f32 s_o[1024];

    .reg .u64 %rQ, %rK, %rV, %rOut, %off, %kptr, %vptr, %qptr;
    .reg .u32 %seq, %hq, %hkv, %ltid, %warp, %lane, %k, %col_q, %col_kv, %soff, %sptr, %w;
    .reg .b16 %h;
    .reg .f32 %q0, %q1, %q2, %q3, %k0, %k1, %k2, %k3, %v0, %v1, %v2, %v3;
    .reg .f32 %o0, %o1, %o2, %o3, %dot, %tmp, %score, %m, %m_new, %l, %alpha, %p;
    .reg .f32 %gm, %gl, %wm, %wl, %wscale, %go0, %go1, %go2, %go3, %inv_l;
    .reg .pred %p0, %p_loop;

    ld.param.u64 %rQ, [pQ];
    ld.param.u64 %rK, [pKCache];
    ld.param.u64 %rV, [pVCache];
    ld.param.u64 %rOut, [pOut];
    ld.param.u32 %seq, [pSeqLen];

    mov.u32 %hq, %ctaid.x;
    shr.u32 %hkv, %hq, 1;
    mov.u32 %ltid, %tid.x;
    shr.u32 %warp, %ltid, 5;
    and.b32 %lane, %ltid, 31;

    shl.b32 %col_q, %hq, 7; add.u32 %col_q, %col_q, %lane;
    shl.b32 %col_kv, %hkv, 7; add.u32 %col_kv, %col_kv, %lane;

    cvt.u64.u32 %off, %col_q; shl.b64 %off, %off, 1; add.u64 %qptr, %rQ, %off;
    ld.global.nc.u16 %h, [%qptr + 0]; cvt.f32.f16 %q0, %h;
    ld.global.nc.u16 %h, [%qptr + 64]; cvt.f32.f16 %q1, %h;
    ld.global.nc.u16 %h, [%qptr + 128]; cvt.f32.f16 %q2, %h;
    ld.global.nc.u16 %h, [%qptr + 192]; cvt.f32.f16 %q3, %h;

    mul.f32 %q0, %q0, 0f3db504f3;
    mul.f32 %q1, %q1, 0f3db504f3;
    mul.f32 %q2, %q2, 0f3db504f3;
    mul.f32 %q3, %q3, 0f3db504f3;

    mov.f32 %m, 0fff800000;
    mov.f32 %l, 0f00000000;
    mov.f32 %o0, 0f00000000;
    mov.f32 %o1, 0f00000000;
    mov.f32 %o2, 0f00000000;
    mov.f32 %o3, 0f00000000;

    mov.u32 %k, %warp;
K_LOOP:
    setp.ge.u32 %p_loop, %k, %seq;
    @%p_loop bra K_DONE;

    mul.wide.u32 %off, %k, 1024;
    cvt.u64.u32 %kptr, %col_kv; add.u64 %off, %off, %kptr; shl.b64 %off, %off, 1;
    add.u64 %kptr, %rK, %off;
    add.u64 %vptr, %rV, %off;

    ld.global.nc.u16 %h, [%kptr + 0]; cvt.f32.f16 %k0, %h;
    ld.global.nc.u16 %h, [%kptr + 64]; cvt.f32.f16 %k1, %h;
    ld.global.nc.u16 %h, [%kptr + 128]; cvt.f32.f16 %k2, %h;
    ld.global.nc.u16 %h, [%kptr + 192]; cvt.f32.f16 %k3, %h;

    mul.f32 %dot, %q0, %k0;
    fma.rn.f32 %dot, %q1, %k1, %dot;
    fma.rn.f32 %dot, %q2, %k2, %dot;
    fma.rn.f32 %dot, %q3, %k3, %dot;

    shfl.sync.bfly.b32 %tmp, %dot, 16, 31, 0xffffffff; add.f32 %dot, %dot, %tmp;
    shfl.sync.bfly.b32 %tmp, %dot, 8, 31, 0xffffffff; add.f32 %dot, %dot, %tmp;
    shfl.sync.bfly.b32 %tmp, %dot, 4, 31, 0xffffffff; add.f32 %dot, %dot, %tmp;
    shfl.sync.bfly.b32 %tmp, %dot, 2, 31, 0xffffffff; add.f32 %dot, %dot, %tmp;
    shfl.sync.bfly.b32 %tmp, %dot, 1, 31, 0xffffffff; add.f32 %score, %dot, %tmp;

    max.f32 %m_new, %m, %score;
    sub.f32 %tmp, %m, %m_new;
    mul.f32 %tmp, %tmp, 0f3fb8aa3b;
    ex2.approx.f32 %alpha, %tmp;
    sub.f32 %tmp, %score, %m_new;
    mul.f32 %tmp, %tmp, 0f3fb8aa3b;
    ex2.approx.f32 %p, %tmp;

    fma.rn.f32 %l, %l, %alpha, %p;
    mov.f32 %m, %m_new;

    ld.global.nc.u16 %h, [%vptr + 0]; cvt.f32.f16 %v0, %h;
    ld.global.nc.u16 %h, [%vptr + 64]; cvt.f32.f16 %v1, %h;
    ld.global.nc.u16 %h, [%vptr + 128]; cvt.f32.f16 %v2, %h;
    ld.global.nc.u16 %h, [%vptr + 192]; cvt.f32.f16 %v3, %h;

    mul.f32 %o0, %o0, %alpha; fma.rn.f32 %o0, %p, %v0, %o0;
    mul.f32 %o1, %o1, %alpha; fma.rn.f32 %o1, %p, %v1, %o1;
    mul.f32 %o2, %o2, %alpha; fma.rn.f32 %o2, %p, %v2, %o2;
    mul.f32 %o3, %o3, %alpha; fma.rn.f32 %o3, %p, %v3, %o3;

    add.u32 %k, %k, 8;
    bra K_LOOP;

K_DONE:
    setp.eq.u32 %p0, %lane, 0;
    @!%p0 bra SKIP_ML;
    shl.b32 %soff, %warp, 2;
    mov.u32 %sptr, s_m; add.u32 %sptr, %sptr, %soff; st.shared.f32 [%sptr], %m;
    mov.u32 %sptr, s_l; add.u32 %sptr, %sptr, %soff; st.shared.f32 [%sptr], %l;
SKIP_ML:
    shl.b32 %soff, %warp, 7; add.u32 %soff, %soff, %lane; shl.b32 %soff, %soff, 2;
    mov.u32 %sptr, s_o; add.u32 %sptr, %sptr, %soff;
    st.shared.f32 [%sptr + 0], %o0;
    st.shared.f32 [%sptr + 128], %o1;
    st.shared.f32 [%sptr + 256], %o2;
    st.shared.f32 [%sptr + 384], %o3;
    bar.sync 0;

    setp.ne.u32 %p0, %warp, 0;
    @%p0 bra DONE;

    mov.f32 %gm, 0fff800000;
    mov.u32 %w, 0;
MAX_W:
    shl.b32 %soff, %w, 2;
    mov.u32 %sptr, s_m; add.u32 %sptr, %sptr, %soff;
    ld.shared.f32 %wm, [%sptr];
    max.f32 %gm, %gm, %wm;
    add.u32 %w, %w, 1;
    setp.lt.u32 %p0, %w, 8;
    @%p0 bra MAX_W;

    mov.f32 %gl, 0f00000000;
    mov.f32 %go0, 0f00000000;
    mov.f32 %go1, 0f00000000;
    mov.f32 %go2, 0f00000000;
    mov.f32 %go3, 0f00000000;
    mov.u32 %w, 0;
MERGE_W:
    shl.b32 %soff, %w, 2;
    mov.u32 %sptr, s_m; add.u32 %sptr, %sptr, %soff; ld.shared.f32 %wm, [%sptr];
    mov.u32 %sptr, s_l; add.u32 %sptr, %sptr, %soff; ld.shared.f32 %wl, [%sptr];
    setp.eq.f32 %p0, %wl, 0f00000000;
    @%p0 bra NEXT_W;
    sub.f32 %tmp, %wm, %gm;
    mul.f32 %tmp, %tmp, 0f3fb8aa3b;
    ex2.approx.f32 %wscale, %tmp;
    fma.rn.f32 %gl, %wl, %wscale, %gl;

    shl.b32 %soff, %w, 7; add.u32 %soff, %soff, %lane; shl.b32 %soff, %soff, 2;
    mov.u32 %sptr, s_o; add.u32 %sptr, %sptr, %soff;
    ld.shared.f32 %o0, [%sptr + 0]; fma.rn.f32 %go0, %o0, %wscale, %go0;
    ld.shared.f32 %o1, [%sptr + 128]; fma.rn.f32 %go1, %o1, %wscale, %go1;
    ld.shared.f32 %o2, [%sptr + 256]; fma.rn.f32 %go2, %o2, %wscale, %go2;
    ld.shared.f32 %o3, [%sptr + 384]; fma.rn.f32 %go3, %o3, %wscale, %go3;
NEXT_W:
    add.u32 %w, %w, 1;
    setp.lt.u32 %p0, %w, 8;
    @%p0 bra MERGE_W;

    rcp.rn.f32 %inv_l, %gl;
    mul.f32 %go0, %go0, %inv_l;
    mul.f32 %go1, %go1, %inv_l;
    mul.f32 %go2, %go2, %inv_l;
    mul.f32 %go3, %go3, %inv_l;

    cvt.u64.u32 %off, %col_q; shl.b64 %off, %off, 1; add.u64 %qptr, %rOut, %off;
    cvt.rn.f16.f32 %h, %go0; st.global.u16 [%qptr + 0], %h;
    cvt.rn.f16.f32 %h, %go1; st.global.u16 [%qptr + 64], %h;
    cvt.rn.f16.f32 %h, %go2; st.global.u16 [%qptr + 128], %h;
    cvt.rn.f16.f32 %h, %go3; st.global.u16 [%qptr + 192], %h;
DONE:
    ret;
}
"#;

const KERNEL_SWIGLU_F16: &str = r#"
.visible .entry hy_swiglu_f16(
    .param .u64 pGate,
    .param .u64 pUp,
    .param .u64 pOut,
    .param .u32 pN
) {
    .reg .u64 %rG, %rU, %rO, %off, %ptr;
    .reg .u32 %N, %idx, %ltid;
    .reg .b16 %hg, %hu;
    .reg .f32 %g, %u, %e, %y;
    .reg .pred %p0;

    ld.param.u64 %rG, [pGate];
    ld.param.u64 %rU, [pUp];
    ld.param.u64 %rO, [pOut];
    ld.param.u32 %N, [pN];

    mov.u32 %idx, %ctaid.x;
    mov.u32 %ltid, %tid.x;
    mad.lo.u32 %idx, %idx, 256, %ltid;
    setp.ge.u32 %p0, %idx, %N;
    @%p0 bra DONE;

    cvt.u64.u32 %off, %idx; shl.b64 %off, %off, 1;
    add.u64 %ptr, %rG, %off; ld.global.u16 %hg, [%ptr];
    add.u64 %ptr, %rU, %off; ld.global.u16 %hu, [%ptr];
    cvt.f32.f16 %g, %hg;
    cvt.f32.f16 %u, %hu;

    mul.f32 %e, %g, 0fbfb8aa3b;
    ex2.approx.f32 %e, %e;
    add.f32 %e, %e, 0f3f800000;
    rcp.rn.f32 %e, %e;
    mul.f32 %y, %g, %e;
    mul.f32 %y, %y, %u;
    cvt.rn.f16.f32 %hg, %y;
    add.u64 %ptr, %rO, %off; st.global.u16 [%ptr], %hg;
DONE:
    ret;
}
"#;

const KERNEL_EMBED_LOOKUP_Q8_F16: &str = r#"
.visible .entry hy_embed_lookup_q8_f16(
    .param .u64 pQs,
    .param .u64 pD,
    .param .u64 pIds,
    .param .u64 pOut
) {
    .reg .u64 %rQs, %rD, %rIds, %rOut, %off, %ptr;
    .reg .u32 %row, %t, %tok_id, %blk, %gblk, %gidx, %q0, %q1;
    .reg .s32 %i0, %i1, %i2, %i3;
    .reg .b16 %dh;
    .reg .f32 %df, %f0, %f1, %f2, %f3;
    .reg .b32 %h0, %h1, %h2, %h3;

    ld.param.u64 %rQs, [pQs];
    ld.param.u64 %rD, [pD];
    ld.param.u64 %rIds, [pIds];
    ld.param.u64 %rOut, [pOut];

    mov.u32 %row, %ctaid.x;
    mov.u32 %t, %tid.x;
    cvt.u64.u32 %off, %row; shl.b64 %off, %off, 2;
    add.u64 %ptr, %rIds, %off;
    ld.global.nc.u32 %tok_id, [%ptr];

    shr.u32 %blk, %t, 2;
    shl.b32 %gblk, %tok_id, 5; add.u32 %gblk, %gblk, %blk;
    cvt.u64.u32 %off, %gblk; shl.b64 %off, %off, 1;
    add.u64 %ptr, %rD, %off;
    ld.global.nc.u16 %dh, [%ptr];
    cvt.f32.f16 %df, %dh;

    shl.b32 %gidx, %tok_id, 7; add.u32 %gidx, %gidx, %t;
    cvt.u64.u32 %off, %gidx; shl.b64 %off, %off, 3;
    add.u64 %ptr, %rQs, %off;
    ld.global.nc.v2.u32 {%q0, %q1}, [%ptr];

    bfe.s32 %i0, %q0, 0, 8; bfe.s32 %i1, %q0, 8, 8; bfe.s32 %i2, %q0, 16, 8; bfe.s32 %i3, %q0, 24, 8;
    cvt.rn.f32.s32 %f0, %i0; mul.f32 %f0, %f0, %df;
    cvt.rn.f32.s32 %f1, %i1; mul.f32 %f1, %f1, %df;
    cvt.rn.f32.s32 %f2, %i2; mul.f32 %f2, %f2, %df;
    cvt.rn.f32.s32 %f3, %i3; mul.f32 %f3, %f3, %df;
    cvt.rn.f16x2.f32 %h0, %f1, %f0;
    cvt.rn.f16x2.f32 %h1, %f3, %f2;

    bfe.s32 %i0, %q1, 0, 8; bfe.s32 %i1, %q1, 8, 8; bfe.s32 %i2, %q1, 16, 8; bfe.s32 %i3, %q1, 24, 8;
    cvt.rn.f32.s32 %f0, %i0; mul.f32 %f0, %f0, %df;
    cvt.rn.f32.s32 %f1, %i1; mul.f32 %f1, %f1, %df;
    cvt.rn.f32.s32 %f2, %i2; mul.f32 %f2, %f2, %df;
    cvt.rn.f32.s32 %f3, %i3; mul.f32 %f3, %f3, %df;
    cvt.rn.f16x2.f32 %h2, %f1, %f0;
    cvt.rn.f16x2.f32 %h3, %f3, %f2;

    shl.b32 %gidx, %row, 7; add.u32 %gidx, %gidx, %t;
    cvt.u64.u32 %off, %gidx; shl.b64 %off, %off, 4;
    add.u64 %ptr, %rOut, %off;
    st.global.v4.u32 [%ptr], {%h0, %h1, %h2, %h3};
    ret;
}
"#;

/// Fused single-token Decode QKV projection directly into Q, K_cache[pos], V_cache[pos].
/// Grid: `(512, 1, 1)` (4096 / 8 rows), Block: `(256, 1, 1)` (8 warps sharing `x[1024]` in smem).
const KERNEL_GEMV_QKV_Q8_F16: &str = r#"
.visible .entry hy_gemv_qkv_q8_f16(
    .param .u64 pQQs, .param .u64 pQD,
    .param .u64 pKQs, .param .u64 pKD,
    .param .u64 pVQs, .param .u64 pVD,
    .param .u64 pX,
    .param .u64 pOutQ, .param .u64 pOutK, .param .u64 pOutV
) {
    .shared .align 16 .b8 s_x[2048];

    .reg .u64 %rQs, %rD, %rX, %rY, %off, %row_blk64, %gblk64, %ptr;
    .reg .u32 %ltid, %bid, %warp, %lane, %grow, %row, %sub, %kblk, %soff, %sptr;
    .reg .u32 %q0, %q1, %x0, %x1, %x2, %x3;
    .reg .s32 %i0, %i1, %i2, %i3;
    .reg .b16 %dh, %h0, %h1;
    .reg .f32 %df, %acc, %dot, %tmp, %xf0, %xf1, %wf;
    .reg .pred %p0, %p1, %p_loop;

    ld.param.u64 %rX, [pX];
    mov.u32 %ltid, %tid.x;
    mov.u32 %bid, %ctaid.x;

    // 256 threads x 8 bytes = 2048 bytes = full x[1024] f16
    shl.b32 %soff, %ltid, 3;
    cvt.u64.u32 %off, %soff;
    add.u64 %ptr, %rX, %off;
    ld.global.nc.v2.u32 {%x0, %x1}, [%ptr];
    mov.u32 %sptr, s_x; add.u32 %sptr, %sptr, %soff;
    st.shared.v2.u32 [%sptr], {%x0, %x1};
    bar.sync 0;

    shr.u32 %warp, %ltid, 5;
    and.b32 %lane, %ltid, 31;
    shl.b32 %grow, %bid, 3;
    add.u32 %grow, %grow, %warp;

    setp.lt.u32 %p0, %grow, 2048;
    @%p0 bra SEL_Q;
    setp.lt.u32 %p1, %grow, 3072;
    @%p1 bra SEL_K;
    ld.param.u64 %rQs, [pVQs];
    ld.param.u64 %rD, [pVD];
    ld.param.u64 %rY, [pOutV];
    sub.u32 %row, %grow, 3072;
    bra RUN;
SEL_K:
    ld.param.u64 %rQs, [pKQs];
    ld.param.u64 %rD, [pKD];
    ld.param.u64 %rY, [pOutK];
    sub.u32 %row, %grow, 2048;
    bra RUN;
SEL_Q:
    ld.param.u64 %rQs, [pQQs];
    ld.param.u64 %rD, [pQD];
    ld.param.u64 %rY, [pOutQ];
    mov.u32 %row, %grow;

RUN:
    mul.wide.u32 %row_blk64, %row, 32;
    shr.u32 %kblk, %lane, 2;
    and.b32 %sub, %lane, 3;
    mov.f32 %acc, 0f00000000;

LOOP_K:
    setp.ge.u32 %p_loop, %kblk, 32;
    @%p_loop bra REDUCE;

    cvt.u64.u32 %gblk64, %kblk;
    add.u64 %gblk64, %row_blk64, %gblk64;
    shl.b64 %off, %gblk64, 1;
    add.u64 %ptr, %rD, %off;
    ld.global.nc.u16 %dh, [%ptr];
    cvt.f32.f16 %df, %dh;

    shl.b64 %off, %gblk64, 5;
    cvt.u64.u32 %gblk64, %sub; shl.b64 %gblk64, %gblk64, 3;
    add.u64 %off, %off, %gblk64;
    add.u64 %ptr, %rQs, %off;
    ld.global.nc.v2.u32 {%q0, %q1}, [%ptr];

    shl.b32 %soff, %kblk, 6; // kblk * 32 * 2 bytes
    mad.lo.u32 %soff, %sub, 16, %soff;
    mov.u32 %sptr, s_x; add.u32 %sptr, %sptr, %soff;
    ld.shared.v4.u32 {%x0, %x1, %x2, %x3}, [%sptr];

    mov.f32 %dot, 0f00000000;
    bfe.s32 %i0, %q0, 0, 8; bfe.s32 %i1, %q0, 8, 8; bfe.s32 %i2, %q0, 16, 8; bfe.s32 %i3, %q0, 24, 8;
    mov.b32 {%h0, %h1}, %x0; cvt.f32.f16 %xf0, %h0; cvt.f32.f16 %xf1, %h1;
    cvt.rn.f32.s32 %wf, %i0; fma.rn.f32 %dot, %wf, %xf0, %dot;
    cvt.rn.f32.s32 %wf, %i1; fma.rn.f32 %dot, %wf, %xf1, %dot;
    mov.b32 {%h0, %h1}, %x1; cvt.f32.f16 %xf0, %h0; cvt.f32.f16 %xf1, %h1;
    cvt.rn.f32.s32 %wf, %i2; fma.rn.f32 %dot, %wf, %xf0, %dot;
    cvt.rn.f32.s32 %wf, %i3; fma.rn.f32 %dot, %wf, %xf1, %dot;

    bfe.s32 %i0, %q1, 0, 8; bfe.s32 %i1, %q1, 8, 8; bfe.s32 %i2, %q1, 16, 8; bfe.s32 %i3, %q1, 24, 8;
    mov.b32 {%h0, %h1}, %x2; cvt.f32.f16 %xf0, %h0; cvt.f32.f16 %xf1, %h1;
    cvt.rn.f32.s32 %wf, %i0; fma.rn.f32 %dot, %wf, %xf0, %dot;
    cvt.rn.f32.s32 %wf, %i1; fma.rn.f32 %dot, %wf, %xf1, %dot;
    mov.b32 {%h0, %h1}, %x3; cvt.f32.f16 %xf0, %h0; cvt.f32.f16 %xf1, %h1;
    cvt.rn.f32.s32 %wf, %i2; fma.rn.f32 %dot, %wf, %xf0, %dot;
    cvt.rn.f32.s32 %wf, %i3; fma.rn.f32 %dot, %wf, %xf1, %dot;

    fma.rn.f32 %acc, %dot, %df, %acc;
    add.u32 %kblk, %kblk, 8;
    bra LOOP_K;

REDUCE:
    shfl.sync.bfly.b32 %tmp, %acc, 16, 31, 0xffffffff; add.f32 %acc, %acc, %tmp;
    shfl.sync.bfly.b32 %tmp, %acc, 8, 31, 0xffffffff; add.f32 %acc, %acc, %tmp;
    shfl.sync.bfly.b32 %tmp, %acc, 4, 31, 0xffffffff; add.f32 %acc, %acc, %tmp;
    shfl.sync.bfly.b32 %tmp, %acc, 2, 31, 0xffffffff; add.f32 %acc, %acc, %tmp;
    shfl.sync.bfly.b32 %tmp, %acc, 1, 31, 0xffffffff; add.f32 %acc, %acc, %tmp;

    setp.ne.u32 %p0, %lane, 0;
    @%p0 bra DONE;
    cvt.u64.u32 %off, %row; shl.b64 %off, %off, 1;
    add.u64 %ptr, %rY, %off;
    cvt.rn.f16.f32 %dh, %acc;
    st.global.u16 [%ptr], %dh;
DONE:
    ret;
}
"#;

/// Fused single-token Decode Gate + Up + SwiGLU (`K = 1024`, `N = 3584`).
/// Grid: `(448, 1, 1)` (3584 / 8 rows), Block: `(256, 1, 1)` (8 warps sharing `x[1024]` in smem).
const KERNEL_GEMV_GATE_UP_SWIGLU_Q8_F16: &str = r#"
.visible .entry hy_gemv_gate_up_swiglu_q8_f16(
    .param .u64 pGQs, .param .u64 pGD,
    .param .u64 pUQs, .param .u64 pUD,
    .param .u64 pX,
    .param .u64 pOut
) {
    .shared .align 16 .b8 s_x[2048];

    .reg .u64 %rGQs, %rGD, %rUQs, %rUD, %rX, %rOut, %off, %row_blk64, %gblk64, %ptr;
    .reg .u32 %ltid, %bid, %warp, %lane, %row, %sub, %kblk, %soff, %sptr;
    .reg .u32 %q0, %q1, %x0, %x1, %x2, %x3;
    .reg .s32 %i0, %i1, %i2, %i3;
    .reg .b16 %dh, %h0, %h1;
    .reg .f32 %df, %acc_g, %acc_u, %dot, %tmp, %xf0, %xf1, %xf2, %xf3, %xf4, %xf5, %xf6, %xf7, %wf, %e;
    .reg .pred %p0, %p_loop;

    ld.param.u64 %rGQs, [pGQs];
    ld.param.u64 %rGD, [pGD];
    ld.param.u64 %rUQs, [pUQs];
    ld.param.u64 %rUD, [pUD];
    ld.param.u64 %rX, [pX];
    ld.param.u64 %rOut, [pOut];

    mov.u32 %ltid, %tid.x;
    mov.u32 %bid, %ctaid.x;

    shl.b32 %soff, %ltid, 3;
    cvt.u64.u32 %off, %soff;
    add.u64 %ptr, %rX, %off;
    ld.global.nc.v2.u32 {%x0, %x1}, [%ptr];
    mov.u32 %sptr, s_x; add.u32 %sptr, %sptr, %soff;
    st.shared.v2.u32 [%sptr], {%x0, %x1};
    bar.sync 0;

    shr.u32 %warp, %ltid, 5;
    and.b32 %lane, %ltid, 31;
    shl.b32 %row, %bid, 3;
    add.u32 %row, %row, %warp;

    mul.wide.u32 %row_blk64, %row, 32;
    shr.u32 %kblk, %lane, 2;
    and.b32 %sub, %lane, 3;
    mov.f32 %acc_g, 0f00000000;
    mov.f32 %acc_u, 0f00000000;

LOOP_K:
    setp.ge.u32 %p_loop, %kblk, 32;
    @%p_loop bra REDUCE;

    shl.b32 %soff, %kblk, 6;
    mad.lo.u32 %soff, %sub, 16, %soff;
    mov.u32 %sptr, s_x; add.u32 %sptr, %sptr, %soff;
    ld.shared.v4.u32 {%x0, %x1, %x2, %x3}, [%sptr];
    mov.b32 {%h0, %h1}, %x0; cvt.f32.f16 %xf0, %h0; cvt.f32.f16 %xf1, %h1;
    mov.b32 {%h0, %h1}, %x1; cvt.f32.f16 %xf2, %h0; cvt.f32.f16 %xf3, %h1;
    mov.b32 {%h0, %h1}, %x2; cvt.f32.f16 %xf4, %h0; cvt.f32.f16 %xf5, %h1;
    mov.b32 {%h0, %h1}, %x3; cvt.f32.f16 %xf6, %h0; cvt.f32.f16 %xf7, %h1;

    cvt.u64.u32 %gblk64, %kblk;
    add.u64 %gblk64, %row_blk64, %gblk64;

    // Gate block
    shl.b64 %off, %gblk64, 1;
    add.u64 %ptr, %rGD, %off; ld.global.nc.u16 %dh, [%ptr]; cvt.f32.f16 %df, %dh;
    shl.b64 %off, %gblk64, 5;
    cvt.u64.u32 %ptr, %sub; shl.b64 %ptr, %ptr, 3; add.u64 %off, %off, %ptr;
    add.u64 %ptr, %rGQs, %off; ld.global.nc.v2.u32 {%q0, %q1}, [%ptr];

    mov.f32 %dot, 0f00000000;
    bfe.s32 %i0, %q0, 0, 8; bfe.s32 %i1, %q0, 8, 8; bfe.s32 %i2, %q0, 16, 8; bfe.s32 %i3, %q0, 24, 8;
    cvt.rn.f32.s32 %wf, %i0; fma.rn.f32 %dot, %wf, %xf0, %dot;
    cvt.rn.f32.s32 %wf, %i1; fma.rn.f32 %dot, %wf, %xf1, %dot;
    cvt.rn.f32.s32 %wf, %i2; fma.rn.f32 %dot, %wf, %xf2, %dot;
    cvt.rn.f32.s32 %wf, %i3; fma.rn.f32 %dot, %wf, %xf3, %dot;
    bfe.s32 %i0, %q1, 0, 8; bfe.s32 %i1, %q1, 8, 8; bfe.s32 %i2, %q1, 16, 8; bfe.s32 %i3, %q1, 24, 8;
    cvt.rn.f32.s32 %wf, %i0; fma.rn.f32 %dot, %wf, %xf4, %dot;
    cvt.rn.f32.s32 %wf, %i1; fma.rn.f32 %dot, %wf, %xf5, %dot;
    cvt.rn.f32.s32 %wf, %i2; fma.rn.f32 %dot, %wf, %xf6, %dot;
    cvt.rn.f32.s32 %wf, %i3; fma.rn.f32 %dot, %wf, %xf7, %dot;
    fma.rn.f32 %acc_g, %dot, %df, %acc_g;

    // Up block
    shl.b64 %off, %gblk64, 1;
    add.u64 %ptr, %rUD, %off; ld.global.nc.u16 %dh, [%ptr]; cvt.f32.f16 %df, %dh;
    shl.b64 %off, %gblk64, 5;
    cvt.u64.u32 %ptr, %sub; shl.b64 %ptr, %ptr, 3; add.u64 %off, %off, %ptr;
    add.u64 %ptr, %rUQs, %off; ld.global.nc.v2.u32 {%q0, %q1}, [%ptr];

    mov.f32 %dot, 0f00000000;
    bfe.s32 %i0, %q0, 0, 8; bfe.s32 %i1, %q0, 8, 8; bfe.s32 %i2, %q0, 16, 8; bfe.s32 %i3, %q0, 24, 8;
    cvt.rn.f32.s32 %wf, %i0; fma.rn.f32 %dot, %wf, %xf0, %dot;
    cvt.rn.f32.s32 %wf, %i1; fma.rn.f32 %dot, %wf, %xf1, %dot;
    cvt.rn.f32.s32 %wf, %i2; fma.rn.f32 %dot, %wf, %xf2, %dot;
    cvt.rn.f32.s32 %wf, %i3; fma.rn.f32 %dot, %wf, %xf3, %dot;
    bfe.s32 %i0, %q1, 0, 8; bfe.s32 %i1, %q1, 8, 8; bfe.s32 %i2, %q1, 16, 8; bfe.s32 %i3, %q1, 24, 8;
    cvt.rn.f32.s32 %wf, %i0; fma.rn.f32 %dot, %wf, %xf4, %dot;
    cvt.rn.f32.s32 %wf, %i1; fma.rn.f32 %dot, %wf, %xf5, %dot;
    cvt.rn.f32.s32 %wf, %i2; fma.rn.f32 %dot, %wf, %xf6, %dot;
    cvt.rn.f32.s32 %wf, %i3; fma.rn.f32 %dot, %wf, %xf7, %dot;
    fma.rn.f32 %acc_u, %dot, %df, %acc_u;

    add.u32 %kblk, %kblk, 8;
    bra LOOP_K;

REDUCE:
    shfl.sync.bfly.b32 %tmp, %acc_g, 16, 31, 0xffffffff; add.f32 %acc_g, %acc_g, %tmp;
    shfl.sync.bfly.b32 %tmp, %acc_g, 8, 31, 0xffffffff; add.f32 %acc_g, %acc_g, %tmp;
    shfl.sync.bfly.b32 %tmp, %acc_g, 4, 31, 0xffffffff; add.f32 %acc_g, %acc_g, %tmp;
    shfl.sync.bfly.b32 %tmp, %acc_g, 2, 31, 0xffffffff; add.f32 %acc_g, %acc_g, %tmp;
    shfl.sync.bfly.b32 %tmp, %acc_g, 1, 31, 0xffffffff; add.f32 %acc_g, %acc_g, %tmp;

    shfl.sync.bfly.b32 %tmp, %acc_u, 16, 31, 0xffffffff; add.f32 %acc_u, %acc_u, %tmp;
    shfl.sync.bfly.b32 %tmp, %acc_u, 8, 31, 0xffffffff; add.f32 %acc_u, %acc_u, %tmp;
    shfl.sync.bfly.b32 %tmp, %acc_u, 4, 31, 0xffffffff; add.f32 %acc_u, %acc_u, %tmp;
    shfl.sync.bfly.b32 %tmp, %acc_u, 2, 31, 0xffffffff; add.f32 %acc_u, %acc_u, %tmp;
    shfl.sync.bfly.b32 %tmp, %acc_u, 1, 31, 0xffffffff; add.f32 %acc_u, %acc_u, %tmp;

    setp.ne.u32 %p0, %lane, 0;
    @%p0 bra DONE;

    mul.f32 %e, %acc_g, 0fbfb8aa3b;
    ex2.approx.f32 %e, %e;
    add.f32 %e, %e, 0f3f800000;
    rcp.rn.f32 %e, %e;
    mul.f32 %acc_g, %acc_g, %e;
    mul.f32 %acc_g, %acc_g, %acc_u;

    cvt.u64.u32 %off, %row; shl.b64 %off, %off, 1;
    add.u64 %ptr, %rOut, %off;
    cvt.rn.f16.f32 %dh, %acc_g;
    st.global.u16 [%ptr], %dh;
DONE:
    ret;
}
"#;

#[derive(Clone, Copy)]
enum GemvOut {
    F16Res,
    F32,
}

/// Shared-memory activation broadcast Q8_0 x F16 Decode GEMV (supports K <= 3584, 8 rows/CTA).
fn emit_gemv_q8_smem(out: &mut String, name: &str, mode: GemvOut) {
    let res_param = matches!(mode, GemvOut::F16Res)
        .then_some("\n    .param .u64 pRes,")
        .unwrap_or("");
    let res_load = matches!(mode, GemvOut::F16Res)
        .then_some("\n    ld.param.u64 %rRes, [pRes];")
        .unwrap_or("");
    let store = match mode {
        GemvOut::F16Res => {
            r#"
    cvt.u64.u32 %off, %row; shl.b64 %off, %off, 1;
    add.u64 %ptr, %rRes, %off;
    ld.global.u16 %dh, [%ptr];
    cvt.f32.f16 %tmp, %dh;
    add.f32 %acc, %acc, %tmp;
    cvt.rn.f16.f32 %dh, %acc;
    add.u64 %ptr, %rY, %off;
    st.global.u16 [%ptr], %dh;"#
        }
        GemvOut::F32 => {
            r#"
    cvt.u64.u32 %off, %row; shl.b64 %off, %off, 2;
    add.u64 %ptr, %rY, %off;
    st.global.f32 [%ptr], %acc;"#
        }
    };
    let _ = writeln!(
        out,
        r#"
.visible .entry {name}(
    .param .u64 pQs,
    .param .u64 pD,
    .param .u64 pX,
    .param .u64 pY,{res_param}
    .param .u32 pN,
    .param .u32 pK
) {{
    .shared .align 16 .b8 s_x[7168]; // up to 3584 f16

    .reg .u64 %rQs, %rD, %rX, %rY, %rRes, %off, %row_blk64, %gblk64, %ptr;
    .reg .u32 %N, %K, %kbytes, %nblks, %ltid, %bid, %warp, %lane, %row, %sub, %kblk, %soff, %sptr;
    .reg .u32 %q0, %q1, %x0, %x1, %x2, %x3;
    .reg .s32 %i0, %i1, %i2, %i3;
    .reg .b16 %dh, %h0, %h1;
    .reg .f32 %df, %acc, %dot, %tmp, %xf0, %xf1, %wf;
    .reg .pred %p0, %p_loop;

    ld.param.u64 %rQs, [pQs];
    ld.param.u64 %rD, [pD];
    ld.param.u64 %rX, [pX];
    ld.param.u64 %rY, [pY];{res_load}
    ld.param.u32 %N, [pN];
    ld.param.u32 %K, [pK];

    mov.u32 %ltid, %tid.x;
    mov.u32 %bid, %ctaid.x;
    shl.b32 %kbytes, %K, 1;

    // Cooperatively load x[0..K] f16 into s_x in 16B chunks (4096B/pass -> max 2 passes for 7168B)
    shl.b32 %soff, %ltid, 4;
LD_X:
    setp.ge.u32 %p0, %soff, %kbytes;
    @%p0 bra LD_X_DONE;
    cvt.u64.u32 %off, %soff;
    add.u64 %ptr, %rX, %off;
    ld.global.nc.v4.u32 {{%x0, %x1, %x2, %x3}}, [%ptr];
    mov.u32 %sptr, s_x; add.u32 %sptr, %sptr, %soff;
    st.shared.v4.u32 [%sptr], {{%x0, %x1, %x2, %x3}};
    add.u32 %soff, %soff, 4096;
    bra LD_X;
LD_X_DONE:
    bar.sync 0;

    shr.u32 %warp, %ltid, 5;
    and.b32 %lane, %ltid, 31;
    shl.b32 %row, %bid, 3;
    add.u32 %row, %row, %warp;
    setp.ge.u32 %p0, %row, %N;
    @%p0 bra DONE;

    shr.u32 %nblks, %K, 5;
    mul.wide.u32 %row_blk64, %row, %nblks;
    shr.u32 %kblk, %lane, 2;
    and.b32 %sub, %lane, 3;
    mov.f32 %acc, 0f00000000;

LOOP_K:
    setp.ge.u32 %p_loop, %kblk, %nblks;
    @%p_loop bra REDUCE;

    cvt.u64.u32 %gblk64, %kblk;
    add.u64 %gblk64, %row_blk64, %gblk64;
    shl.b64 %off, %gblk64, 1;
    add.u64 %ptr, %rD, %off;
    ld.global.nc.u16 %dh, [%ptr];
    cvt.f32.f16 %df, %dh;

    shl.b64 %off, %gblk64, 5;
    cvt.u64.u32 %gblk64, %sub; shl.b64 %gblk64, %gblk64, 3;
    add.u64 %off, %off, %gblk64;
    add.u64 %ptr, %rQs, %off;
    ld.global.nc.v2.u32 {{%q0, %q1}}, [%ptr];

    shl.b32 %soff, %kblk, 6;
    mad.lo.u32 %soff, %sub, 16, %soff;
    mov.u32 %sptr, s_x; add.u32 %sptr, %sptr, %soff;
    ld.shared.v4.u32 {{%x0, %x1, %x2, %x3}}, [%sptr];

    mov.f32 %dot, 0f00000000;
    bfe.s32 %i0, %q0, 0, 8; bfe.s32 %i1, %q0, 8, 8; bfe.s32 %i2, %q0, 16, 8; bfe.s32 %i3, %q0, 24, 8;
    mov.b32 {{%h0, %h1}}, %x0; cvt.f32.f16 %xf0, %h0; cvt.f32.f16 %xf1, %h1;
    cvt.rn.f32.s32 %wf, %i0; fma.rn.f32 %dot, %wf, %xf0, %dot;
    cvt.rn.f32.s32 %wf, %i1; fma.rn.f32 %dot, %wf, %xf1, %dot;
    mov.b32 {{%h0, %h1}}, %x1; cvt.f32.f16 %xf0, %h0; cvt.f32.f16 %xf1, %h1;
    cvt.rn.f32.s32 %wf, %i2; fma.rn.f32 %dot, %wf, %xf0, %dot;
    cvt.rn.f32.s32 %wf, %i3; fma.rn.f32 %dot, %wf, %xf1, %dot;

    bfe.s32 %i0, %q1, 0, 8; bfe.s32 %i1, %q1, 8, 8; bfe.s32 %i2, %q1, 16, 8; bfe.s32 %i3, %q1, 24, 8;
    mov.b32 {{%h0, %h1}}, %x2; cvt.f32.f16 %xf0, %h0; cvt.f32.f16 %xf1, %h1;
    cvt.rn.f32.s32 %wf, %i0; fma.rn.f32 %dot, %wf, %xf0, %dot;
    cvt.rn.f32.s32 %wf, %i1; fma.rn.f32 %dot, %wf, %xf1, %dot;
    mov.b32 {{%h0, %h1}}, %x3; cvt.f32.f16 %xf0, %h0; cvt.f32.f16 %xf1, %h1;
    cvt.rn.f32.s32 %wf, %i2; fma.rn.f32 %dot, %wf, %xf0, %dot;
    cvt.rn.f32.s32 %wf, %i3; fma.rn.f32 %dot, %wf, %xf1, %dot;

    fma.rn.f32 %acc, %dot, %df, %acc;
    add.u32 %kblk, %kblk, 8;
    bra LOOP_K;

REDUCE:
    shfl.sync.bfly.b32 %tmp, %acc, 16, 31, 0xffffffff; add.f32 %acc, %acc, %tmp;
    shfl.sync.bfly.b32 %tmp, %acc, 8, 31, 0xffffffff; add.f32 %acc, %acc, %tmp;
    shfl.sync.bfly.b32 %tmp, %acc, 4, 31, 0xffffffff; add.f32 %acc, %acc, %tmp;
    shfl.sync.bfly.b32 %tmp, %acc, 2, 31, 0xffffffff; add.f32 %acc, %acc, %tmp;
    shfl.sync.bfly.b32 %tmp, %acc, 1, 31, 0xffffffff; add.f32 %acc, %acc, %tmp;

    setp.ne.u32 %p0, %lane, 0;
    @%p0 bra DONE;{store}
DONE:
    ret;
}}
"#
    );
}

const KERNEL_ARGMAX_F32_STAGE1: &str = r#"
.visible .entry hy_argmax_stage1(
    .param .u64 pLogits,
    .param .u64 pOutVal,
    .param .u64 pOutIdx,
    .param .u32 pN
) {
    .shared .f32 s_val[256];
    .shared .u32 s_idx[256];
    .reg .u64 %rL, %rOV, %rOI, %off, %ptr;
    .reg .u32 %N, %ltid, %bid, %i, %stride, %best_i, %other_i, %s, %sptr;
    .reg .f32 %best_v, %v, %other_v;
    .reg .pred %p0, %p1;

    ld.param.u64 %rL, [pLogits];
    ld.param.u64 %rOV, [pOutVal];
    ld.param.u64 %rOI, [pOutIdx];
    ld.param.u32 %N, [pN];

    mov.u32 %ltid, %tid.x;
    mov.u32 %bid, %ctaid.x;
    mad.lo.u32 %i, %bid, 256, %ltid;
    mov.u32 %stride, 65536;

    mov.f32 %best_v, 0fff800000;
    mov.u32 %best_i, 0;
SCAN:
    setp.ge.u32 %p0, %i, %N;
    @%p0 bra END_SCAN;
    cvt.u64.u32 %off, %i; shl.b64 %off, %off, 2;
    add.u64 %ptr, %rL, %off;
    ld.global.nc.f32 %v, [%ptr];
    setp.gt.f32 %p1, %v, %best_v;
    @%p1 mov.f32 %best_v, %v;
    @%p1 mov.u32 %best_i, %i;
    add.u32 %i, %i, %stride;
    bra SCAN;
END_SCAN:
    shl.b32 %s, %ltid, 2;
    mov.u32 %sptr, s_val; add.u32 %sptr, %sptr, %s; st.shared.f32 [%sptr], %best_v;
    mov.u32 %sptr, s_idx; add.u32 %sptr, %sptr, %s; st.shared.u32 [%sptr], %best_i;
    bar.sync 0;

    mov.u32 %stride, 128;
RED:
    setp.lt.u32 %p0, %ltid, %stride;
    @!%p0 bra RED_NEXT;
    add.u32 %i, %ltid, %stride;
    shl.b32 %s, %i, 2;
    mov.u32 %sptr, s_val; add.u32 %sptr, %sptr, %s; ld.shared.f32 %other_v, [%sptr];
    mov.u32 %sptr, s_idx; add.u32 %sptr, %sptr, %s; ld.shared.u32 %other_i, [%sptr];
    setp.gt.f32 %p1, %other_v, %best_v;
    @%p1 mov.f32 %best_v, %other_v;
    @%p1 mov.u32 %best_i, %other_i;
    shl.b32 %s, %ltid, 2;
    mov.u32 %sptr, s_val; add.u32 %sptr, %sptr, %s; st.shared.f32 [%sptr], %best_v;
    mov.u32 %sptr, s_idx; add.u32 %sptr, %sptr, %s; st.shared.u32 [%sptr], %best_i;
RED_NEXT:
    bar.sync 0;
    shr.u32 %stride, %stride, 1;
    setp.gt.u32 %p0, %stride, 0;
    @%p0 bra RED;

    setp.ne.u32 %p0, %ltid, 0;
    @%p0 bra DONE;
    cvt.u64.u32 %off, %bid; shl.b64 %off, %off, 2;
    add.u64 %ptr, %rOV, %off; st.global.f32 [%ptr], %best_v;
    add.u64 %ptr, %rOI, %off; st.global.u32 [%ptr], %best_i;
DONE:
    ret;
}
"#;

const KERNEL_ARGMAX_F32_STAGE2: &str = r#"
.visible .entry hy_argmax_stage2(
    .param .u64 pInVal,
    .param .u64 pInIdx,
    .param .u64 pOutTok
) {
    .shared .f32 s_val[256];
    .shared .u32 s_idx[256];
    .reg .u64 %rIV, %rII, %rOT, %off, %ptr;
    .reg .u32 %ltid, %stride, %i, %s, %sptr, %best_i, %other_i;
    .reg .f32 %best_v, %other_v;
    .reg .pred %p0, %p1;

    ld.param.u64 %rIV, [pInVal];
    ld.param.u64 %rII, [pInIdx];
    ld.param.u64 %rOT, [pOutTok];

    mov.u32 %ltid, %tid.x;
    cvt.u64.u32 %off, %ltid; shl.b64 %off, %off, 2;
    add.u64 %ptr, %rIV, %off; ld.global.nc.f32 %best_v, [%ptr];
    add.u64 %ptr, %rII, %off; ld.global.nc.u32 %best_i, [%ptr];
    shl.b32 %s, %ltid, 2;
    mov.u32 %sptr, s_val; add.u32 %sptr, %sptr, %s; st.shared.f32 [%sptr], %best_v;
    mov.u32 %sptr, s_idx; add.u32 %sptr, %sptr, %s; st.shared.u32 [%sptr], %best_i;
    bar.sync 0;

    mov.u32 %stride, 128;
RED:
    setp.lt.u32 %p0, %ltid, %stride;
    @!%p0 bra RED_NEXT;
    add.u32 %i, %ltid, %stride;
    shl.b32 %s, %i, 2;
    mov.u32 %sptr, s_val; add.u32 %sptr, %sptr, %s; ld.shared.f32 %other_v, [%sptr];
    mov.u32 %sptr, s_idx; add.u32 %sptr, %sptr, %s; ld.shared.u32 %other_i, [%sptr];
    setp.gt.f32 %p1, %other_v, %best_v;
    @%p1 mov.f32 %best_v, %other_v;
    @%p1 mov.u32 %best_i, %other_i;
    shl.b32 %s, %ltid, 2;
    mov.u32 %sptr, s_val; add.u32 %sptr, %sptr, %s; st.shared.f32 [%sptr], %best_v;
    mov.u32 %sptr, s_idx; add.u32 %sptr, %sptr, %s; st.shared.u32 [%sptr], %best_i;
RED_NEXT:
    bar.sync 0;
    shr.u32 %stride, %stride, 1;
    setp.gt.u32 %p0, %stride, 0;
    @%p0 bra RED;

    setp.ne.u32 %p0, %ltid, 0;
    @%p0 bra DONE;
    st.global.u32 [%rOT], %best_i;
DONE:
    ret;
}
"#;
