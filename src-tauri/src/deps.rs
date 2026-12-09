//! 필수 외부 도구(rclone · ffmpeg · ffprobe) 자동 준비.
//! exe 하나만 배포해도 첫 실행 시 bin 폴더로 내려받아 바로 쓸 수 있게 한다.
//! - 탐색 순서: `%LOCALAPPDATA%\NyangSub\bin` → PATH
//! - 다운로드: rclone 공식 배포 zip · ffmpeg essentials 빌드 zip
//! - 압축 해제: Windows 내장 tar (실패 시 PowerShell Expand-Archive)
//!
//! [규칙] AGENTS.md §공개/비공개 배포 경계: 이 파일은 서버/계정 정보를 담지 않는다.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use serde::Serialize;

use crate::config::Paths;

static RUNNING: AtomicBool = AtomicBool::new(false);

const RCLONE_URL: &str = "https://downloads.rclone.org/rclone-current-windows-amd64.zip";
const FFMPEG_URL: &str = "https://www.gyan.dev/ffmpeg/builds/ffmpeg-release-essentials.zip";

#[derive(Debug, Default, Serialize)]
pub struct DepsReport {
    pub missing: Vec<String>,
    pub installed: Vec<String>,
    pub failed: Vec<String>,
    pub message: String,
}

/// bin 폴더 → PATH 순으로 실행 파일을 찾는다.
pub fn find_tool(paths: &Paths, name: &str) -> Option<PathBuf> {
    let local = paths.bin_dir.join(format!("{name}.exe"));
    if local.is_file() {
        return Some(local);
    }
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        let p = dir.join(format!("{name}.exe"));
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

/// 빠진 도구가 있으면 내려받아 bin 폴더에 둔다. 중복 실행은 무시한다.
pub fn ensure_all(paths: &Paths) -> DepsReport {
    if RUNNING.swap(true, Ordering::SeqCst) {
        return DepsReport {
            message: "이미 필수 도구를 준비하는 중입니다".to_string(),
            ..Default::default()
        };
    }
    let mut report = DepsReport::default();
    if let Err(e) = ensure_inner(paths, &mut report) {
        report.failed.push(e.to_string());
        report.message = format!("필수 도구 준비 실패: {}", report.failed.join(" / "));
    }
    RUNNING.store(false, Ordering::SeqCst);
    report
}

fn ensure_inner(paths: &Paths, report: &mut DepsReport) -> anyhow::Result<()> {
    let need_rclone = find_tool(paths, "rclone").is_none();
    let need_ffmpeg = find_tool(paths, "ffmpeg").is_none() || find_tool(paths, "ffprobe").is_none();
    if need_rclone {
        report.missing.push("rclone".to_string());
    }
    if need_ffmpeg {
        report.missing.push("ffmpeg".to_string());
    }
    if report.missing.is_empty() {
        report.message = "필수 도구가 모두 준비되어 있습니다".to_string();
        return Ok(());
    }

    std::fs::create_dir_all(&paths.bin_dir)?;
    let tmp = paths.cache_dir.join("deps");
    std::fs::create_dir_all(&tmp)?;

    if need_rclone {
        match install_from_zip(RCLONE_URL, &tmp, &paths.bin_dir, &["rclone"]) {
            Ok(v) => report.installed.extend(v),
            Err(e) => report.failed.push(format!("rclone: {e}")),
        }
    }
    if need_ffmpeg {
        match install_from_zip(FFMPEG_URL, &tmp, &paths.bin_dir, &["ffmpeg", "ffprobe"]) {
            Ok(v) => report.installed.extend(v),
            Err(e) => report.failed.push(format!("ffmpeg: {e}")),
        }
    }
    let _ = std::fs::remove_dir_all(&tmp);

    report.message = if !report.failed.is_empty() {
        format!("필수 도구 설치 실패: {}", report.failed.join(" / "))
    } else if !report.installed.is_empty() {
        format!("필수 도구 설치 완료: {}", report.installed.join(", "))
    } else {
        "필수 도구 준비 완료".to_string()
    };
    Ok(())
}

fn install_from_zip(
    url: &str,
    tmp: &Path,
    bin: &Path,
    wanted: &[&str],
) -> anyhow::Result<Vec<String>> {
    let zip = tmp.join(format!("{}.zip", wanted[0]));
    let resp = ureq::get(url)
        .call()
        .map_err(|e| anyhow::anyhow!("다운로드 실패({url}): {e}"))?;
    let mut reader = resp.into_reader();
    let mut file = std::fs::File::create(&zip)?;
    std::io::copy(&mut reader, &mut file)?;
    drop(file);

    let dir = tmp.join(format!("{}-extract", wanted[0]));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir)?;
    extract_zip(&zip, &dir)?;

    let mut out = Vec::new();
    for name in wanted {
        let exe = format!("{name}.exe");
        let found = find_file(&dir, &exe)
            .ok_or_else(|| anyhow::anyhow!("압축 안에 {exe} 가 없습니다"))?;
        std::fs::copy(&found, bin.join(&exe))?;
        out.push((*name).to_string());
    }
    let _ = std::fs::remove_file(&zip);
    let _ = std::fs::remove_dir_all(&dir);
    Ok(out)
}

#[cfg(windows)]
fn extract_zip(zip: &Path, dest: &Path) -> anyhow::Result<()> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    // Windows 10 1803+ 내장 bsdtar
    let status = std::process::Command::new("tar")
        .arg("-xf")
        .arg(zip)
        .arg("-C")
        .arg(dest)
        .creation_flags(CREATE_NO_WINDOW)
        .status();
    if matches!(status, Ok(s) if s.success()) {
        return Ok(());
    }

    // 구형 Windows 폴백
    let ps = format!(
        "Expand-Archive -LiteralPath '{}' -DestinationPath '{}' -Force",
        zip.display(),
        dest.display()
    );
    let out = std::process::Command::new("powershell")
        .args(["-NoProfile", "-Command", &ps])
        .creation_flags(CREATE_NO_WINDOW)
        .output()?;
    if out.status.success() {
        Ok(())
    } else {
        anyhow::bail!("압축 해제 실패: {}", String::from_utf8_lossy(&out.stderr).trim())
    }
}

#[cfg(not(windows))]
fn extract_zip(_zip: &Path, _dest: &Path) -> anyhow::Result<()> {
    anyhow::bail!("이 기능은 Windows 전용입니다")
}

/// 디렉터리를 재귀 탐색해 이름이 일치하는 파일을 찾는다.
fn find_file(dir: &Path, name: &str) -> Option<PathBuf> {
    let entries = std::fs::read_dir(dir).ok()?;
    let mut subdirs = Vec::new();
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_file() {
            let hit = p
                .file_name()
                .and_then(|n| n.to_str())
                .map(|n| n.eq_ignore_ascii_case(name))
                .unwrap_or(false);
            if hit {
                return Some(p);
            }
        } else if p.is_dir() {
            subdirs.push(p);
        }
    }
    subdirs.iter().find_map(|d| find_file(d, name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_nested_exe() {
        let dir = std::env::temp_dir().join(format!("nyangsub_deps_{}", std::process::id()));
        let nested = dir.join("a").join("bin");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::write(nested.join("ffmpeg.exe"), b"x").unwrap();
        assert_eq!(find_file(&dir, "ffmpeg.exe"), Some(nested.join("ffmpeg.exe")));
        assert!(find_file(&dir, "rclone.exe").is_none());
        std::fs::remove_dir_all(&dir).ok();
    }
}
