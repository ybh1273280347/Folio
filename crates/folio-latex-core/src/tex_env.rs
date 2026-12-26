//! TeX distribution discovery and subprocess helper utilities.
//!
//! Adapted from Lattice (`src-tauri/lattice-core`, Apache-2.0) with Windows-first
//! TeX Live / MiKTeX / TinyTeX detection and hidden console window flags.

use std::path::{Path, PathBuf};
use std::process::Command;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TexDistribution {
    TexLive,
    Miktex,
    TinyTex,
    MacTex,
}

impl TexDistribution {
    pub fn name(self) -> &'static str {
        match self {
            Self::TexLive => "TeX Live",
            Self::Miktex => "MiKTeX",
            Self::TinyTex => "TinyTeX",
            Self::MacTex => "MacTeX",
        }
    }

    pub fn package_manager(self) -> &'static str {
        match self {
            Self::Miktex => "MiKTeX Console / mpm",
            Self::TexLive | Self::TinyTex | Self::MacTex => "tlmgr",
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct TexEnvironment {
    pub distribution: Option<TexDistribution>,
    pub latexmk: Option<PathBuf>,
    pub synctex: Option<PathBuf>,
    pub xelatex: Option<PathBuf>,
    pub pdflatex: Option<PathBuf>,
    pub lualatex: Option<PathBuf>,
    pub kpsewhich: Option<PathBuf>,
    pub perl: Option<PathBuf>,
    pub texlab: Option<PathBuf>,
    pub texcount: Option<PathBuf>,
    pub latexindent: Option<PathBuf>,
    pub latexdiff: Option<PathBuf>,
}

impl TexEnvironment {
    pub fn probe() -> Self {
        let latexmk = find_executable("latexmk");
        let synctex = find_executable("synctex");
        let xelatex = find_executable("xelatex");
        let pdflatex = find_executable("pdflatex");
        let lualatex = find_executable("lualatex");
        let kpsewhich = find_executable("kpsewhich");
        let perl = find_executable("perl");
        let texlab = find_executable("texlab");
        let texcount = find_executable("texcount");
        let latexindent = find_executable("latexindent");
        let latexdiff = find_executable("latexdiff");
        let distribution = [&latexmk, &pdflatex, &xelatex, &kpsewhich]
            .into_iter()
            .flatten()
            .find_map(|p| classify_distribution(p));
        Self {
            distribution,
            latexmk,
            synctex,
            xelatex,
            pdflatex,
            lualatex,
            kpsewhich,
            perl,
            texlab,
            texcount,
            latexindent,
            latexdiff,
        }
    }
}

/// Build a `Command` for a TeX tool with hidden console window on Windows and
/// resolved path when outside default `PATH`.
pub fn command(program: &str) -> Command {
    let resolved = find_executable(program);
    let mut cmd = match resolved {
        Some(path) => Command::new(path),
        None => Command::new(program),
    };
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd
}

pub fn available(program: &str) -> bool {
    find_executable(program).is_some()
}

pub fn detect_distribution() -> Option<TexDistribution> {
    ["latexmk", "pdflatex", "xelatex", "kpsewhich"]
        .into_iter()
        .filter_map(find_executable)
        .find_map(|path| classify_distribution(&path))
}

/// Check whether a TeX file (e.g. `ctex.sty`) is installed via `kpsewhich`.
pub fn kpsewhich_exists(tex_file: &str) -> bool {
    let Ok(output) = command("kpsewhich").arg(tex_file).output() else {
        return false;
    };
    output.status.success() && !String::from_utf8_lossy(&output.stdout).trim().is_empty()
}

pub fn classify_distribution(executable: &Path) -> Option<TexDistribution> {
    let lower = executable.to_string_lossy().to_ascii_lowercase();
    if lower.contains("miktex") {
        Some(TexDistribution::Miktex)
    } else if lower.contains("tinytex") {
        Some(TexDistribution::TinyTex)
    } else if lower.contains("/library/tex") {
        Some(TexDistribution::MacTex)
    } else if lower.contains("texlive") {
        Some(TexDistribution::TexLive)
    } else {
        None
    }
}

pub fn find_executable(program: &str) -> Option<PathBuf> {
    let mut search_dirs: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|paths| std::env::split_paths(&paths).collect())
        .unwrap_or_default();
    search_dirs.extend(extra_tex_bin_dirs());

    let candidates = executable_names(program);
    for dir in search_dirs {
        for name in &candidates {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

fn executable_names(program: &str) -> Vec<String> {
    #[cfg(windows)]
    {
        if program.contains('.') {
            vec![program.to_string()]
        } else {
            vec![
                format!("{program}.exe"),
                format!("{program}.cmd"),
                format!("{program}.bat"),
                program.to_string(),
            ]
        }
    }
    #[cfg(not(windows))]
    {
        vec![program.to_string()]
    }
}

fn extra_tex_bin_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    #[cfg(windows)]
    {
        // Common TeX Live installations on Windows (newest years first).
        for drive in ["C:", "D:"] {
            for year in (2020..=2028).rev() {
                dirs.push(PathBuf::from(format!(
                    r"{drive}\texlive\{year}\bin\windows"
                )));
                dirs.push(PathBuf::from(format!(
                    r"{drive}\texlive\{year}\bin\win32"
                )));
            }
        }
        // MiKTeX per-user and system-wide installations.
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            let local = PathBuf::from(local);
            dirs.push(local.join(r"Programs\MiKTeX\miktex\bin\x64"));
            dirs.push(local.join(r"Programs\MiKTeX\miktex\bin"));
        }
        if let Some(appdata) = std::env::var_os("APPDATA") {
            let appdata = PathBuf::from(appdata);
            dirs.push(appdata.join(r"TinyTeX\bin\windows"));
            dirs.push(appdata.join(r"TinyTeX\bin\win32"));
        }
        dirs.push(PathBuf::from(r"C:\Program Files\MiKTeX\miktex\bin\x64"));
        dirs.push(PathBuf::from(r"C:\Strawberry\perl\bin"));
    }
    #[cfg(target_os = "macos")]
    {
        dirs.push(PathBuf::from("/Library/TeX/texbin"));
        dirs.push(PathBuf::from("/opt/homebrew/bin"));
        dirs.push(PathBuf::from("/usr/local/bin"));
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        dirs.push(PathBuf::from("/usr/local/bin"));
        dirs.push(PathBuf::from("/usr/bin"));
    }
    dirs
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_common_windows_tex_paths() {
        assert_eq!(
            classify_distribution(Path::new(r"C:\texlive\2025\bin\windows\latexmk.exe")),
            Some(TexDistribution::TexLive)
        );
        assert_eq!(
            classify_distribution(Path::new(
                r"C:\Users\me\AppData\Local\Programs\MiKTeX\miktex\bin\x64\pdflatex.exe"
            )),
            Some(TexDistribution::Miktex)
        );
        assert_eq!(
            classify_distribution(Path::new(
                r"C:\Users\me\AppData\Roaming\TinyTeX\bin\windows\latexmk.exe"
            )),
            Some(TexDistribution::TinyTex)
        );
    }
}
