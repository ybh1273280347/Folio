//! PDF and arXiv LaTeX source downloading, magic-byte sniffing, safe tar/gzip extraction,
//! and automatic main `.tex` detection.

use std::{
    fs::{self, File},
    io::{Cursor, Read, Write},
    path::{Component, Path, PathBuf},
    time::Duration,
};

use flate2::read::GzDecoder;
use tar::Archive;

use crate::{
    http::{HttpRequest, HttpTransport},
    model::Paper,
};

const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(90);
const MAX_PDF_BYTES: usize = 120 * 1024 * 1024;
const MAX_EPRINT_BYTES: usize = 150 * 1024 * 1024;
const MAX_UNPACKED_BYTES: u64 = 256 * 1024 * 1024;
const MAX_UNPACKED_FILES: usize = 2000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DownloadedPdf {
    pub path: PathBuf,
    pub bytes: usize,
    pub source_url: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LatexDownloadOutcome {
    /// arXiv only hosts a compiled PDF for this paper (no LaTeX source).
    PdfOnly,
    /// Extracted LaTeX source directory and detected main `.tex` file (relative to `dir`).
    Extracted {
        dir: PathBuf,
        main_tex: Option<PathBuf>,
        file_count: usize,
    },
}

/// Suggest a clean, Windows-safe filename for a paper PDF.
pub fn suggest_pdf_filename(paper: &Paper) -> String {
    let year = paper
        .effective_year()
        .map(|y| y.to_string())
        .unwrap_or_default();
    let author = paper
        .authors
        .first()
        .and_then(|a| {
            let surname = if let Some((last, _)) = a.split_once(',') {
                last.trim()
            } else {
                a.split_whitespace().last().unwrap_or(a)
            };
            let clean = sanitize_slug(surname, 20);
            (!clean.is_empty()).then_some(clean)
        })
        .unwrap_or_default();
    let title_slug = sanitize_slug(&paper.title, 60);

    let mut parts = Vec::new();
    if !year.is_empty() {
        parts.push(year);
    }
    if !author.is_empty() {
        parts.push(author);
    }
    if !title_slug.is_empty() {
        parts.push(title_slug);
    }
    let stem = if !parts.is_empty() {
        parts.join("-")
    } else if let Some(id) = paper.arxiv_id.as_deref() {
        sanitize_slug(id, 40)
    } else {
        "paper".to_owned()
    };
    format!("{stem}.pdf")
}

/// Suggest a Windows-safe directory name for a paper's LaTeX source bundle.
pub fn suggest_latex_dirname(paper: &Paper) -> String {
    let id_part = paper
        .arxiv_id
        .as_deref()
        .map(|id| id.replace('/', "_"))
        .unwrap_or_else(|| "latex".to_owned());
    let slug = sanitize_slug(&paper.title, 42);
    if slug.is_empty() {
        id_part
    } else {
        format!("{id_part}-{slug}")
    }
}

/// Download a paper's PDF into `dest_dir`, validating `%PDF-` magic bytes and writing atomically.
pub fn download_pdf(
    transport: &dyn HttpTransport,
    paper: &Paper,
    dest_dir: &Path,
) -> Result<DownloadedPdf, String> {
    let mut urls = Vec::new();
    if let Some(u) = paper.best_pdf_url() {
        urls.push(u);
    }
    if let Some(oa) = paper
        .open_access_pdf_url
        .as_deref()
        .filter(|s| !s.is_empty())
        && !urls.iter().any(|u| u == oa)
    {
        urls.push(oa.to_owned());
    }
    if urls.is_empty() {
        return Err("该论文暂无可用的 PDF 下载链接".to_owned());
    }

    let mut last_err = String::new();
    for url in urls {
        match transport.send(&HttpRequest {
            method: "GET",
            url: &url,
            headers: &[("Accept", "application/pdf,application/octet-stream,*/*")],
            body: None,
            timeout: DOWNLOAD_TIMEOUT,
            max_response_bytes: MAX_PDF_BYTES,
        }) {
            Ok(resp) if resp.status == 200 => {
                if !looks_like_pdf(&resp.body) {
                    last_err = format!("下载内容不是有效 PDF（{}）", resp.content_type);
                    continue;
                }
                fs::create_dir_all(dest_dir)
                    .map_err(|e| format!("无法创建目标目录 {}: {e}", dest_dir.display()))?;
                let filename = suggest_pdf_filename(paper);
                let target = resolve_unique_file_path(dest_dir, &filename);
                write_atomic(&target, &resp.body)?;
                return Ok(DownloadedPdf {
                    path: target,
                    bytes: resp.body.len(),
                    source_url: resp.final_url,
                });
            }
            Ok(resp) => {
                last_err = format!("PDF 下载返回 HTTP {}", resp.status);
            }
            Err(e) => {
                last_err = format!("PDF 下载失败: {e}");
            }
        }
    }
    Err(last_err)
}

/// Download and safely extract an arXiv paper's LaTeX source bundle into `dest_parent/<dirname>`.
pub fn download_latex_source(
    transport: &dyn HttpTransport,
    paper: &Paper,
    dest_parent: &Path,
) -> Result<LatexDownloadOutcome, String> {
    let Some(arxiv_id) = paper.arxiv_id.as_deref() else {
        return Err("仅 arXiv 论文支持下载 LaTeX 源码".to_owned());
    };
    let url = format!("https://arxiv.org/e-print/{arxiv_id}");
    let resp = transport
        .send(&HttpRequest {
            method: "GET",
            url: &url,
            headers: &[("Accept", "*/*")],
            body: None,
            timeout: DOWNLOAD_TIMEOUT,
            max_response_bytes: MAX_EPRINT_BYTES,
        })
        .map_err(|e| format!("LaTeX 源码下载失败: {e}"))?;

    if resp.status != 200 {
        return Err(format!("arXiv e-print 返回 HTTP {}", resp.status));
    }

    if looks_like_pdf(&resp.body) {
        return Ok(LatexDownloadOutcome::PdfOnly);
    }

    // Decompress outer gzip layer if present (WinHTTP may or may not have auto-decompressed it).
    let payload = if is_gzip(&resp.body) {
        decompress_gzip_bounded(&resp.body, MAX_UNPACKED_BYTES)?
    } else {
        resp.body
    };

    if looks_like_pdf(&payload) {
        return Ok(LatexDownloadOutcome::PdfOnly);
    }

    if looks_like_html(&payload) {
        return Err("arXiv 返回了网页而非 LaTeX 源码包，请稍后重试".to_owned());
    }

    fs::create_dir_all(dest_parent)
        .map_err(|e| format!("无法创建目标目录 {}: {e}", dest_parent.display()))?;
    let target_dir = resolve_unique_dir_path(dest_parent, &suggest_latex_dirname(paper));
    fs::create_dir_all(&target_dir)
        .map_err(|e| format!("无法创建源码目录 {}: {e}", target_dir.display()))?;

    let file_count = if looks_like_tar(&payload) {
        match unpack_tar_safely(&payload, &target_dir) {
            Ok(n) if n > 0 => n,
            Ok(_) => {
                let _ = fs::remove_dir_all(&target_dir);
                return Err("源码压缩包中未包含有效文件".to_owned());
            }
            Err(e) => {
                let _ = fs::remove_dir_all(&target_dir);
                return Err(e);
            }
        }
    } else {
        // Single-file .tex submission.
        let safe_id = arxiv_id.replace('/', "_");
        let single_tex = target_dir.join(format!("{safe_id}.tex"));
        write_atomic(&single_tex, &payload)?;
        1
    };

    let main_tex = detect_main_tex(&target_dir);
    Ok(LatexDownloadOutcome::Extracted {
        dir: target_dir,
        main_tex,
        file_count,
    })
}

/// Detect the main `.tex` entry file inside an extracted LaTeX directory.
pub fn detect_main_tex(root: &Path) -> Option<PathBuf> {
    let mut tex_files = Vec::new();
    collect_tex_files(root, root, 0, &mut tex_files);
    if tex_files.is_empty() {
        return None;
    }

    let mut best: Option<(i32, PathBuf)> = None;
    for rel in tex_files {
        let full = root.join(&rel);
        let depth = rel.components().count() as i32;
        let name_lower = rel
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();

        let mut score = 0i32;
        if depth == 1 {
            score += 40;
        } else {
            score -= depth * 10;
        }
        if matches!(
            name_lower.as_str(),
            "main.tex" | "paper.tex" | "ms.tex" | "root.tex" | "article.tex"
        ) {
            score += 35;
        }

        if let Ok(bytes) = read_prefix(&full, 16 * 1024) {
            let text = String::from_utf8_lossy(&bytes);
            if text.contains("\\documentclass") {
                score += 100;
            }
            if text.contains("\\begin{document}") {
                score += 50;
            }
        }

        match &best {
            Some((best_score, best_path))
                if *best_score > score || (*best_score == score && best_path <= &rel) => {}
            _ => best = Some((score, rel)),
        }
    }

    best.map(|(_, rel)| root.join(rel))
}

fn collect_tex_files(root: &Path, dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    if depth > 4 {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_tex_files(root, &path, depth + 1, out);
        } else if path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("tex"))
            && let Ok(rel) = path.strip_prefix(root)
        {
            out.push(rel.to_path_buf());
        }
    }
}

fn read_prefix(path: &Path, max_bytes: usize) -> std::io::Result<Vec<u8>> {
    let mut f = File::open(path)?;
    let mut buf = vec![0u8; max_bytes];
    let n = f.read(&mut buf)?;
    buf.truncate(n);
    Ok(buf)
}

fn unpack_tar_safely(tar_bytes: &[u8], dest_dir: &Path) -> Result<usize, String> {
    let mut archive = Archive::new(Cursor::new(tar_bytes));
    let entries = archive
        .entries()
        .map_err(|e| format!("无法读取 tar 归档: {e}"))?;

    let mut total_bytes = 0u64;
    let mut file_count = 0usize;

    for entry_res in entries {
        let mut entry = entry_res.map_err(|e| format!("损坏的 tar 条目: {e}"))?;
        let entry_type = entry.header().entry_type();
        // Skip symlinks, hardlinks, device nodes, and non-regular entries for safety.
        if entry_type.is_symlink() || entry_type.is_hard_link() {
            continue;
        }
        let raw_path = entry
            .path()
            .map_err(|e| format!("无效的归档路径: {e}"))?;
        let Some(safe_rel) = sanitize_archive_rel_path(&raw_path) else {
            continue;
        };
        let target = dest_dir.join(&safe_rel);
        if entry_type.is_dir() {
            fs::create_dir_all(&target)
                .map_err(|e| format!("创建目录失败 {}: {e}", target.display()))?;
            continue;
        }
        if !entry_type.is_file() {
            continue;
        }

        file_count += 1;
        if file_count > MAX_UNPACKED_FILES {
            return Err("源码包文件数超过安全上限".to_owned());
        }
        let size = entry.header().size().unwrap_or(0);
        total_bytes = total_bytes.saturating_add(size);
        if total_bytes > MAX_UNPACKED_BYTES {
            return Err("源码包解压体积超过安全上限".to_owned());
        }
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("创建父目录失败 {}: {e}", parent.display()))?;
        }
        let mut out_file = File::create(&target)
            .map_err(|e| format!("写入文件失败 {}: {e}", target.display()))?;
        std::io::copy(&mut entry, &mut out_file)
            .map_err(|e| format!("解压文件失败 {}: {e}", target.display()))?;
    }

    Ok(file_count)
}

fn sanitize_archive_rel_path(path: &Path) -> Option<PathBuf> {
    let mut clean = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::Normal(part) => {
                let s = part.to_string_lossy();
                if s.is_empty() || s.contains('\0') {
                    return None;
                }
                clean.push(part);
            }
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    (!clean.as_os_str().is_empty()).then_some(clean)
}

fn is_gzip(bytes: &[u8]) -> bool {
    bytes.len() >= 2 && bytes[0] == 0x1f && bytes[1] == 0x8b
}

fn looks_like_pdf(bytes: &[u8]) -> bool {
    let window = &bytes[..bytes.len().min(1024)];
    window.windows(5).any(|w| w == b"%PDF-")
}

fn looks_like_html(bytes: &[u8]) -> bool {
    let prefix = std::str::from_utf8(&bytes[..bytes.len().min(512)])
        .unwrap_or("")
        .trim_start()
        .to_ascii_lowercase();
    prefix.starts_with("<!doctype html") || prefix.starts_with("<html")
}

fn looks_like_tar(bytes: &[u8]) -> bool {
    if bytes.len() < 512 {
        return false;
    }
    // Standard POSIX ustar or GNU tar magic at offset 257.
    if &bytes[257..262] == b"ustar" {
        return true;
    }
    // Fallback: verify tar header checksum for legacy v7 archives.
    let mut archive = Archive::new(Cursor::new(bytes));
    archive
        .entries()
        .ok()
        .and_then(|mut it| it.next())
        .is_some_and(|e| e.is_ok())
}

fn decompress_gzip_bounded(input: &[u8], max_bytes: u64) -> Result<Vec<u8>, String> {
    let decoder = GzDecoder::new(Cursor::new(input));
    let mut limited = decoder.take(max_bytes + 1);
    let mut out = Vec::new();
    limited
        .read_to_end(&mut out)
        .map_err(|e| format!("gzip 解压失败: {e}"))?;
    if out.len() as u64 > max_bytes {
        return Err("gzip 解压体积超过安全上限".to_owned());
    }
    Ok(out)
}

fn sanitize_slug(raw: &str, max_len: usize) -> String {
    let mut out = String::new();
    let mut last_sep = false;
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch);
            last_sep = false;
        } else if !out.is_empty() && !last_sep {
            out.push('_');
            last_sep = true;
        }
        if out.len() >= max_len {
            break;
        }
    }
    out.trim_end_matches('_').to_owned()
}

fn resolve_unique_file_path(dir: &Path, filename: &str) -> PathBuf {
    let candidate = dir.join(filename);
    if !candidate.exists() {
        return candidate;
    }
    let stem = Path::new(filename)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("paper");
    let ext = Path::new(filename)
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("pdf");
    for i in 2..=999 {
        let next = dir.join(format!("{stem}-{i}.{ext}"));
        if !next.exists() {
            return next;
        }
    }
    dir.join(format!("{stem}-{}.{}", crate::store::unix_now(), ext))
}

fn resolve_unique_dir_path(parent: &Path, name: &str) -> PathBuf {
    let candidate = parent.join(name);
    if !candidate.exists() {
        return candidate;
    }
    for i in 2..=999 {
        let next = parent.join(format!("{name}-{i}"));
        if !next.exists() {
            return next;
        }
    }
    parent.join(format!("{name}-{}", crate::store::unix_now()))
}

fn write_atomic(target: &Path, bytes: &[u8]) -> Result<(), String> {
    let tmp = target.with_extension("folio_dl_tmp");
    let mut file =
        File::create(&tmp).map_err(|e| format!("无法创建临时文件 {}: {e}", tmp.display()))?;
    file.write_all(bytes)
        .map_err(|e| format!("写入文件失败 {}: {e}", tmp.display()))?;
    file.flush().map_err(|e| e.to_string())?;
    drop(file);
    fs::rename(&tmp, target).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("保存文件失败 {}: {e}", target.display())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::{HttpError, HttpResponse};
    use flate2::{Compression, write::GzEncoder};
    use tempfile::tempdir;

    struct StaticTransport {
        body: Vec<u8>,
        content_type: &'static str,
    }

    impl HttpTransport for StaticTransport {
        fn send(&self, req: &HttpRequest<'_>) -> Result<HttpResponse, HttpError> {
            Ok(HttpResponse {
                status: 200,
                final_url: req.url.to_owned(),
                content_type: self.content_type.to_owned(),
                body: self.body.clone(),
            })
        }
    }

    #[test]
    fn downloads_pdf_and_validates_magic() {
        let dir = tempdir().unwrap();
        let paper = Paper {
            paper_key: "arxiv:1706.03762".into(),
            arxiv_id: Some("1706.03762".into()),
            title: "Attention Is All You Need".into(),
            authors: vec!["Ashish Vaswani".into()],
            year: Some(2017),
            ..Default::default()
        };
        let transport = StaticTransport {
            body: b"%PDF-1.5\n%fake pdf content".to_vec(),
            content_type: "application/pdf",
        };
        let res = download_pdf(&transport, &paper, dir.path()).unwrap();
        assert!(res.path.is_file());
        assert!(
            res.path
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("2017-Vaswani-Attention")
        );
    }

    #[test]
    fn detects_pdf_only_eprint_and_unpacks_tar_gz_safely() {
        let dir = tempdir().unwrap();
        let paper = Paper {
            paper_key: "arxiv:1706.03762".into(),
            arxiv_id: Some("1706.03762".into()),
            title: "Attention Is All You Need".into(),
            ..Default::default()
        };

        // 1. PDF-only e-print
        let pdf_only_t = StaticTransport {
            body: b"%PDF-1.4\ncompiled only".to_vec(),
            content_type: "application/pdf",
        };
        assert_eq!(
            download_latex_source(&pdf_only_t, &paper, dir.path()).unwrap(),
            LatexDownloadOutcome::PdfOnly
        );

        // 2. .tar.gz bundle with main.tex + helper chapter
        let mut tar_buf = Vec::new();
        {
            let mut builder = tar::Builder::new(&mut tar_buf);
            let main_bytes = b"\\documentclass{article}\n\\begin{document}\nHello\n\\end{document}\n";
            let mut h1 = tar::Header::new_gnu();
            h1.set_size(main_bytes.len() as u64);
            h1.set_mode(0o644);
            h1.set_cksum();
            builder.append_data(&mut h1, "paper.tex", &main_bytes[..]).unwrap();

            let intro_bytes = b"\\section{Intro}\n";
            let mut h2 = tar::Header::new_gnu();
            h2.set_size(intro_bytes.len() as u64);
            h2.set_mode(0o644);
            h2.set_cksum();
            builder
                .append_data(&mut h2, "sections/intro.tex", &intro_bytes[..])
                .unwrap();
            builder.finish().unwrap();
        }
        let mut gz_encoder = GzEncoder::new(Vec::new(), Compression::fast());
        gz_encoder.write_all(&tar_buf).unwrap();
        let gz_bytes = gz_encoder.finish().unwrap();

        let tar_t = StaticTransport {
            body: gz_bytes,
            content_type: "application/x-eprint-tar",
        };
        let out = download_latex_source(&tar_t, &paper, dir.path()).unwrap();
        match out {
            LatexDownloadOutcome::Extracted {
                dir: out_dir,
                main_tex,
                file_count,
            } => {
                assert_eq!(file_count, 2);
                assert_eq!(main_tex, Some(out_dir.join("paper.tex")));
                assert!(out_dir.join("sections/intro.tex").is_file());
            }
            LatexDownloadOutcome::PdfOnly => panic!("expected Extracted"),
        }
    }
}
