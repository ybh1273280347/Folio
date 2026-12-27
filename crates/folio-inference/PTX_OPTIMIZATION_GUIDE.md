# Folio Native PTX 8.0 推理与优化指南

本文总结 `crates/folio-inference` 在 Windows 平台实现零依赖原生 CUDA PTX 8.0 推理引擎（`Qwen3-0.6B` RAG 引擎 `cuda_ptx.rs` + `HunyuanOCR-Q8_0` 多模态引擎 `ocr/hunyuan_ptx.rs`）过程中验证过的架构模式、性能规律与踩坑经验，供后续接入新模型或进一步压榨算子时直接复用。

---

## 1. 核心架构原则：零外部依赖直连 `nvcuda.dll`

1. **驱动直连 + PTX JIT**：运行时动态加载系统 `nvcuda.dll`（`cuInit` / `cuCtxCreate_v2` / `cuModuleLoadDataEx` / `cuLaunchKernel`），不需要安装 CUDA Toolkit、`nvcc`、NVRTC、cuBLAS 或外部 `llama-server` 进程。
2. **前向兼容目标架构**：PTX 头部固定声明 `.version 8.0` 与 `.target sm_80`，NVIDIA 驱动会在 RTX 30（Ampere）/ 40（Ada）/ 50（Blackwell SM 12.0）上自动 JIT 为目标机器码（SASS）。
3. **双单块 Slab 显存池（Single-Slab Allocation）**：
   - 使用 256 字节对齐的 `SlabAllocator` 分别预计算「权重总显存」和「共享激活 + KV Cache 总显存」，整套引擎仅发起 **2 次 `cuMemAlloc_v2`**，取代数百次碎片分配。
   - **实测收益**：HunyuanOCR（1.22 GB 双 GGUF）冷启动由 `llama-server` 的 **23.1 s** 降至 **2.09 s**（11× 加速），且显存占用更低、销毁时零残留泄漏。
   - 仅 CPU 单次使用的大表（如 `v.position_embd.weight` 75 MB）留在主机内存，不占显存。
4. **空闲显存回收**：所有常驻引擎记录 `last_used`，通过统一的 `reap_idle` / `shutdown` 钩子在空闲（默认 300 s）或退出时彻底销毁 CUDA Context，确保 8 GB 显存设备上 RAG 与 OCR 可长期和平共存。

---

## 2. Windows WDDM 最关键的性能规律：优先削减 Kernel 启动次数

> **核心教训**：Windows 桌面运行在 WDDM 驱动模型下，每次 `cuLaunchKernel` 都存在约 **10–15 µs** 的主机提交与队列调度开销。在小 batch / 单 token Decode 阶段，**启动开销往往大于计算本身**。

- **反面实测（`dp4a` 额外量化 Kernel 的教训）**：
  - 尝试在每次 Decode GEMV 前插入轻量的 `hy_quant_x_q8` 将激活量化为 `i8`，再在 GEMV 内用 `dp4a.s32.s32` 替代 FP16 反量化乘加。
  - 虽然单次 GEMV 算术指令减少了近 10 倍，但每层额外引入 4 次 `cuLaunchKernel`（24 层即 +96 次/token），在 WDDM 下反而导致 Decode 从 `747 ms` 退化到 `830 ms`。
- **正面实测（算子融合的直接收益）**：
  - 保留 FP16 激活直算，通过 3 处融合将每层 Decode 启动次数从 13 次压至 8 次：
    1. **融合 `QKV` 投影**：单个 `hy_gemv_qkv_q8_f16` 共享加载一次 `x[1024]` 到 `.shared`，同时写 `Q` 并直接写入目标层 `K_cache[pos]`、`V_cache[pos]`（彻底省掉 `copy_kv` 启动）。
    2. **融合 `Gate + Up + SwiGLU`**：单个 `hy_gemv_gate_up_swiglu_q8_f16` 在同一 Warp 内读一次共享内存 `x`，同步累加 `gate`/`up` 并直接输出 `silu(gate) * up`（省掉 `Up` 与 `swiglu` 两次启动及中间缓冲读写）。
    3. **GPU 两阶段 Argmax**：tied `lm_head`（`120,818 × 1024`）输出 logits 后直接在 GPU 归约出 `u32` token ID，每步只回传 **4 字节**（避免 480 KB logits 的 D2H 拷贝与 CPU 扫描）。
  - **实测结果**：单图 Decode 吞吐跃升至 **223–264 tokens/s**，端到端耗时反超 `llama-server`。

---

## 3. Tensor Core GEMM 与维度对齐技巧

1. **推荐基础瓦片**：
   - `64×128×32` 2-stage `cp.async` + `ldmatrix.sync.aligned.m8n8.x4` + `mma.sync.aligned.m16n8k16` 仅需 `30,720 B` 静态共享内存（高驻留率），共享行步幅设 `80 B`（40 个 `f16`，相对 `64 B` 加 `16 B` padding）彻底消除共享内存 Bank Conflict。
   - **优先 FP32 累加**：使用 `mma.sync.aligned.m16n8k16.row.col.f32.f16.f16.f32`。对于 `64×128` 瓦片（每 Warp `2×4` 个子块），每个线程只需 32 个 `.f32` 累加寄存器，几乎无速度损失，却能完全杜绝 ViT/Projector 大 `K`（`4352`/`4608`）下的 FP16 累加溢出与精度漂移。
2. **非 128 倍数维度的零开销对齐（Padding 技巧）**：
   - 上述 GEMM 要求 `N % 128 == 0` 且 `K % 32 == 0`。遇到类似 ViT FFN `4304` 这种非对齐维度时，**不要在热循环内加逐列边界分支**；在加载权重时补零对齐到下一个 128 倍数（`4304 → 4352`，仅 +1.1% 计算量），并在激活函数（如 `hy_gelu_tanh_bias_f16`）中将 `col >= valid_n` 置零，即可在 100% 数学等价的前提下复用全速无分支 GEMM。
3. **规则卷积转纯 GEMM**：
   - `stride == kernel` 的 PatchEmbed（如 `16×16, s=16`）、2×2 Spatial Merge 卷积（`k=2, s=2`）与 `1×1` 卷积无需手写 Conv2d 核函数：按 GGML 权重内存布局（`[c, ky, kx]`）做一次极轻量的重排（Pack），随后全部走 46+ TFLOPS Tensor Core GEMM。

---

## 4. `Q8_0` 内存布局与带宽受限 GEMV 设计

1. **SoA 拆分存储（Structure of Arrays）**：
   - GGUF 原始 `Q8_0` 为 34 字节 AoS 块（`2B f16 scale + 32B i8`），非 16 字节对齐，不利于向量化访存。
   - 加载到 GPU 时拆分为连续 `qs: i8[N]`（天然 8/16 字节对齐）与 `d: u16[N/32]`，反量化与 GEMV 均可直接用 `ld.global.nc.v2.u32` / `v4.u32` 合并事务读满显存带宽。
2. **Decode GEMV 并行拓扑**：
   - 每 CTA 设 256 线程（8 Warps = 8 输出行），CTA 开头由 256 线程协作把 `x_f16[0..K]` 一次性加载进 `.shared` 共享给 8 个 Warp（减少 8× 激活读流量）。
   - 每个 Warp 内按 **4 线程/块**（每线程处理 8 个 `i8`，每步覆盖 8 个 `Q8_0` 块 = 256 维）保证全局读取 100% 合并，最后 5 步 `shfl.sync.bfly.b32` 归约输出。

---

## 5. Attention 核函数策略

- **ViT 双向 Attention / Prefill Causal Attention**：采用在线 Softmax（FlashAttention 递推 `m`, `l`, `o`），绝不落地 `N×N` 注意力矩阵。对于多头大序列（如 ViT `N = 1000..4000`），用 8 Warps/CTA 协作将 32 行 K/V 按 16 字节对齐加载进 `.shared`（行步幅按 16 字节对齐，如 `72 f16 → 80 f16 = 160 B`），实现 8× K/V 共享复用。
- **Decode 单 Token GQA Attention**：每 Q Head 分配 1 CTA（8 Warps），8 个 Warp 按步长 8 分片扫描 `0..seq_len`，各 Warp 将局部 `(m, l, o)` 写入共享内存，由 Warp 0 合并为全局精确在线 Softmax 结果。
- **RoPE 精度保障**：不在 PTX 内对大位置索引直接调用 `sin.approx.f32`/`cos.approx.f32`，改为初始化时在 CPU 用 `f64::sin`/`f64::cos` 预计算 `[MAX_SEQ, head_dim/2]` 的 FP32 表放入显存（仅 ~1–2 MB），核函数内直接查表，零三角函数误差。

---

## 6. PTX 8.0 `ptxas` 易踩语法坑速查

手写 PTX 字符串最容易触发 `cuModuleLoadDataEx` 错误码 `218` 的 4 类语法限制：

1. **特殊寄存器不能直接做算术操作数**：`%tid.x`、`%ctaid.x` 等必须先 `mov.u32 %ltid, %tid.x;` 再用于 `mad.lo` / `shr` / `and` / `shl`。
2. **禁止局部寄存器名遮蔽特殊寄存器**：不要声明 `.reg .u32 %tid;`，否则后续 `%tid.x` 会被 `ptxas` 误解析为非法视频选择器 `.x`；统一使用 `%ltid` / `%tok_id`。
3. **内存寻址不支持 `[%reg + %reg]` 与 `[sym + %reg]`**：全局与共享内存地址只允许 `[%reg]` 或 `[%reg + imm]`；变量偏移必须先 `add.u64 %ptr, %base, %off;`（共享内存先 `mov.u32 %sptr, sym; add.u32 %sptr, %sptr, %soff;`）。
4. **十六进制浮点字面量必须满 8 位**：`0f` 后必须紧跟 8 个十六进制字符，例如 `-inf` 是 **`0fff800000`**（不可误写成 7 位的 `0ff800000`）。

---

## 7. 接入新模型前的数值对齐检查清单

写 PTX 前务必先对照 `llama.cpp` 源码与 GGUF 元数据逐项核实以下 6 项，避免静默输出乱码：

1. **RoPE 与 QK-Norm 顺序**：不同家族顺序相反——Qwen3 是 **QK-Norm → RoPE**，而 HunyuanVL 是 **RoPE → QK-Norm**。
2. **NTK / YaRN RoPE 缩放**：核查是否存在 `rope.scaling.alpha`（例如 HunyuanVL 实际 `base = rope_theta * alpha^(d / (d - 2))`）以及多维 M-RoPE/XD-RoPE 的 `dimension_sections` 与坐标轴映射。
3. **图像预处理一致性**：确认缩放算法（Lanczos-3 vs Bicubic）、像素对齐因子（`patch_size * spatial_merge_size`）、`min_pixels`/`max_pixels`、mean/std 及 2D `position_embd` 插值公式（如 HunyuanVL 的 `sf = (target + 0.1) / n_grid`）。
4. **Prompt Token 模板与特殊边界 Token**：用 `llama-tokenize` 与 `llama-server` 实测 `prompt_n` 逐 token 核对前缀、图像 token 数量、后缀和停止 token 集合。
5. **权重共享与量化混合**：检查 `output.weight` 是否与 `token_embd.weight` 共享，以及所有层的实际 GGML 数据类型（如 `v.blk.*.ffn_down.weight` 因维度非 32 倍数可能为 `F16` 而非 `Q8_0`）。
6. **端到端基线回归**：新引擎落盘后，用同一组样例在 `temperature = 0` 下与 `llama-server` 对比输出，目标达到与参考实现**逐字对齐**且同步检查加载/推理/释放前后的 `nvidia-smi` 显存差值。
