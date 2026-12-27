//! Native Windows CUDA Driver API (`nvcuda.dll`) PTX 8.0 inference engine for HunyuanOCR (`Q8_0`).
//!
//! Zero external CUDA Toolkit, NVRTC, cuBLAS, or `llama-server` dependencies. Loads
//! `HunyuanOCR-Q8_0.gguf` and `mmproj-HunyuanOCR-Q8_0.gguf` into two single-slab VRAM allocations
//! (weights + shared activation/KV workspace) and automatically releases VRAM after idle timeout.

use super::{
    BgraView,
    hunyuan_preproc::{
        Gpt2ByteDecoder, MAX_VIS_PATCHES, PREFIX_TOKENS, STOP_TOKENS, SUFFIX_TOKENS, VIS_HIDDEN, VIS_POS_GRID,
        interpolate_pos_embd, preprocess_patches,
    },
    hunyuan_ptx::build_hunyuan_ptx,
};
use crate::cuda_ptx::f32_to_f16_bits;
use std::{
    collections::HashMap,
    ffi::{CStr, CString, c_char, c_int, c_uint, c_void},
    fs::File,
    io::{BufReader, Read, Seek},
    os::windows::fs::FileExt,
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Duration, Instant},
};

const VIS_LAYERS: usize = 27;
const VIS_FFN_RAW: usize = 4304;
const VIS_FFN_PAD: usize = 4352; // 34 * 128 for Tensor Core GEMM N/K alignment
const PROJ_CONV1_OUT: usize = 2304;
const PROJ_CONV2_OUT: usize = 4608;
const VIS_EPS: f32 = 1e-5;

const DEC_LAYERS: usize = 24;
const DEC_HIDDEN: usize = 1024;
const DEC_Q_DIM: usize = 2048;
const DEC_KV_DIM: usize = 1024;
const DEC_FFN: usize = 3584;
const DEC_VOCAB: usize = 120_818;
const DEC_HEAD_DIM: usize = 128;
const DEC_EPS: f32 = 1e-5;
const DEC_ROPE_BASE_RAW: f64 = 10_000.0;
const DEC_ROPE_ALPHA: f64 = 1_000.0;

const MAX_MERGED_TOKS: usize = 1664; // (ow+1)*oh + 2
const MAX_SEQ_LEN: usize = 2560;
const MAX_GEN_TOKENS: usize = 1024;
const DEFAULT_IDLE_SECS: u64 = 300;
const Q8_0_BLOCK_BYTES: usize = 34;

const CU_DEVICE_ATTR_CC_MAJOR: c_int = 75;
const CU_JIT_ERROR_LOG_BUFFER: c_int = 5;
const CU_JIT_ERROR_LOG_BUFFER_SIZE_BYTES: c_int = 6;

type CuResult = c_int;
type CuDevice = c_int;
type CuContext = *mut c_void;
type CuModule = *mut c_void;
type CuFunction = *mut c_void;
type CuDevicePtr = u64;

#[link(name = "kernel32")]
unsafe extern "system" {
    fn LoadLibraryW(lp_lib_file_name: *const u16) -> *mut c_void;
    fn GetProcAddress(h_module: *mut c_void, lp_proc_name: *const c_char) -> *mut c_void;
    fn FreeLibrary(h_module: *mut c_void) -> c_int;
}

struct CudaApi {
    lib: *mut c_void,
    ctx: CuContext,
    cu_init: unsafe extern "system" fn(c_uint) -> CuResult,
    cu_device_get: unsafe extern "system" fn(*mut CuDevice, c_int) -> CuResult,
    cu_device_get_attribute: unsafe extern "system" fn(*mut c_int, c_int, CuDevice) -> CuResult,
    cu_ctx_create: unsafe extern "system" fn(*mut CuContext, c_uint, CuDevice) -> CuResult,
    cu_ctx_destroy: unsafe extern "system" fn(CuContext) -> CuResult,
    cu_ctx_set_current: unsafe extern "system" fn(CuContext) -> CuResult,
    cu_ctx_synchronize: unsafe extern "system" fn() -> CuResult,
    cu_module_load_data_ex: unsafe extern "system" fn(
        *mut CuModule,
        *const c_void,
        c_uint,
        *const c_int,
        *const *mut c_void,
    ) -> CuResult,
    cu_module_get_function:
        unsafe extern "system" fn(*mut CuFunction, CuModule, *const c_char) -> CuResult,
    cu_mem_alloc: unsafe extern "system" fn(*mut CuDevicePtr, usize) -> CuResult,
    cu_mem_free: unsafe extern "system" fn(CuDevicePtr) -> CuResult,
    cu_memcpy_htod: unsafe extern "system" fn(CuDevicePtr, *const c_void, usize) -> CuResult,
    cu_memcpy_dtoh: unsafe extern "system" fn(*mut c_void, CuDevicePtr, usize) -> CuResult,
    cu_memcpy_dtod: unsafe extern "system" fn(CuDevicePtr, CuDevicePtr, usize) -> CuResult,
    cu_launch_kernel: unsafe extern "system" fn(
        CuFunction,
        c_uint,
        c_uint,
        c_uint,
        c_uint,
        c_uint,
        c_uint,
        c_uint,
        *mut c_void,
        *mut *mut c_void,
        *mut *mut c_void,
    ) -> CuResult,
}

unsafe impl Send for CudaApi {}

impl Drop for CudaApi {
    fn drop(&mut self) {
        unsafe {
            // Also release partial allocations when engine construction fails.
            if !self.ctx.is_null() {
                (self.cu_ctx_destroy)(self.ctx);
            }
            FreeLibrary(self.lib);
        }
    }
}

impl CudaApi {
    fn load() -> Result<Self, String> {
        let wide: Vec<u16> = "nvcuda.dll\0".encode_utf16().collect();
        let lib = unsafe { LoadLibraryW(wide.as_ptr()) };
        if lib.is_null() {
            return Err("nvcuda.dll not found".to_owned());
        }
        macro_rules! sym {
            ($name:literal) => {{
                let cname = concat!($name, "\0");
                let ptr = unsafe { GetProcAddress(lib, cname.as_ptr() as *const c_char) };
                if ptr.is_null() {
                    unsafe { FreeLibrary(lib) };
                    return Err(format!("missing CUDA symbol {}", $name));
                }
                unsafe { std::mem::transmute(ptr) }
            }};
        }
        Ok(Self {
            lib,
            ctx: std::ptr::null_mut(),
            cu_init: sym!("cuInit"),
            cu_device_get: sym!("cuDeviceGet"),
            cu_device_get_attribute: sym!("cuDeviceGetAttribute"),
            cu_ctx_create: sym!("cuCtxCreate_v2"),
            cu_ctx_destroy: sym!("cuCtxDestroy_v2"),
            cu_ctx_set_current: sym!("cuCtxSetCurrent"),
            cu_ctx_synchronize: sym!("cuCtxSynchronize"),
            cu_module_load_data_ex: sym!("cuModuleLoadDataEx"),
            cu_module_get_function: sym!("cuModuleGetFunction"),
            cu_mem_alloc: sym!("cuMemAlloc_v2"),
            cu_mem_free: sym!("cuMemFree_v2"),
            cu_memcpy_htod: sym!("cuMemcpyHtoD_v2"),
            cu_memcpy_dtoh: sym!("cuMemcpyDtoH_v2"),
            cu_memcpy_dtod: sym!("cuMemcpyDtoD_v2"),
            cu_launch_kernel: sym!("cuLaunchKernel"),
        })
    }

    #[inline]
    fn check(res: CuResult, op: &str) -> Result<(), String> {
        if res == 0 {
            Ok(())
        } else {
            Err(format!("CUDA error {res} at {op}"))
        }
    }

    fn alloc(&self, bytes: usize) -> Result<CuDevicePtr, String> {
        let mut ptr: CuDevicePtr = 0;
        Self::check(unsafe { (self.cu_mem_alloc)(&mut ptr, bytes) }, "cuMemAlloc")?;
        Ok(ptr)
    }

    fn free(&self, ptr: CuDevicePtr) {
        if ptr != 0 {
            unsafe {
                let _ = (self.cu_mem_free)(ptr);
            }
        }
    }

    fn h2d<T>(&self, dst: CuDevicePtr, src: &[T]) -> Result<(), String> {
        let bytes = std::mem::size_of_val(src);
        Self::check(
            unsafe { (self.cu_memcpy_htod)(dst, src.as_ptr() as *const c_void, bytes) },
            "cuMemcpyHtoD",
        )
    }

    fn d2h<T>(&self, dst: &mut [T], src: CuDevicePtr) -> Result<(), String> {
        let bytes = std::mem::size_of_val(dst);
        Self::check(
            unsafe { (self.cu_memcpy_dtoh)(dst.as_mut_ptr() as *mut c_void, src, bytes) },
            "cuMemcpyDtoH",
        )
    }

    fn d2d(&self, dst: CuDevicePtr, src: CuDevicePtr, bytes: usize) -> Result<(), String> {
        Self::check(
            unsafe { (self.cu_memcpy_dtod)(dst, src, bytes) },
            "cuMemcpyDtoD",
        )
    }

    fn sync(&self) -> Result<(), String> {
        Self::check(unsafe { (self.cu_ctx_synchronize)() }, "cuCtxSynchronize")
    }

    #[allow(clippy::too_many_arguments)]
    fn launch(
        &self,
        func: CuFunction,
        grid: (u32, u32, u32),
        block: (u32, u32, u32),
        params: &mut [*mut c_void],
    ) -> Result<(), String> {
        Self::check(
            unsafe {
                (self.cu_launch_kernel)(
                    func,
                    grid.0,
                    grid.1,
                    grid.2,
                    block.0,
                    block.1,
                    block.2,
                    0,
                    std::ptr::null_mut(),
                    params.as_mut_ptr(),
                    std::ptr::null_mut(),
                )
            },
            "cuLaunchKernel",
        )
    }
}

struct SlabAllocator {
    cursor: usize,
}

impl SlabAllocator {
    fn new() -> Self {
        Self { cursor: 0 }
    }
    fn reserve(&mut self, bytes: usize) -> usize {
        let aligned = (self.cursor + 255) & !255;
        self.cursor = aligned + bytes;
        aligned
    }
    fn total_bytes(&self) -> usize {
        self.cursor
    }
}

#[derive(Clone, Copy)]
struct Q8Mat {
    qs: CuDevicePtr,
    d: CuDevicePtr,
    n_elems: u32,
}

struct VisLayer {
    ln1_w: CuDevicePtr,
    ln1_b: CuDevicePtr,
    ln2_w: CuDevicePtr,
    ln2_b: CuDevicePtr,
    q_w: Q8Mat,
    q_b: CuDevicePtr,
    k_w: Q8Mat,
    k_b: CuDevicePtr,
    v_w: Q8Mat,
    v_b: CuDevicePtr,
    o_w: Q8Mat,
    o_b: CuDevicePtr,
    up_w: Q8Mat,      // padded [4352, 1152]
    up_b: CuDevicePtr, // padded [4352]
    down_w_f16: CuDevicePtr, // padded [1152, 4352] f16
    down_b: CuDevicePtr,
}

struct DecLayer {
    attn_norm: CuDevicePtr,
    q_norm: CuDevicePtr,
    k_norm: CuDevicePtr,
    ffn_norm: CuDevicePtr,
    q_w: Q8Mat,
    k_w: Q8Mat,
    v_w: Q8Mat,
    o_w: Q8Mat,
    gate_w: Q8Mat,
    up_w: Q8Mat,
    down_w: Q8Mat,
}

struct Kernels {
    dequant_q8: CuFunction,
    gemm: CuFunction,
    gemm_res: CuFunction,
    add_bias: CuFunction,
    add_bias_res: CuFunction,
    add_bias_pos: CuFunction,
    gelu_bias: CuFunction,
    layernorm: CuFunction,
    rmsnorm: CuFunction,
    vit_attn: CuFunction,
    spatial_merge: CuFunction,
    append_newline: CuFunction,
    wrap_img: CuFunction,
    xdrope_qk_norm: CuFunction,
    copy_kv: CuFunction,
    causal_prefill: CuFunction,
    decode_attn: CuFunction,
    swiglu: CuFunction,
    embed_lookup: CuFunction,
    gemv_qkv: CuFunction,
    gemv_gate_up_swiglu: CuFunction,
    gemv_f16_res: CuFunction,
    gemv_f32: CuFunction,
    argmax1: CuFunction,
    argmax2: CuFunction,
}

struct Workspace {
    d_slab: CuDevicePtr,
    d_w_f16: CuDevicePtr,
    d_vis_a: CuDevicePtr,
    d_vis_b: CuDevicePtr,
    d_vis_q: CuDevicePtr,
    d_vis_k: CuDevicePtr,
    d_vis_v: CuDevicePtr,
    d_vis_big: CuDevicePtr,
    d_vis_big2: CuDevicePtr,
    d_pos_f32: CuDevicePtr,
    d_cos: CuDevicePtr,
    d_sin: CuDevicePtr,
    d_pos4: CuDevicePtr,
    d_tok_ids: CuDevicePtr,
    d_logits: CuDevicePtr,
    d_argmax_val: CuDevicePtr,
    d_argmax_idx: CuDevicePtr,
    d_argmax_tok: CuDevicePtr,
    d_kv_k: Vec<CuDevicePtr>,
    d_kv_v: Vec<CuDevicePtr>,
}

struct HunyuanEngine {
    api: CudaApi,
    _module: CuModule,
    k: Kernels,
    ws: Workspace,
    d_weights: CuDevicePtr,
    // Vision + Projector
    patch_w_f16: CuDevicePtr,
    patch_b: CuDevicePtr,
    vis_pos_cpu: Vec<f32>,
    vis_layers: Vec<VisLayer>,
    mm_pre_norm: CuDevicePtr,
    mm_0_w_f16: CuDevicePtr,
    mm_0_b: CuDevicePtr,
    mm_2_w_f16: CuDevicePtr,
    mm_2_b: CuDevicePtr,
    v_image_newline: CuDevicePtr,
    mm_fc_w: Q8Mat,
    mm_fc_b: CuDevicePtr,
    mm_img_begin: CuDevicePtr,
    mm_img_end: CuDevicePtr,
    mm_post_norm: CuDevicePtr,
    // Decoder
    token_embd: Q8Mat,
    output_norm: CuDevicePtr,
    dec_layers: Vec<DecLayer>,
    decoder: Gpt2ByteDecoder,
    // Lifecycle
    model_dir: PathBuf,
    last_used: Instant,
}

unsafe impl Send for HunyuanEngine {}

impl Drop for HunyuanEngine {
    fn drop(&mut self) {
        unsafe {
            let _ = (self.api.cu_ctx_set_current)(self.api.ctx);
        }
        self.api.free(self.d_weights);
        self.api.free(self.ws.d_slab);
    }
}

// --- Minimal GGUF Reader ---

struct GgufTensor {
    dims: Vec<u64>,
    ggml_type: u32,
    rel_offset: u64,
}

struct GgufFile {
    file: File,
    data_offset: u64,
    tensors: HashMap<String, GgufTensor>,
    tokens: Vec<String>,
}

fn read_u32<R: Read>(r: &mut R) -> Result<u32, String> {
    let mut b = [0u8; 4];
    r.read_exact(&mut b).map_err(|e| e.to_string())?;
    Ok(u32::from_le_bytes(b))
}

fn read_u64<R: Read>(r: &mut R) -> Result<u64, String> {
    let mut b = [0u8; 8];
    r.read_exact(&mut b).map_err(|e| e.to_string())?;
    Ok(u64::from_le_bytes(b))
}

fn read_str<R: Read>(r: &mut R) -> Result<String, String> {
    let len = read_u64(r)? as usize;
    if len > 16 * 1024 * 1024 {
        return Err("GGUF string too large".to_owned());
    }
    let mut buf = vec![0u8; len];
    r.read_exact(&mut buf).map_err(|e| e.to_string())?;
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

fn skip_val<R: Read + Seek>(r: &mut R, vtype: u32) -> Result<(), String> {
    let (et, count) = if vtype == 9 {
        (read_u32(r)?, read_u64(r)?)
    } else {
        (vtype, 1)
    };
    let sz = match et {
        0 | 1 | 7 => 1u64,
        2 | 3 => 2,
        4 | 5 | 6 => 4,
        10 | 11 | 12 => 8,
        8 => {
            for _ in 0..count {
                let len = i64::try_from(read_u64(r)?).map_err(|e| e.to_string())?;
                r.seek_relative(len).map_err(|e| e.to_string())?;
            }
            return Ok(());
        }
        other => return Err(format!("unknown GGUF type {other}")),
    };
    let bytes = i64::try_from(sz * count).map_err(|e| e.to_string())?;
    r.seek_relative(bytes).map_err(|e| e.to_string())
}

fn open_gguf(path: &Path, load_tokens: bool) -> Result<GgufFile, String> {
    let file = File::open(path).map_err(|e| format!("打开 {} 失败: {e}", path.display()))?;
    let mut r = BufReader::with_capacity(128 * 1024, &file);
    let mut magic = [0u8; 4];
    r.read_exact(&mut magic).map_err(|e| e.to_string())?;
    if &magic != b"GGUF" {
        return Err(format!("{} 不是有效 GGUF", path.display()));
    }
    let ver = read_u32(&mut r)?;
    if !matches!(ver, 2 | 3) {
        return Err(format!("不支持 GGUF v{ver}"));
    }
    let n_tensors = read_u64(&mut r)?;
    let n_kv = read_u64(&mut r)?;

    let mut alignment = 32u64;
    let mut tokens = Vec::new();
    for _ in 0..n_kv {
        let key = read_str(&mut r)?;
        let vtype = read_u32(&mut r)?;
        if key == "general.alignment" && vtype == 4 {
            alignment = read_u32(&mut r)? as u64;
            if alignment == 0 {
                return Err("GGUF alignment 不能为零".to_owned());
            }
        } else if load_tokens && key == "tokenizer.ggml.tokens" && vtype == 9 {
            let et = read_u32(&mut r)?;
            let count = read_u64(&mut r)? as usize;
            if et != 8 {
                return Err("tokenizer.ggml.tokens 不是字符串数组".to_owned());
            }
            if count != DEC_VOCAB {
                return Err(format!("词表大小不匹配: {count}"));
            }
            tokens.reserve(count);
            for _ in 0..count {
                tokens.push(read_str(&mut r)?);
            }
        } else {
            skip_val(&mut r, vtype)?;
        }
    }

    let mut tensors = HashMap::with_capacity(n_tensors as usize);
    for _ in 0..n_tensors {
        let name = read_str(&mut r)?;
        let nd = read_u32(&mut r)? as usize;
        let mut dims = Vec::with_capacity(nd);
        for _ in 0..nd {
            dims.push(read_u64(&mut r)?);
        }
        let ggml_type = read_u32(&mut r)?;
        let rel_offset = read_u64(&mut r)?;
        tensors.insert(
            name,
            GgufTensor {
                dims,
                ggml_type,
                rel_offset,
            },
        );
    }

    let pos = r.stream_position().map_err(|e| e.to_string())?;
    let data_offset = pos.div_ceil(alignment) * alignment;
    Ok(GgufFile {
        file,
        data_offset,
        tensors,
        tokens,
    })
}

fn read_exact_at(file: &File, mut offset: u64, mut buf: &mut [u8]) -> Result<(), String> {
    while !buf.is_empty() {
        let n = file.seek_read(buf, offset).map_err(|e| e.to_string())?;
        if n == 0 {
            return Err("GGUF 文件意外结束".to_owned());
        }
        offset += n as u64;
        buf = &mut buf[n..];
    }
    Ok(())
}

impl GgufFile {
    fn expect(&self, name: &str, expected_type: u32, expected_elems: usize) -> Result<&GgufTensor, String> {
        let t = self
            .tensors
            .get(name)
            .ok_or_else(|| format!("缺少张量 {name}"))?;
        let ne: usize = t.dims.iter().map(|&d| d as usize).product();
        if t.ggml_type != expected_type || ne != expected_elems {
            return Err(format!(
                "张量 {name} 不匹配: type={} elems={ne}, 期望 type={expected_type} elems={expected_elems}",
                t.ggml_type
            ));
        }
        Ok(t)
    }

    fn read_f32(&self, name: &str, expected_elems: usize) -> Result<Vec<f32>, String> {
        let t = self.expect(name, 0, expected_elems)?;
        let mut raw = vec![0u8; expected_elems * 4];
        read_exact_at(&self.file, self.data_offset + t.rel_offset, &mut raw)?;
        Ok(raw
            .chunks_exact(4)
            .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
            .collect())
    }

    fn read_f16(&self, name: &str, expected_elems: usize) -> Result<Vec<u16>, String> {
        let t = self.expect(name, 1, expected_elems)?;
        let mut raw = vec![0u8; expected_elems * 2];
        read_exact_at(&self.file, self.data_offset + t.rel_offset, &mut raw)?;
        Ok(raw
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect())
    }

    fn read_q8_soa(&self, name: &str, expected_elems: usize) -> Result<(Vec<u8>, Vec<u16>), String> {
        let t = self.expect(name, 8, expected_elems)?;
        let n_blocks = expected_elems / 32;
        let mut raw = vec![0u8; n_blocks * Q8_0_BLOCK_BYTES];
        read_exact_at(&self.file, self.data_offset + t.rel_offset, &mut raw)?;
        let mut qs = vec![0u8; expected_elems];
        let mut d = vec![0u16; n_blocks];
        for (bi, blk) in raw.chunks_exact(Q8_0_BLOCK_BYTES).enumerate() {
            d[bi] = u16::from_le_bytes([blk[0], blk[1]]);
            qs[bi * 32..(bi + 1) * 32].copy_from_slice(&blk[2..34]);
        }
        Ok((qs, d))
    }
}

impl HunyuanEngine {
    fn load(model_dir: &Path) -> Result<Self, String> {
        let text_path = model_dir.join("HunyuanOCR-Q8_0.gguf");
        let mmproj_path = model_dir.join("mmproj-HunyuanOCR-Q8_0.gguf");
        let text_gguf = open_gguf(&text_path, true)?;
        let vis_gguf = open_gguf(&mmproj_path, false)?;
        if text_gguf.tokens.len() != DEC_VOCAB {
            return Err(format!("词表大小不匹配: {}", text_gguf.tokens.len()));
        }

        let mut api = CudaApi::load()?;
        CudaApi::check(unsafe { (api.cu_init)(0) }, "cuInit")?;
        let mut dev: CuDevice = 0;
        CudaApi::check(unsafe { (api.cu_device_get)(&mut dev, 0) }, "cuDeviceGet")?;
        let mut cc_major: c_int = 0;
        CudaApi::check(
            unsafe { (api.cu_device_get_attribute)(&mut cc_major, CU_DEVICE_ATTR_CC_MAJOR, dev) },
            "cuDeviceGetAttribute",
        )?;
        if cc_major < 8 {
            return Err(format!("需要 NVIDIA SM >= 8.0 GPU，当前 SM {cc_major}.x"));
        }
        let mut ctx: CuContext = std::ptr::null_mut();
        CudaApi::check(unsafe { (api.cu_ctx_create)(&mut ctx, 0, dev) }, "cuCtxCreate")?;
        api.ctx = ctx;

        let ptx_src = CString::new(build_hunyuan_ptx()).map_err(|e| e.to_string())?;
        let mut err_buf = vec![0u8; 16 * 1024];
        let mut opts = [CU_JIT_ERROR_LOG_BUFFER, CU_JIT_ERROR_LOG_BUFFER_SIZE_BYTES];
        let mut opt_vals = [
            err_buf.as_mut_ptr() as *mut c_void,
            err_buf.len() as *mut c_void,
        ];
        let mut module: CuModule = std::ptr::null_mut();
        let res = unsafe {
            (api.cu_module_load_data_ex)(
                &mut module,
                ptx_src.as_ptr() as *const c_void,
                opts.len() as c_uint,
                opts.as_mut_ptr(),
                opt_vals.as_mut_ptr(),
            )
        };
        if res != 0 {
            let log = CStr::from_bytes_until_nul(&err_buf)
                .map(|c| c.to_string_lossy().into_owned())
                .unwrap_or_default();
            return Err(format!("HunyuanOCR PTX JIT 失败 ({res}): {log}"));
        }

        let get_fn = |name: &str| -> Result<CuFunction, String> {
            let c = CString::new(name).unwrap();
            let mut f: CuFunction = std::ptr::null_mut();
            CudaApi::check(
                unsafe { (api.cu_module_get_function)(&mut f, module, c.as_ptr()) },
                name,
            )?;
            Ok(f)
        };
        let k = Kernels {
            dequant_q8: get_fn("hy_dequant_soa_q8_f16")?,
            gemm: get_fn("hy_gemm_f16_64x128")?,
            gemm_res: get_fn("hy_gemm_f16_64x128_res")?,
            add_bias: get_fn("hy_add_bias_f16")?,
            add_bias_res: get_fn("hy_add_bias_res_f16")?,
            add_bias_pos: get_fn("hy_add_bias_pos_f16")?,
            gelu_bias: get_fn("hy_gelu_tanh_bias_f16")?,
            layernorm: get_fn("hy_layernorm_f16")?,
            rmsnorm: get_fn("hy_rmsnorm_f16")?,
            vit_attn: get_fn("hy_vit_attn_f16")?,
            spatial_merge: get_fn("hy_spatial_merge_2x2_f16")?,
            append_newline: get_fn("hy_append_newline_f16")?,
            wrap_img: get_fn("hy_wrap_img_tokens_f16")?,
            xdrope_qk_norm: get_fn("hy_xdrope_qk_norm_f16")?,
            copy_kv: get_fn("hy_copy_kv_f16")?,
            causal_prefill: get_fn("hy_causal_gqa_prefill_f16")?,
            decode_attn: get_fn("hy_gqa_decode_attn_f16")?,
            swiglu: get_fn("hy_swiglu_f16")?,
            embed_lookup: get_fn("hy_embed_lookup_q8_f16")?,
            gemv_qkv: get_fn("hy_gemv_qkv_q8_f16")?,
            gemv_gate_up_swiglu: get_fn("hy_gemv_gate_up_swiglu_q8_f16")?,
            gemv_f16_res: get_fn("hy_gemv_q8_f16_res")?,
            gemv_f32: get_fn("hy_gemv_q8_f32")?,
            argmax1: get_fn("hy_argmax_stage1")?,
            argmax2: get_fn("hy_argmax_stage2")?,
        };

        // 1. Reserve single weights slab
        let mut wslab = SlabAllocator::new();
        let o_patch_w = wslab.reserve(VIS_HIDDEN * 768 * 2);
        let o_patch_b = wslab.reserve(VIS_HIDDEN * 4);
        let mut vis_offs = Vec::with_capacity(VIS_LAYERS);
        for _ in 0..VIS_LAYERS {
            let reserve_q8 = |s: &mut SlabAllocator, ne: usize| -> (usize, usize) {
                (s.reserve(ne), s.reserve((ne / 32) * 2))
            };
            let ln1_w = wslab.reserve(VIS_HIDDEN * 4);
            let ln1_b = wslab.reserve(VIS_HIDDEN * 4);
            let ln2_w = wslab.reserve(VIS_HIDDEN * 4);
            let ln2_b = wslab.reserve(VIS_HIDDEN * 4);
            let q = reserve_q8(&mut wslab, VIS_HIDDEN * VIS_HIDDEN);
            let qb = wslab.reserve(VIS_HIDDEN * 4);
            let kv_k = reserve_q8(&mut wslab, VIS_HIDDEN * VIS_HIDDEN);
            let kb = wslab.reserve(VIS_HIDDEN * 4);
            let v = reserve_q8(&mut wslab, VIS_HIDDEN * VIS_HIDDEN);
            let vb = wslab.reserve(VIS_HIDDEN * 4);
            let o = reserve_q8(&mut wslab, VIS_HIDDEN * VIS_HIDDEN);
            let ob = wslab.reserve(VIS_HIDDEN * 4);
            let up = reserve_q8(&mut wslab, VIS_FFN_PAD * VIS_HIDDEN);
            let upb = wslab.reserve(VIS_FFN_PAD * 4);
            let down_w = wslab.reserve(VIS_HIDDEN * VIS_FFN_PAD * 2);
            let downb = wslab.reserve(VIS_HIDDEN * 4);
            vis_offs.push((
                ln1_w, ln1_b, ln2_w, ln2_b, q, qb, kv_k, kb, v, vb, o, ob, up, upb, down_w, downb,
            ));
        }
        let o_mm_pre_norm = wslab.reserve(VIS_HIDDEN * 4);
        let o_mm_0_w = wslab.reserve(PROJ_CONV1_OUT * PROJ_CONV2_OUT * 2);
        let o_mm_0_b = wslab.reserve(PROJ_CONV1_OUT * 4);
        let o_mm_2_w = wslab.reserve(PROJ_CONV2_OUT * PROJ_CONV1_OUT * 2);
        let o_mm_2_b = wslab.reserve(PROJ_CONV2_OUT * 4);
        let o_v_nl = wslab.reserve(PROJ_CONV2_OUT * 4);
        let o_mm_fc_qs = wslab.reserve(DEC_HIDDEN * PROJ_CONV2_OUT);
        let o_mm_fc_d = wslab.reserve((DEC_HIDDEN * PROJ_CONV2_OUT / 32) * 2);
        let o_mm_fc_b = wslab.reserve(DEC_HIDDEN * 4);
        let o_mm_beg = wslab.reserve(DEC_HIDDEN * 4);
        let o_mm_end = wslab.reserve(DEC_HIDDEN * 4);
        let o_mm_post_norm = wslab.reserve(DEC_HIDDEN * 4);

        let o_emb_qs = wslab.reserve(DEC_VOCAB * DEC_HIDDEN);
        let o_emb_d = wslab.reserve((DEC_VOCAB * DEC_HIDDEN / 32) * 2);
        let o_out_norm = wslab.reserve(DEC_HIDDEN * 4);
        let mut dec_offs = Vec::with_capacity(DEC_LAYERS);
        for _ in 0..DEC_LAYERS {
            let reserve_q8 = |s: &mut SlabAllocator, ne: usize| -> (usize, usize) {
                (s.reserve(ne), s.reserve((ne / 32) * 2))
            };
            let an = wslab.reserve(DEC_HIDDEN * 4);
            let qn = wslab.reserve(DEC_HEAD_DIM * 4);
            let kn = wslab.reserve(DEC_HEAD_DIM * 4);
            let fn_ = wslab.reserve(DEC_HIDDEN * 4);
            let q = reserve_q8(&mut wslab, DEC_Q_DIM * DEC_HIDDEN);
            let kv_k = reserve_q8(&mut wslab, DEC_KV_DIM * DEC_HIDDEN);
            let v = reserve_q8(&mut wslab, DEC_KV_DIM * DEC_HIDDEN);
            let o = reserve_q8(&mut wslab, DEC_HIDDEN * DEC_Q_DIM);
            let gate = reserve_q8(&mut wslab, DEC_FFN * DEC_HIDDEN);
            let up = reserve_q8(&mut wslab, DEC_FFN * DEC_HIDDEN);
            let down = reserve_q8(&mut wslab, DEC_HIDDEN * DEC_FFN);
            dec_offs.push((an, qn, kn, fn_, q, kv_k, v, o, gate, up, down));
        }

        let d_weights = api.alloc(wslab.total_bytes())?;

        // Upload Vision + Projector weights
        let upload_f32_as_f16 = |gguf: &GgufFile, name: &str, ne: usize, dst: CuDevicePtr| -> Result<(), String> {
            let f = gguf.read_f32(name, ne)?;
            let h: Vec<u16> = f.into_iter().map(f32_to_f16_bits).collect();
            api.h2d(dst, &h)
        };
        let upload_f32 = |gguf: &GgufFile, name: &str, ne: usize, dst: CuDevicePtr| -> Result<(), String> {
            let f = gguf.read_f32(name, ne)?;
            api.h2d(dst, &f)
        };
        let upload_q8 = |gguf: &GgufFile, name: &str, ne: usize, o_qs: usize, o_d: usize| -> Result<Q8Mat, String> {
            let (qs, d) = gguf.read_q8_soa(name, ne)?;
            let p_qs = d_weights + o_qs as u64;
            let p_d = d_weights + o_d as u64;
            api.h2d(p_qs, &qs)?;
            api.h2d(p_d, &d)?;
            Ok(Q8Mat {
                qs: p_qs,
                d: p_d,
                n_elems: ne as u32,
            })
        };

        let patch_w_f16 = d_weights + o_patch_w as u64;
        let patch_b = d_weights + o_patch_b as u64;
        upload_f32_as_f16(&vis_gguf, "v.patch_embd.weight", VIS_HIDDEN * 768, patch_w_f16)?;
        upload_f32(&vis_gguf, "v.patch_embd.bias", VIS_HIDDEN, patch_b)?;
        let vis_pos_cpu = vis_gguf.read_f32(
            "v.position_embd.weight",
            VIS_POS_GRID * VIS_POS_GRID * VIS_HIDDEN,
        )?;

        let mut vis_layers = Vec::with_capacity(VIS_LAYERS);
        for (l, offs) in vis_offs.into_iter().enumerate() {
            let (ln1_w, ln1_b, ln2_w, ln2_b, q, qb, kv_k, kb, v, vb, o, ob, up, upb, down_w, downb) = offs;
            upload_f32(&vis_gguf, &format!("v.blk.{l}.ln1.weight"), VIS_HIDDEN, d_weights + ln1_w as u64)?;
            upload_f32(&vis_gguf, &format!("v.blk.{l}.ln1.bias"), VIS_HIDDEN, d_weights + ln1_b as u64)?;
            upload_f32(&vis_gguf, &format!("v.blk.{l}.ln2.weight"), VIS_HIDDEN, d_weights + ln2_w as u64)?;
            upload_f32(&vis_gguf, &format!("v.blk.{l}.ln2.bias"), VIS_HIDDEN, d_weights + ln2_b as u64)?;
            let q_w = upload_q8(&vis_gguf, &format!("v.blk.{l}.attn_q.weight"), VIS_HIDDEN * VIS_HIDDEN, q.0, q.1)?;
            upload_f32(&vis_gguf, &format!("v.blk.{l}.attn_q.bias"), VIS_HIDDEN, d_weights + qb as u64)?;
            let k_w = upload_q8(&vis_gguf, &format!("v.blk.{l}.attn_k.weight"), VIS_HIDDEN * VIS_HIDDEN, kv_k.0, kv_k.1)?;
            upload_f32(&vis_gguf, &format!("v.blk.{l}.attn_k.bias"), VIS_HIDDEN, d_weights + kb as u64)?;
            let v_w = upload_q8(&vis_gguf, &format!("v.blk.{l}.attn_v.weight"), VIS_HIDDEN * VIS_HIDDEN, v.0, v.1)?;
            upload_f32(&vis_gguf, &format!("v.blk.{l}.attn_v.bias"), VIS_HIDDEN, d_weights + vb as u64)?;
            let o_w = upload_q8(&vis_gguf, &format!("v.blk.{l}.attn_out.weight"), VIS_HIDDEN * VIS_HIDDEN, o.0, o.1)?;
            upload_f32(&vis_gguf, &format!("v.blk.{l}.attn_out.bias"), VIS_HIDDEN, d_weights + ob as u64)?;

            // Pad ffn_up [4304, 1152] -> [4352, 1152] with 48 zero rows
            let (mut up_qs, mut up_d) = vis_gguf.read_q8_soa(
                &format!("v.blk.{l}.ffn_up.weight"),
                VIS_FFN_RAW * VIS_HIDDEN,
            )?;
            up_qs.resize(VIS_FFN_PAD * VIS_HIDDEN, 0);
            up_d.resize(VIS_FFN_PAD * VIS_HIDDEN / 32, 0);
            api.h2d(d_weights + up.0 as u64, &up_qs)?;
            api.h2d(d_weights + up.1 as u64, &up_d)?;
            let up_w = Q8Mat {
                qs: d_weights + up.0 as u64,
                d: d_weights + up.1 as u64,
                n_elems: (VIS_FFN_PAD * VIS_HIDDEN) as u32,
            };
            let mut up_b_vec = vis_gguf.read_f32(&format!("v.blk.{l}.ffn_up.bias"), VIS_FFN_RAW)?;
            up_b_vec.resize(VIS_FFN_PAD, 0.0);
            api.h2d(d_weights + upb as u64, &up_b_vec)?;

            // Pad ffn_down [1152, 4304] F16 -> [1152, 4352] F16 with 48 zero cols per row
            let down_raw = vis_gguf.read_f16(
                &format!("v.blk.{l}.ffn_down.weight"),
                VIS_HIDDEN * VIS_FFN_RAW,
            )?;
            let mut down_pad = vec![0u16; VIS_HIDDEN * VIS_FFN_PAD];
            for r in 0..VIS_HIDDEN {
                down_pad[r * VIS_FFN_PAD..r * VIS_FFN_PAD + VIS_FFN_RAW]
                    .copy_from_slice(&down_raw[r * VIS_FFN_RAW..(r + 1) * VIS_FFN_RAW]);
            }
            api.h2d(d_weights + down_w as u64, &down_pad)?;
            upload_f32(&vis_gguf, &format!("v.blk.{l}.ffn_down.bias"), VIS_HIDDEN, d_weights + downb as u64)?;

            vis_layers.push(VisLayer {
                ln1_w: d_weights + ln1_w as u64,
                ln1_b: d_weights + ln1_b as u64,
                ln2_w: d_weights + ln2_w as u64,
                ln2_b: d_weights + ln2_b as u64,
                q_w,
                q_b: d_weights + qb as u64,
                k_w,
                k_b: d_weights + kb as u64,
                v_w,
                v_b: d_weights + vb as u64,
                o_w,
                o_b: d_weights + ob as u64,
                up_w,
                up_b: d_weights + upb as u64,
                down_w_f16: d_weights + down_w as u64,
                down_b: d_weights + downb as u64,
            });
        }

        let mm_pre_norm = d_weights + o_mm_pre_norm as u64;
        let mm_0_w_f16 = d_weights + o_mm_0_w as u64;
        let mm_0_b = d_weights + o_mm_0_b as u64;
        let mm_2_w_f16 = d_weights + o_mm_2_w as u64;
        let mm_2_b = d_weights + o_mm_2_b as u64;
        let v_image_newline = d_weights + o_v_nl as u64;
        let mm_fc_b = d_weights + o_mm_fc_b as u64;
        let mm_img_begin = d_weights + o_mm_beg as u64;
        let mm_img_end = d_weights + o_mm_end as u64;
        let mm_post_norm = d_weights + o_mm_post_norm as u64;

        upload_f32(&vis_gguf, "mm.pre_norm.weight", VIS_HIDDEN, mm_pre_norm)?;
        upload_f32_as_f16(&vis_gguf, "mm.0.weight", PROJ_CONV1_OUT * PROJ_CONV2_OUT, mm_0_w_f16)?;
        upload_f32(&vis_gguf, "mm.0.bias", PROJ_CONV1_OUT, mm_0_b)?;
        upload_f32_as_f16(&vis_gguf, "mm.2.weight", PROJ_CONV2_OUT * PROJ_CONV1_OUT, mm_2_w_f16)?;
        upload_f32(&vis_gguf, "mm.2.bias", PROJ_CONV2_OUT, mm_2_b)?;
        upload_f32(&vis_gguf, "v.image_newline", PROJ_CONV2_OUT, v_image_newline)?;
        let mm_fc_w = upload_q8(&vis_gguf, "mm.model.fc.weight", DEC_HIDDEN * PROJ_CONV2_OUT, o_mm_fc_qs, o_mm_fc_d)?;
        upload_f32(&vis_gguf, "mm.model.fc.bias", DEC_HIDDEN, mm_fc_b)?;
        upload_f32(&vis_gguf, "mm.image_begin", DEC_HIDDEN, mm_img_begin)?;
        upload_f32(&vis_gguf, "mm.image_end", DEC_HIDDEN, mm_img_end)?;
        upload_f32(&vis_gguf, "mm.post_norm.weight", DEC_HIDDEN, mm_post_norm)?;

        // Upload Decoder weights
        let token_embd = upload_q8(&text_gguf, "token_embd.weight", DEC_VOCAB * DEC_HIDDEN, o_emb_qs, o_emb_d)?;
        let output_norm = d_weights + o_out_norm as u64;
        upload_f32(&text_gguf, "output_norm.weight", DEC_HIDDEN, output_norm)?;

        let mut dec_layers = Vec::with_capacity(DEC_LAYERS);
        for (l, offs) in dec_offs.into_iter().enumerate() {
            let (an, qn, kn, fn_, q, kv_k, v, o, gate, up, down) = offs;
            upload_f32(&text_gguf, &format!("blk.{l}.attn_norm.weight"), DEC_HIDDEN, d_weights + an as u64)?;
            upload_f32(&text_gguf, &format!("blk.{l}.attn_q_norm.weight"), DEC_HEAD_DIM, d_weights + qn as u64)?;
            upload_f32(&text_gguf, &format!("blk.{l}.attn_k_norm.weight"), DEC_HEAD_DIM, d_weights + kn as u64)?;
            upload_f32(&text_gguf, &format!("blk.{l}.ffn_norm.weight"), DEC_HIDDEN, d_weights + fn_ as u64)?;
            let q_w = upload_q8(&text_gguf, &format!("blk.{l}.attn_q.weight"), DEC_Q_DIM * DEC_HIDDEN, q.0, q.1)?;
            let k_w = upload_q8(&text_gguf, &format!("blk.{l}.attn_k.weight"), DEC_KV_DIM * DEC_HIDDEN, kv_k.0, kv_k.1)?;
            let v_w = upload_q8(&text_gguf, &format!("blk.{l}.attn_v.weight"), DEC_KV_DIM * DEC_HIDDEN, v.0, v.1)?;
            let o_w = upload_q8(&text_gguf, &format!("blk.{l}.attn_output.weight"), DEC_HIDDEN * DEC_Q_DIM, o.0, o.1)?;
            let gate_w = upload_q8(&text_gguf, &format!("blk.{l}.ffn_gate.weight"), DEC_FFN * DEC_HIDDEN, gate.0, gate.1)?;
            let up_w = upload_q8(&text_gguf, &format!("blk.{l}.ffn_up.weight"), DEC_FFN * DEC_HIDDEN, up.0, up.1)?;
            let down_w = upload_q8(&text_gguf, &format!("blk.{l}.ffn_down.weight"), DEC_HIDDEN * DEC_FFN, down.0, down.1)?;
            dec_layers.push(DecLayer {
                attn_norm: d_weights + an as u64,
                q_norm: d_weights + qn as u64,
                k_norm: d_weights + kn as u64,
                ffn_norm: d_weights + fn_ as u64,
                q_w,
                k_w,
                v_w,
                o_w,
                gate_w,
                up_w,
                down_w,
            });
        }

        // 2. Allocate shared activation + KV cache workspace slab
        let mut s = SlabAllocator::new();
        let o_w_f16 = s.reserve(VIS_FFN_PAD * VIS_HIDDEN * 2); // >= max Q8 mat (4608*1024 = 4.7M < 4352*1152 = 5.0M)
        let o_vis_a = s.reserve(MAX_VIS_PATCHES * VIS_HIDDEN * 2);
        let o_vis_b = s.reserve(MAX_VIS_PATCHES * VIS_HIDDEN * 2);
        let o_vis_q = s.reserve(MAX_VIS_PATCHES * VIS_HIDDEN * 2);
        let o_vis_k = s.reserve(MAX_VIS_PATCHES * VIS_HIDDEN * 2);
        let o_vis_v = s.reserve(MAX_VIS_PATCHES * VIS_HIDDEN * 2);
        let o_vis_big = s.reserve(MAX_VIS_PATCHES * VIS_FFN_PAD * 2);
        let o_vis_big2 = s.reserve((MAX_SEQ_LEN * DEC_FFN * 2).max(MAX_MERGED_TOKS * PROJ_CONV2_OUT * 2));
        let o_pos_f32 = s.reserve(MAX_VIS_PATCHES * VIS_HIDDEN * 4);
        let o_cos = s.reserve(MAX_SEQ_LEN * (DEC_HEAD_DIM / 2) * 4);
        let o_sin = s.reserve(MAX_SEQ_LEN * (DEC_HEAD_DIM / 2) * 4);
        let o_pos4 = s.reserve(MAX_SEQ_LEN * 4 * 4);
        let o_tok_ids = s.reserve(64 * 4);
        let o_logits = s.reserve(DEC_VOCAB * 4);
        let o_argmax_val = s.reserve(256 * 4);
        let o_argmax_idx = s.reserve(256 * 4);
        let o_argmax_tok = s.reserve(4);
        let mut o_kv_k = Vec::with_capacity(DEC_LAYERS);
        let mut o_kv_v = Vec::with_capacity(DEC_LAYERS);
        for _ in 0..DEC_LAYERS {
            o_kv_k.push(s.reserve(MAX_SEQ_LEN * DEC_KV_DIM * 2));
            o_kv_v.push(s.reserve(MAX_SEQ_LEN * DEC_KV_DIM * 2));
        }

        let d_slab = api.alloc(s.total_bytes())?;
        let d_cos = d_slab + o_cos as u64;
        let d_sin = d_slab + o_sin as u64;

        // Precompute NTK-aware XD-RoPE cos/sin tables in f64 -> f32
        // base = 10000.0 * 1000.0^(128 / 126) (llama_model_hunyuan_vl::load_arch_hparams)
        let ntk_base = DEC_ROPE_BASE_RAW * DEC_ROPE_ALPHA.powf(DEC_HEAD_DIM as f64 / (DEC_HEAD_DIM as f64 - 2.0));
        let half = DEC_HEAD_DIM / 2;
        let mut cos_tbl = vec![0.0f32; MAX_SEQ_LEN * half];
        let mut sin_tbl = vec![0.0f32; MAX_SEQ_LEN * half];
        let inv_freqs: Vec<f64> = (0..half)
            .map(|j| ntk_base.powf(-2.0 * (j as f64) / DEC_HEAD_DIM as f64))
            .collect();
        for pos in 0..MAX_SEQ_LEN {
            for j in 0..half {
                let ang = (pos as f64) * inv_freqs[j];
                cos_tbl[pos * half + j] = ang.cos() as f32;
                sin_tbl[pos * half + j] = ang.sin() as f32;
            }
        }
        api.h2d(d_cos, &cos_tbl)?;
        api.h2d(d_sin, &sin_tbl)?;

        let ws = Workspace {
            d_slab,
            d_w_f16: d_slab + o_w_f16 as u64,
            d_vis_a: d_slab + o_vis_a as u64,
            d_vis_b: d_slab + o_vis_b as u64,
            d_vis_q: d_slab + o_vis_q as u64,
            d_vis_k: d_slab + o_vis_k as u64,
            d_vis_v: d_slab + o_vis_v as u64,
            d_vis_big: d_slab + o_vis_big as u64,
            d_vis_big2: d_slab + o_vis_big2 as u64,
            d_pos_f32: d_slab + o_pos_f32 as u64,
            d_cos,
            d_sin,
            d_pos4: d_slab + o_pos4 as u64,
            d_tok_ids: d_slab + o_tok_ids as u64,
            d_logits: d_slab + o_logits as u64,
            d_argmax_val: d_slab + o_argmax_val as u64,
            d_argmax_idx: d_slab + o_argmax_idx as u64,
            d_argmax_tok: d_slab + o_argmax_tok as u64,
            d_kv_k: o_kv_k.into_iter().map(|o| d_slab + o as u64).collect(),
            d_kv_v: o_kv_v.into_iter().map(|o| d_slab + o as u64).collect(),
        };

        Ok(Self {
            api,
            _module: module,
            k,
            ws,
            d_weights,
            patch_w_f16,
            patch_b,
            vis_pos_cpu,
            vis_layers,
            mm_pre_norm,
            mm_0_w_f16,
            mm_0_b,
            mm_2_w_f16,
            mm_2_b,
            v_image_newline,
            mm_fc_w,
            mm_fc_b,
            mm_img_begin,
            mm_img_end,
            mm_post_norm,
            token_embd,
            output_norm,
            dec_layers,
            decoder: Gpt2ByteDecoder::new(text_gguf.tokens),
            model_dir: model_dir.to_path_buf(),
            last_used: Instant::now(),
        })
    }

    // --- Launch helpers ---

    fn dequant(&self, w: Q8Mat) -> Result<(), String> {
        let mut qs = w.qs;
        let mut d = w.d;
        let mut out = self.ws.d_w_f16;
        let mut n8 = w.n_elems / 8;
        self.api.launch(
            self.k.dequant_q8,
            (n8.div_ceil(256), 1, 1),
            (256, 1, 1),
            &mut [
                &mut qs as *mut _ as *mut c_void,
                &mut d as *mut _ as *mut c_void,
                &mut out as *mut _ as *mut c_void,
                &mut n8 as *mut _ as *mut c_void,
            ],
        )
    }

    fn gemm_f16(&self, mut a: CuDevicePtr, mut b: CuDevicePtr, mut c: CuDevicePtr, mut m: u32, mut n: u32, mut k: u32) -> Result<(), String> {
        self.api.launch(
            self.k.gemm,
            (n / 128, m.div_ceil(64), 1),
            (256, 1, 1),
            &mut [
                &mut a as *mut _ as *mut c_void,
                &mut b as *mut _ as *mut c_void,
                &mut c as *mut _ as *mut c_void,
                &mut m as *mut _ as *mut c_void,
                &mut n as *mut _ as *mut c_void,
                &mut k as *mut _ as *mut c_void,
            ],
        )
    }

    fn gemm_f16_res(&self, mut a: CuDevicePtr, mut b: CuDevicePtr, mut c: CuDevicePtr, mut r: CuDevicePtr, mut m: u32, mut n: u32, mut k: u32) -> Result<(), String> {
        self.api.launch(
            self.k.gemm_res,
            (n / 128, m.div_ceil(64), 1),
            (256, 1, 1),
            &mut [
                &mut a as *mut _ as *mut c_void,
                &mut b as *mut _ as *mut c_void,
                &mut c as *mut _ as *mut c_void,
                &mut r as *mut _ as *mut c_void,
                &mut m as *mut _ as *mut c_void,
                &mut n as *mut _ as *mut c_void,
                &mut k as *mut _ as *mut c_void,
            ],
        )
    }

    fn gemm_q8(&self, a: CuDevicePtr, w: Q8Mat, c: CuDevicePtr, m: u32, n: u32, k: u32) -> Result<(), String> {
        self.dequant(w)?;
        self.gemm_f16(a, self.ws.d_w_f16, c, m, n, k)
    }

    fn gemm_q8_res(&self, a: CuDevicePtr, w: Q8Mat, c: CuDevicePtr, r: CuDevicePtr, m: u32, n: u32, k: u32) -> Result<(), String> {
        self.dequant(w)?;
        self.gemm_f16_res(a, self.ws.d_w_f16, c, r, m, n, k)
    }

    fn add_bias(&self, mut x: CuDevicePtr, mut b: CuDevicePtr, mut m: u32, mut n: u32) -> Result<(), String> {
        let tot = m * n;
        self.api.launch(
            self.k.add_bias,
            (tot.div_ceil(256), 1, 1),
            (256, 1, 1),
            &mut [
                &mut x as *mut _ as *mut c_void,
                &mut b as *mut _ as *mut c_void,
                &mut m as *mut _ as *mut c_void,
                &mut n as *mut _ as *mut c_void,
            ],
        )
    }

    fn add_bias_res(&self, mut x: CuDevicePtr, mut b: CuDevicePtr, mut r: CuDevicePtr, mut out: CuDevicePtr, mut m: u32, mut n: u32) -> Result<(), String> {
        let tot = m * n;
        self.api.launch(
            self.k.add_bias_res,
            (tot.div_ceil(256), 1, 1),
            (256, 1, 1),
            &mut [
                &mut x as *mut _ as *mut c_void,
                &mut b as *mut _ as *mut c_void,
                &mut r as *mut _ as *mut c_void,
                &mut out as *mut _ as *mut c_void,
                &mut m as *mut _ as *mut c_void,
                &mut n as *mut _ as *mut c_void,
            ],
        )
    }

    fn gelu_bias(&self, mut x: CuDevicePtr, mut b: CuDevicePtr, mut m: u32, mut stride_n: u32, mut valid_n: u32) -> Result<(), String> {
        let tot = m * stride_n;
        self.api.launch(
            self.k.gelu_bias,
            (tot.div_ceil(256), 1, 1),
            (256, 1, 1),
            &mut [
                &mut x as *mut _ as *mut c_void,
                &mut b as *mut _ as *mut c_void,
                &mut m as *mut _ as *mut c_void,
                &mut stride_n as *mut _ as *mut c_void,
                &mut valid_n as *mut _ as *mut c_void,
            ],
        )
    }

    fn layernorm(&self, mut inp: CuDevicePtr, mut w: CuDevicePtr, mut b: CuDevicePtr, mut out: CuDevicePtr, m: u32, mut dim: u32, mut eps: f32) -> Result<(), String> {
        self.api.launch(
            self.k.layernorm,
            (m, 1, 1),
            (256, 1, 1),
            &mut [
                &mut inp as *mut _ as *mut c_void,
                &mut w as *mut _ as *mut c_void,
                &mut b as *mut _ as *mut c_void,
                &mut out as *mut _ as *mut c_void,
                &mut dim as *mut _ as *mut c_void,
                &mut eps as *mut _ as *mut c_void,
            ],
        )
    }

    fn rmsnorm(&self, mut inp: CuDevicePtr, mut w: CuDevicePtr, mut out: CuDevicePtr, m: u32, mut dim: u32, mut eps: f32) -> Result<(), String> {
        self.api.launch(
            self.k.rmsnorm,
            (m, 1, 1),
            (256, 1, 1),
            &mut [
                &mut inp as *mut _ as *mut c_void,
                &mut w as *mut _ as *mut c_void,
                &mut out as *mut _ as *mut c_void,
                &mut dim as *mut _ as *mut c_void,
                &mut eps as *mut _ as *mut c_void,
            ],
        )
    }

    fn gemv_q8_res(&self, w: Q8Mat, mut x: CuDevicePtr, mut y: CuDevicePtr, mut r: CuDevicePtr, mut n: u32, mut k: u32) -> Result<(), String> {
        let mut qs = w.qs;
        let mut d = w.d;
        self.api.launch(
            self.k.gemv_f16_res,
            (n.div_ceil(8), 1, 1),
            (256, 1, 1),
            &mut [
                &mut qs as *mut _ as *mut c_void,
                &mut d as *mut _ as *mut c_void,
                &mut x as *mut _ as *mut c_void,
                &mut y as *mut _ as *mut c_void,
                &mut r as *mut _ as *mut c_void,
                &mut n as *mut _ as *mut c_void,
                &mut k as *mut _ as *mut c_void,
            ],
        )
    }

    fn embed_tokens(&self, tids: &[u32], mut out: CuDevicePtr) -> Result<(), String> {
        self.api.h2d(self.ws.d_tok_ids, tids)?;
        let mut qs = self.token_embd.qs;
        let mut d = self.token_embd.d;
        let mut ids = self.ws.d_tok_ids;
        self.api.launch(
            self.k.embed_lookup,
            (tids.len() as u32, 1, 1),
            (128, 1, 1),
            &mut [
                &mut qs as *mut _ as *mut c_void,
                &mut d as *mut _ as *mut c_void,
                &mut ids as *mut _ as *mut c_void,
                &mut out as *mut _ as *mut c_void,
            ],
        )
    }

    fn sample_argmax(&self, mut hidden_norm: CuDevicePtr) -> Result<u32, String> {
        let mut qs = self.token_embd.qs;
        let mut d = self.token_embd.d;
        let mut y = self.ws.d_logits;
        let mut n = DEC_VOCAB as u32;
        let mut k = DEC_HIDDEN as u32;
        self.api.launch(
            self.k.gemv_f32,
            (n.div_ceil(8), 1, 1),
            (256, 1, 1),
            &mut [
                &mut qs as *mut _ as *mut c_void,
                &mut d as *mut _ as *mut c_void,
                &mut hidden_norm as *mut _ as *mut c_void,
                &mut y as *mut _ as *mut c_void,
                &mut n as *mut _ as *mut c_void,
                &mut k as *mut _ as *mut c_void,
            ],
        )?;
        let mut ov = self.ws.d_argmax_val;
        let mut oi = self.ws.d_argmax_idx;
        self.api.launch(
            self.k.argmax1,
            (256, 1, 1),
            (256, 1, 1),
            &mut [
                &mut y as *mut _ as *mut c_void,
                &mut ov as *mut _ as *mut c_void,
                &mut oi as *mut _ as *mut c_void,
                &mut n as *mut _ as *mut c_void,
            ],
        )?;
        let mut ot = self.ws.d_argmax_tok;
        self.api.launch(
            self.k.argmax2,
            (1, 1, 1),
            (256, 1, 1),
            &mut [
                &mut ov as *mut _ as *mut c_void,
                &mut oi as *mut _ as *mut c_void,
                &mut ot as *mut _ as *mut c_void,
            ],
        )?;
        self.api.sync()?;
        let mut tok = [0u32; 1];
        self.api.d2h(&mut tok, self.ws.d_argmax_tok)?;
        Ok(tok[0])
    }

    fn recognize(&mut self, image: BgraView<'_>) -> Result<String, String> {
        self.recognize_timed(image).map(|(s, _)| s)
    }

    fn recognize_timed(&mut self, image: BgraView<'_>) -> Result<(String, [f64; 4]), String> {
        unsafe {
            CudaApi::check((self.api.cu_ctx_set_current)(self.api.ctx), "cuCtxSetCurrent")?;
        }
        self.last_used = Instant::now();
        let t_pre0 = Instant::now();

        // 1. CPU preprocessing: Lanczos-3 resize + CLIP norm + patch pack + 2D pos_embd interpolation
        let (pw, ph, patches_f32) = preprocess_patches(image)?;
        let n_patches = pw * ph;
        if n_patches > MAX_VIS_PATCHES {
            return Err(format!("图像块数 {n_patches} 超出上限 {MAX_VIS_PATCHES}"));
        }
        let ow = pw / 2;
        let oh = ph / 2;
        let n_img_mid = (ow + 1) * oh;
        let n_img_toks = n_img_mid + 2;
        let n_prompt = PREFIX_TOKENS.len() + n_img_toks + SUFFIX_TOKENS.len();
        if n_img_toks > MAX_MERGED_TOKS || n_prompt + 64 > MAX_SEQ_LEN {
            return Err(format!("图像 token 过多 ({n_prompt} >= {MAX_SEQ_LEN})"));
        }

        let patches_f16: Vec<u16> = patches_f32.into_iter().map(f32_to_f16_bits).collect();
        let pos_embd = interpolate_pos_embd(&self.vis_pos_cpu, pw, ph);

        // Upload patches to d_vis_b [n_patches, 768] f16, pos_embd to d_pos_f32 [n_patches, 1152] f32
        self.api.h2d(self.ws.d_vis_b, &patches_f16)?;
        self.api.h2d(self.ws.d_pos_f32, &pos_embd)?;
        let preproc_ms = t_pre0.elapsed().as_secs_f64() * 1000.0;
        let t_vit0 = Instant::now();

        // 2. PatchEmbed: [n_patches, 768] x [1152, 768]^T -> d_vis_a [n_patches, 1152] + bias + pos
        let m_vis = n_patches as u32;
        self.gemm_f16(self.ws.d_vis_b, self.patch_w_f16, self.ws.d_vis_a, m_vis, VIS_HIDDEN as u32, 768)?;
        {
            let mut x = self.ws.d_vis_a;
            let mut b = self.patch_b;
            let mut p = self.ws.d_pos_f32;
            let mut m = m_vis;
            let mut n = VIS_HIDDEN as u32;
            let tot = m * n;
            self.api.launch(
                self.k.add_bias_pos,
                (tot.div_ceil(256), 1, 1),
                (256, 1, 1),
                &mut [
                    &mut x as *mut _ as *mut c_void,
                    &mut b as *mut _ as *mut c_void,
                    &mut p as *mut _ as *mut c_void,
                    &mut m as *mut _ as *mut c_void,
                    &mut n as *mut _ as *mut c_void,
                ],
            )?;
        }

        // 3. 27 ViT layers (cur lives in d_vis_a)
        for layer in &self.vis_layers {
            self.layernorm(self.ws.d_vis_a, layer.ln1_w, layer.ln1_b, self.ws.d_vis_b, m_vis, VIS_HIDDEN as u32, VIS_EPS)?;
            self.gemm_q8(self.ws.d_vis_b, layer.q_w, self.ws.d_vis_q, m_vis, VIS_HIDDEN as u32, VIS_HIDDEN as u32)?;
            self.add_bias(self.ws.d_vis_q, layer.q_b, m_vis, VIS_HIDDEN as u32)?;
            self.gemm_q8(self.ws.d_vis_b, layer.k_w, self.ws.d_vis_k, m_vis, VIS_HIDDEN as u32, VIS_HIDDEN as u32)?;
            self.add_bias(self.ws.d_vis_k, layer.k_b, m_vis, VIS_HIDDEN as u32)?;
            self.gemm_q8(self.ws.d_vis_b, layer.v_w, self.ws.d_vis_v, m_vis, VIS_HIDDEN as u32, VIS_HIDDEN as u32)?;
            self.add_bias(self.ws.d_vis_v, layer.v_b, m_vis, VIS_HIDDEN as u32)?;

            {
                let mut q = self.ws.d_vis_q;
                let mut k = self.ws.d_vis_k;
                let mut v = self.ws.d_vis_v;
                let mut o = self.ws.d_vis_b;
                let mut n = m_vis;
                self.api.launch(
                    self.k.vit_attn,
                    (m_vis.div_ceil(8), 16, 1),
                    (256, 1, 1),
                    &mut [
                        &mut q as *mut _ as *mut c_void,
                        &mut k as *mut _ as *mut c_void,
                        &mut v as *mut _ as *mut c_void,
                        &mut o as *mut _ as *mut c_void,
                        &mut n as *mut _ as *mut c_void,
                    ],
                )?;
            }
            self.gemm_q8(self.ws.d_vis_b, layer.o_w, self.ws.d_vis_q, m_vis, VIS_HIDDEN as u32, VIS_HIDDEN as u32)?;
            self.add_bias_res(self.ws.d_vis_q, layer.o_b, self.ws.d_vis_a, self.ws.d_vis_a, m_vis, VIS_HIDDEN as u32)?;

            // MLP
            self.layernorm(self.ws.d_vis_a, layer.ln2_w, layer.ln2_b, self.ws.d_vis_b, m_vis, VIS_HIDDEN as u32, VIS_EPS)?;
            self.gemm_q8(self.ws.d_vis_b, layer.up_w, self.ws.d_vis_big, m_vis, VIS_FFN_PAD as u32, VIS_HIDDEN as u32)?;
            self.gelu_bias(self.ws.d_vis_big, layer.up_b, m_vis, VIS_FFN_PAD as u32, VIS_FFN_RAW as u32)?;
            self.gemm_f16(self.ws.d_vis_big, layer.down_w_f16, self.ws.d_vis_b, m_vis, VIS_HIDDEN as u32, VIS_FFN_PAD as u32)?;
            self.add_bias_res(self.ws.d_vis_b, layer.down_b, self.ws.d_vis_a, self.ws.d_vis_a, m_vis, VIS_HIDDEN as u32)?;
        }

        // 4. Spatial-Merge Perceiver Projector
        // pre_norm: d_vis_a -> d_vis_b [n_patches, 1152]
        self.rmsnorm(self.ws.d_vis_a, self.mm_pre_norm, self.ws.d_vis_b, m_vis, VIS_HIDDEN as u32, VIS_EPS)?;
        // 2x2 spatial merge -> d_vis_big [ow*oh, 4608]
        {
            let mut inp = self.ws.d_vis_b;
            let mut out = self.ws.d_vis_big;
            let mut pw32 = pw as u32;
            let mut ow32 = ow as u32;
            let mut oh32 = oh as u32;
            let tot = (ow * oh * VIS_HIDDEN) as u32;
            self.api.launch(
                self.k.spatial_merge,
                (tot.div_ceil(256), 1, 1),
                (256, 1, 1),
                &mut [
                    &mut inp as *mut _ as *mut c_void,
                    &mut out as *mut _ as *mut c_void,
                    &mut pw32 as *mut _ as *mut c_void,
                    &mut ow32 as *mut _ as *mut c_void,
                    &mut oh32 as *mut _ as *mut c_void,
                ],
            )?;
        }
        let m_grid = (ow * oh) as u32;
        // mm.0 (4608 -> 2304) + bias + GELU -> d_vis_big2 [ow*oh, 2304]
        self.gemm_f16(self.ws.d_vis_big, self.mm_0_w_f16, self.ws.d_vis_big2, m_grid, PROJ_CONV1_OUT as u32, PROJ_CONV2_OUT as u32)?;
        self.gelu_bias(self.ws.d_vis_big2, self.mm_0_b, m_grid, PROJ_CONV1_OUT as u32, PROJ_CONV1_OUT as u32)?;
        // mm.2 (2304 -> 4608) + bias -> d_vis_big [ow*oh, 4608]
        self.gemm_f16(self.ws.d_vis_big2, self.mm_2_w_f16, self.ws.d_vis_big, m_grid, PROJ_CONV2_OUT as u32, PROJ_CONV1_OUT as u32)?;
        self.add_bias(self.ws.d_vis_big, self.mm_2_b, m_grid, PROJ_CONV2_OUT as u32)?;
        // append newline -> d_vis_big2 [(ow+1)*oh, 4608]
        {
            let mut inp = self.ws.d_vis_big;
            let mut nl = self.v_image_newline;
            let mut out = self.ws.d_vis_big2;
            let mut ow32 = ow as u32;
            let mut oh32 = oh as u32;
            let tot = (n_img_mid * PROJ_CONV2_OUT) as u32;
            self.api.launch(
                self.k.append_newline,
                (tot.div_ceil(256), 1, 1),
                (256, 1, 1),
                &mut [
                    &mut inp as *mut _ as *mut c_void,
                    &mut nl as *mut _ as *mut c_void,
                    &mut out as *mut _ as *mut c_void,
                    &mut ow32 as *mut _ as *mut c_void,
                    &mut oh32 as *mut _ as *mut c_void,
                ],
            )?;
        }
        // mm.model.fc (4608 -> 1024) + bias -> d_vis_b [n_img_mid, 1024]
        self.gemm_q8(self.ws.d_vis_big2, self.mm_fc_w, self.ws.d_vis_b, n_img_mid as u32, DEC_HIDDEN as u32, PROJ_CONV2_OUT as u32)?;
        self.add_bias(self.ws.d_vis_b, self.mm_fc_b, n_img_mid as u32, DEC_HIDDEN as u32)?;
        // wrap with mm.image_begin & mm.image_end -> d_vis_q [n_img_toks, 1024]
        {
            let mut mid = self.ws.d_vis_b;
            let mut beg = self.mm_img_begin;
            let mut end = self.mm_img_end;
            let mut out = self.ws.d_vis_q;
            let mut nmid = n_img_mid as u32;
            let tot = (n_img_toks * DEC_HIDDEN) as u32;
            self.api.launch(
                self.k.wrap_img,
                (tot.div_ceil(256), 1, 1),
                (256, 1, 1),
                &mut [
                    &mut mid as *mut _ as *mut c_void,
                    &mut beg as *mut _ as *mut c_void,
                    &mut end as *mut _ as *mut c_void,
                    &mut out as *mut _ as *mut c_void,
                    &mut nmid as *mut _ as *mut c_void,
                ],
            )?;
        }
        // mm.post_norm -> d_vis_b [n_img_toks, 1024]
        self.rmsnorm(self.ws.d_vis_q, self.mm_post_norm, self.ws.d_vis_b, n_img_toks as u32, DEC_HIDDEN as u32, VIS_EPS)?;
        #[cfg(test)]
        self.api.sync()?;
        let vit_ms = t_vit0.elapsed().as_secs_f64() * 1000.0;
        let t_pf0 = Instant::now();

        // 5. Assemble full Prefill hidden sequence in d_vis_a [n_prompt, 1024]:
        //    [PREFIX_TOKENS (2)] + [image tokens (n_img_toks)] + [SUFFIX_TOKENS (44)]
        let row_bytes = (DEC_HIDDEN * 2) as u64;
        self.embed_tokens(PREFIX_TOKENS, self.ws.d_vis_a)?;
        self.api.d2d(
            self.ws.d_vis_a + (PREFIX_TOKENS.len() as u64) * row_bytes,
            self.ws.d_vis_b,
            n_img_toks * DEC_HIDDEN * 2,
        )?;
        self.embed_tokens(
            SUFFIX_TOKENS,
            self.ws.d_vis_a + ((PREFIX_TOKENS.len() + n_img_toks) as u64) * row_bytes,
        )?;

        // Build 4D XD-RoPE positions for Prefill:
        //   sec0 = sequential, sec1 = w(col), sec2 = h(row), sec3 = image_idx (0)
        //   Text / BOI / EOI have all 4 sections equal to sequential pos!
        let mut pos4 = Vec::with_capacity(n_prompt * 4);
        for p in 0..PREFIX_TOKENS.len() {
            let u = p as u32;
            pos4.extend_from_slice(&[u, u, u, u]);
        }
        let pos0 = PREFIX_TOKENS.len() as u32;
        for i in 0..n_img_toks {
            let seq = pos0 + i as u32;
            if i == 0 || i + 1 == n_img_toks {
                pos4.extend_from_slice(&[seq, seq, seq, seq]);
            } else {
                let off = i - 1;
                let row = (off / (ow + 1)) as u32;
                let col = (off % (ow + 1)) as u32;
                pos4.extend_from_slice(&[seq, col, row, 0]);
            }
        }
        for i in 0..SUFFIX_TOKENS.len() {
            let u = (PREFIX_TOKENS.len() + n_img_toks + i) as u32;
            pos4.extend_from_slice(&[u, u, u, u]);
        }
        self.api.h2d(self.ws.d_pos4, &pos4)?;

        // 6. Decoder Prefill across 24 layers (hidden in d_vis_a [n_prompt, 1024])
        let m_pre = n_prompt as u32;
        for (l, layer) in self.dec_layers.iter().enumerate() {
            self.rmsnorm(self.ws.d_vis_a, layer.attn_norm, self.ws.d_vis_b, m_pre, DEC_HIDDEN as u32, DEC_EPS)?;
            self.gemm_q8(self.ws.d_vis_b, layer.q_w, self.ws.d_vis_q, m_pre, DEC_Q_DIM as u32, DEC_HIDDEN as u32)?;
            self.gemm_q8(self.ws.d_vis_b, layer.k_w, self.ws.d_vis_k, m_pre, DEC_KV_DIM as u32, DEC_HIDDEN as u32)?;
            self.gemm_q8(self.ws.d_vis_b, layer.v_w, self.ws.d_vis_v, m_pre, DEC_KV_DIM as u32, DEC_HIDDEN as u32)?;

            // XD-RoPE -> QK-Norm (in-place on d_vis_q & d_vis_k)
            {
                let mut q = self.ws.d_vis_q;
                let mut k = self.ws.d_vis_k;
                let mut qn = layer.q_norm;
                let mut kn = layer.k_norm;
                let mut p4 = self.ws.d_pos4;
                let mut cos = self.ws.d_cos;
                let mut sin = self.ws.d_sin;
                let mut eps = DEC_EPS;
                self.api.launch(
                    self.k.xdrope_qk_norm,
                    (m_pre, 24, 1),
                    (64, 1, 1),
                    &mut [
                        &mut q as *mut _ as *mut c_void,
                        &mut k as *mut _ as *mut c_void,
                        &mut qn as *mut _ as *mut c_void,
                        &mut kn as *mut _ as *mut c_void,
                        &mut p4 as *mut _ as *mut c_void,
                        &mut cos as *mut _ as *mut c_void,
                        &mut sin as *mut _ as *mut c_void,
                        &mut eps as *mut _ as *mut c_void,
                    ],
                )?;
            }

            // Copy K, V to layer KV cache [0..m_pre)
            {
                let mut ki = self.ws.d_vis_k;
                let mut vi = self.ws.d_vis_v;
                let mut kc = self.ws.d_kv_k[l];
                let mut vc = self.ws.d_kv_v[l];
                let mut m = m_pre;
                let mut dst_row = 0u32;
                let tot8 = m_pre * 128;
                self.api.launch(
                    self.k.copy_kv,
                    (tot8.div_ceil(256), 1, 1),
                    (256, 1, 1),
                    &mut [
                        &mut ki as *mut _ as *mut c_void,
                        &mut vi as *mut _ as *mut c_void,
                        &mut kc as *mut _ as *mut c_void,
                        &mut vc as *mut _ as *mut c_void,
                        &mut m as *mut _ as *mut c_void,
                        &mut dst_row as *mut _ as *mut c_void,
                    ],
                )?;
            }

            // Causal GQA Prefill Attention -> d_vis_b [m_pre, 2048]
            {
                let mut q = self.ws.d_vis_q;
                let mut kc = self.ws.d_kv_k[l];
                let mut vc = self.ws.d_kv_v[l];
                let mut out = self.ws.d_vis_b;
                let mut m = m_pre;
                self.api.launch(
                    self.k.causal_prefill,
                    (m_pre.div_ceil(4), 16, 1),
                    (128, 1, 1),
                    &mut [
                        &mut q as *mut _ as *mut c_void,
                        &mut kc as *mut _ as *mut c_void,
                        &mut vc as *mut _ as *mut c_void,
                        &mut out as *mut _ as *mut c_void,
                        &mut m as *mut _ as *mut c_void,
                    ],
                )?;
            }
            // Output projection + residual -> d_vis_a
            self.gemm_q8_res(self.ws.d_vis_b, layer.o_w, self.ws.d_vis_a, self.ws.d_vis_a, m_pre, DEC_HIDDEN as u32, DEC_Q_DIM as u32)?;

            // FFN
            self.rmsnorm(self.ws.d_vis_a, layer.ffn_norm, self.ws.d_vis_b, m_pre, DEC_HIDDEN as u32, DEC_EPS)?;
            self.gemm_q8(self.ws.d_vis_b, layer.gate_w, self.ws.d_vis_big, m_pre, DEC_FFN as u32, DEC_HIDDEN as u32)?;
            self.gemm_q8(self.ws.d_vis_b, layer.up_w, self.ws.d_vis_big2, m_pre, DEC_FFN as u32, DEC_HIDDEN as u32)?;
            {
                let mut g = self.ws.d_vis_big;
                let mut u = self.ws.d_vis_big2;
                let mut o = self.ws.d_vis_big;
                let mut n = m_pre * DEC_FFN as u32;
                self.api.launch(
                    self.k.swiglu,
                    (n.div_ceil(256), 1, 1),
                    (256, 1, 1),
                    &mut [
                        &mut g as *mut _ as *mut c_void,
                        &mut u as *mut _ as *mut c_void,
                        &mut o as *mut _ as *mut c_void,
                        &mut n as *mut _ as *mut c_void,
                    ],
                )?;
            }
            self.gemm_q8_res(self.ws.d_vis_big, layer.down_w, self.ws.d_vis_a, self.ws.d_vis_a, m_pre, DEC_HIDDEN as u32, DEC_FFN as u32)?;
        }

        // Sample first token from last prompt position
        let last_hidden = self.ws.d_vis_a + ((n_prompt - 1) as u64) * row_bytes;
        self.rmsnorm(last_hidden, self.output_norm, self.ws.d_vis_b, 1, DEC_HIDDEN as u32, DEC_EPS)?;
        let mut next_tok = self.sample_argmax(self.ws.d_vis_b)?;
        let prefill_ms = t_pf0.elapsed().as_secs_f64() * 1000.0;
        let t_dec0 = Instant::now();

        let mut generated = Vec::with_capacity(256);
        let mut cur_pos = n_prompt;
        let max_steps = MAX_GEN_TOKENS.min(MAX_SEQ_LEN.saturating_sub(n_prompt + 1));

        // 7. Autoregressive Greedy Decode Loop (100% fused Q8_0 GEMV!)
        for _ in 0..max_steps {
            if STOP_TOKENS.contains(&next_tok) {
                break;
            }
            generated.push(next_tok);

            // Embed next_tok -> d_vis_a[0..1024]
            self.embed_tokens(&[next_tok], self.ws.d_vis_a)?;
            let p = cur_pos as u32;
            self.api.h2d(self.ws.d_pos4, &[p, p, p, p])?;
            let seq_len = (cur_pos + 1) as u32;

            for (l, layer) in self.dec_layers.iter().enumerate() {
                let kv_row_off = (cur_pos as u64) * (DEC_KV_DIM as u64) * 2;
                let k_dst = self.ws.d_kv_k[l] + kv_row_off;
                let v_dst = self.ws.d_kv_v[l] + kv_row_off;

                self.rmsnorm(self.ws.d_vis_a, layer.attn_norm, self.ws.d_vis_b, 1, DEC_HIDDEN as u32, DEC_EPS)?;
                {
                    let mut qqs = layer.q_w.qs;
                    let mut qd = layer.q_w.d;
                    let mut kqs = layer.k_w.qs;
                    let mut kd = layer.k_w.d;
                    let mut vqs = layer.v_w.qs;
                    let mut vd = layer.v_w.d;
                    let mut x = self.ws.d_vis_b;
                    let mut oq = self.ws.d_vis_q;
                    let mut ok = k_dst;
                    let mut ov = v_dst;
                    self.api.launch(
                        self.k.gemv_qkv,
                        (512, 1, 1),
                        (256, 1, 1),
                        &mut [
                            &mut qqs as *mut _ as *mut c_void,
                            &mut qd as *mut _ as *mut c_void,
                            &mut kqs as *mut _ as *mut c_void,
                            &mut kd as *mut _ as *mut c_void,
                            &mut vqs as *mut _ as *mut c_void,
                            &mut vd as *mut _ as *mut c_void,
                            &mut x as *mut _ as *mut c_void,
                            &mut oq as *mut _ as *mut c_void,
                            &mut ok as *mut _ as *mut c_void,
                            &mut ov as *mut _ as *mut c_void,
                        ],
                    )?;
                }

                // XD-RoPE -> QK-Norm directly in-place on Q and K_cache[cur_pos]!
                {
                    let mut q = self.ws.d_vis_q;
                    let mut k = k_dst;
                    let mut qn = layer.q_norm;
                    let mut kn = layer.k_norm;
                    let mut p4 = self.ws.d_pos4;
                    let mut cos = self.ws.d_cos;
                    let mut sin = self.ws.d_sin;
                    let mut eps = DEC_EPS;
                    self.api.launch(
                        self.k.xdrope_qk_norm,
                        (1, 24, 1),
                        (64, 1, 1),
                        &mut [
                            &mut q as *mut _ as *mut c_void,
                            &mut k as *mut _ as *mut c_void,
                            &mut qn as *mut _ as *mut c_void,
                            &mut kn as *mut _ as *mut c_void,
                            &mut p4 as *mut _ as *mut c_void,
                            &mut cos as *mut _ as *mut c_void,
                            &mut sin as *mut _ as *mut c_void,
                            &mut eps as *mut _ as *mut c_void,
                        ],
                    )?;
                }

                // Single-token GQA Decode Attention -> d_vis_b [2048]
                {
                    let mut q = self.ws.d_vis_q;
                    let mut kc = self.ws.d_kv_k[l];
                    let mut vc = self.ws.d_kv_v[l];
                    let mut out = self.ws.d_vis_b;
                    let mut sl = seq_len;
                    self.api.launch(
                        self.k.decode_attn,
                        (16, 1, 1),
                        (256, 1, 1),
                        &mut [
                            &mut q as *mut _ as *mut c_void,
                            &mut kc as *mut _ as *mut c_void,
                            &mut vc as *mut _ as *mut c_void,
                            &mut out as *mut _ as *mut c_void,
                            &mut sl as *mut _ as *mut c_void,
                        ],
                    )?;
                }

                self.gemv_q8_res(layer.o_w, self.ws.d_vis_b, self.ws.d_vis_a, self.ws.d_vis_a, DEC_HIDDEN as u32, DEC_Q_DIM as u32)?;

                self.rmsnorm(self.ws.d_vis_a, layer.ffn_norm, self.ws.d_vis_b, 1, DEC_HIDDEN as u32, DEC_EPS)?;
                {
                    let mut gqs = layer.gate_w.qs;
                    let mut gd = layer.gate_w.d;
                    let mut uqs = layer.up_w.qs;
                    let mut ud = layer.up_w.d;
                    let mut x = self.ws.d_vis_b;
                    let mut o = self.ws.d_vis_big;
                    self.api.launch(
                        self.k.gemv_gate_up_swiglu,
                        (448, 1, 1),
                        (256, 1, 1),
                        &mut [
                            &mut gqs as *mut _ as *mut c_void,
                            &mut gd as *mut _ as *mut c_void,
                            &mut uqs as *mut _ as *mut c_void,
                            &mut ud as *mut _ as *mut c_void,
                            &mut x as *mut _ as *mut c_void,
                            &mut o as *mut _ as *mut c_void,
                        ],
                    )?;
                }
                self.gemv_q8_res(layer.down_w, self.ws.d_vis_big, self.ws.d_vis_a, self.ws.d_vis_a, DEC_HIDDEN as u32, DEC_FFN as u32)?;
            }

            self.rmsnorm(self.ws.d_vis_a, self.output_norm, self.ws.d_vis_b, 1, DEC_HIDDEN as u32, DEC_EPS)?;
            next_tok = self.sample_argmax(self.ws.d_vis_b)?;
            cur_pos += 1;
        }

        let decode_ms = t_dec0.elapsed().as_secs_f64() * 1000.0;
        self.last_used = Instant::now();
        Ok((self.decoder.decode(&generated), [preproc_ms, vit_ms, prefill_ms, decode_ms]))
    }
}

static HUNYUAN_ENGINE: Mutex<Option<HunyuanEngine>> = Mutex::new(None);

/// Locate HunyuanOCR GGUF directory if present on disk.
pub(crate) fn find_model_dir() -> Option<PathBuf> {
    let has_pair = |dir: &Path| {
        dir.join("HunyuanOCR-Q8_0.gguf").is_file()
            && dir.join("mmproj-HunyuanOCR-Q8_0.gguf").is_file()
    };
    if let Ok(env_dir) = std::env::var("FOLIO_OCR_MODEL_DIR") {
        let p = PathBuf::from(env_dir);
        if has_pair(&p) {
            return Some(p);
        }
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(parent) = exe.parent()
    {
        let p = parent.join("ocr").join("hunyuan");
        if has_pair(&p) {
            return Some(p);
        }
    }
    let dev_default = PathBuf::from(r"D:\Models\folio-ocr-bench\hunyuan");
    if has_pair(&dev_default) {
        return Some(dev_default);
    }
    None
}

pub(crate) fn recognize(image: BgraView<'_>, model_dir: &Path) -> Result<String, String> {
    let mut guard = HUNYUAN_ENGINE.lock().unwrap();
    let need_reload = guard
        .as_ref()
        .is_none_or(|eng| eng.model_dir != model_dir);
    if need_reload {
        *guard = None;
        *guard = Some(HunyuanEngine::load(model_dir)?);
    }
    guard.as_mut().unwrap().recognize(image)
}

pub(crate) fn reap_idle(idle_secs: u64) {
    let timeout = Duration::from_secs(if idle_secs == 0 {
        DEFAULT_IDLE_SECS
    } else {
        idle_secs
    });
    if let Ok(mut guard) = HUNYUAN_ENGINE.try_lock()
        && let Some(eng) = guard.as_ref()
        && eng.last_used.elapsed() > timeout
    {
        *guard = None;
    }
}

pub(crate) fn shutdown() {
    if let Ok(mut guard) = HUNYUAN_ENGINE.lock() {
        *guard = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ocr::postprocess::format_ocr_output;

    #[test]
    #[ignore = "requires local HunyuanOCR-Q8_0 GGUF + RTX SM >= 8.0 GPU"]
    fn live_hunyuan_ptx_academic_crops() {
        let model_dir = find_model_dir().expect("HunyuanOCR model dir not found");
        let crops_dir = PathBuf::from(
            std::env::var("FOLIO_OCR_CROPS_DIR").unwrap_or_else(|_| {
                r"C:\Users\12732\.gemini\antigravity\brain\9ae4e07e-a5c0-4165-8afe-b77d8d5ab4e5\scratch\crops".into()
            }),
        );

        let gpu_mem = || -> String {
            std::process::Command::new("nvidia-smi")
                .args(["--query-gpu=memory.used", "--format=csv,noheader,nounits"])
                .output()
                .ok()
                .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
                .unwrap_or_default()
        };

        let vram0 = gpu_mem();
        let t_cold = Instant::now();
        let mut engine = HunyuanEngine::load(&model_dir).expect("load HunyuanEngine failed");
        let cold_ms = t_cold.elapsed().as_secs_f64() * 1000.0;
        let vram1 = gpu_mem();
        println!("=== NATIVE PTX HUNYUANOCR ===");
        println!("Cold load: {cold_ms:.1} ms | VRAM: {vram0} -> {vram1} MiB");

        let mut files: Vec<PathBuf> = std::fs::read_dir(&crops_dir)
            .expect("read crops_dir")
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("png"))
            .collect();
        files.sort();

        for path in files {
            // Decode PNG via tiny built-in raw RGB/RGBA check or dev test helper using python?
            // Actually load raw .bgra companion files written by our test runner, or decode PNG.
            let bgra_path = path.with_extension("bgra");
            if !bgra_path.is_file() {
                continue;
            }
            let raw = std::fs::read(&bgra_path).expect("read bgra");
            let w = u32::from_le_bytes(raw[0..4].try_into().unwrap()) as usize;
            let h = u32::from_le_bytes(raw[4..8].try_into().unwrap()) as usize;
            let pixels = &raw[8..];
            let t0 = Instant::now();
            let (raw_out, [t_pre, t_vit, t_pf, t_dec]) = engine
                .recognize_timed(BgraView {
                    data: pixels,
                    width: w,
                    height: h,
                    stride: w * 4,
                })
                .expect("recognize failed");
            let dt = t0.elapsed().as_secs_f64() * 1000.0;
            let fmt = format_ocr_output(&raw_out);
            println!(
                "\n--- {} ({w}x{h}) total={dt:.1}ms [pre={t_pre:.1} vit={t_vit:.1} prefill={t_pf:.1} decode={t_dec:.1}] | VRAM={} MiB ---\nFORMATTED:\n{fmt}",
                path.file_name().unwrap().to_string_lossy(),
                gpu_mem()
            );
            assert!(!raw_out.trim().is_empty(), "empty OCR output for {:?}", path);
        }
        drop(engine);
        println!("\nVRAM after drop: {} MiB", gpu_mem());
    }
}
