use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::config::Paths;
use crate::db::Db;
use crate::subs;

/// 수집 대상 미디어 확장자.
pub const MEDIA_EXTS: &[&str] = &[
    "mp4", "mkv", "avi", "mov", "wmv", "flv", "webm", "ts", "m4v", "mpg", "mpeg", "mp3", "wav",
    "m4a", "aac", "flac", "ogg", "opus", "wma",
];

#[derive(Debug, Default, Serialize)]
pub struct IngestSummary {
    pub scanned: usize,
    pub added: usize,
    pub skipped: usize,
    pub errors: Vec<String>,
    /// 세부 정보(길이·기존 자막)를 백그라운드에서 채울 대상 (작업 id, 경로).
    /// UI 에는 보내지 않는다 (등록은 이미 끝났고, 갱신은 queue-changed 이벤트로 반영).
    #[serde(skip)]
    pub added_jobs: Vec<(i64, String)>,
}

#[tauri::command]
pub async fn ingest_paths(
    app: tauri::AppHandle,
    db: tauri::State<'_, Db>,
    input: Vec<String>,
) -> Result<IngestSummary, String> {
    let summary = ingest_impl(&db, input).await;
    // ⚡ 목록 등록은 즉시 끝내고, ffprobe(길이)·기존 자막 탐색은 뒤에서 채운다.
    spawn_detail_fill(&app, summary.added_jobs.clone());
    Ok(summary)
}

/// 파일/폴더를 작업 큐에 즉시 등록한다. 이 함수는 가벼워야 한다:
/// 미디어 목록 수집 + 파일 크기/수정시각만 읽고 DB 에 넣는다.
/// 길이(ffprobe)·기존 자막 탐색은 fill_details 가 백그라운드에서 갱신한다.
pub async fn ingest_impl(db: &Db, input: Vec<String>) -> IngestSummary {
    let mut files: Vec<PathBuf> = Vec::new();
    for raw in input {
        let path = PathBuf::from(&raw);
        if path.is_dir() {
            collect_media(&path, &mut files);
        } else if is_media(&path) {
            files.push(path);
        }
    }
    files.sort();
    files.dedup();

    let mut summary = IngestSummary {
        scanned: files.len(),
        ..Default::default()
    };

    for file in files {
        let meta = match std::fs::metadata(&file) {
            Ok(m) => m,
            Err(e) => {
                summary.errors.push(format!("{}: {e}", file.display()));
                continue;
            }
        };
        let mtime = meta
            .modified()
            .ok()
            .map(|t| chrono::DateTime::<chrono::Utc>::from(t).to_rfc3339());
        let normalized = normalize_path(&file);

        match db.insert_ingested(&normalized, meta.len(), mtime.as_deref(), None, None) {
            Ok(Some(id)) => {
                summary.added += 1;
                summary.added_jobs.push((id, normalized));
            }
            Ok(None) => summary.skipped += 1,
            Err(e) => summary.errors.push(format!("{}: {e}", file.display())),
        }
    }
    summary
}

/// 등록된 작업들의 세부 정보(길이·원본 옆 기존 자막)를 순서대로 채운다.
/// GUI 는 spawn_detail_fill 로 백그라운드에서, CLI 는 직접 호출한다.
pub async fn fill_details(
    db: &Db,
    paths: &Paths,
    jobs: &[(i64, String)],
    mut on_progress: impl FnMut(),
) {
    let ffprobe = paths.ffprobe();
    let mut last_emit = std::time::Instant::now();
    // ⚡ 목록은 최신(높은 id)이 위에 보이므로, 화면 위쪽부터 채워 사용자가 눈으로 보는
    //    파일들의 길이·자막 정보가 먼저 나오게 한다 (역순 순회).
    for (job_id, path) in jobs.iter().rev() {
        let file = Path::new(path);
        let duration = probe_duration(&ffprobe, file).await;
        let existing = subs::find_existing_srt(file);
        let _ = db.update_job_details(
            *job_id,
            duration,
            existing.as_deref().map(|p| p.to_string_lossy()).as_deref(),
        );
        // 목록 새로고침 이벤트는 0.8초에 1회로 제한한다 (수백 개 파일에서 UI 폭주 방지).
        if last_emit.elapsed() >= std::time::Duration::from_millis(800) {
            on_progress();
            last_emit = std::time::Instant::now();
        }
    }
    if !jobs.is_empty() {
        on_progress();
    }
}

/// GUI: 목록은 이미 등록됐으므로 세부 정보만 백그라운드로 채우고 목록 갱신을 알린다.
pub fn spawn_detail_fill(handle: &tauri::AppHandle, jobs: Vec<(i64, String)>) {
    if jobs.is_empty() {
        return;
    }
    let handle = handle.clone();
    tauri::async_runtime::spawn(async move {
        use tauri::Manager;
        let (Some(db), Some(paths)) = (handle.try_state::<Db>(), handle.try_state::<Paths>()) else {
            return;
        };
        fill_details(&db, &paths, &jobs, || {
            use tauri::Emitter;
            let _ = handle.emit("queue-changed", ());
        })
        .await;
    });
}

pub fn is_media(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| MEDIA_EXTS.contains(&e.to_ascii_lowercase().as_str()))
        .unwrap_or(false)
}

fn collect_media(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(read) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in read.flatten() {
        let path = entry.path();
        // 정션/심볼릭 링크는 따라가지 않는다 (무한 재귀·중복 수집 방지)
        let Ok(ft) = entry.file_type() else { continue };
        if ft.is_symlink() {
            continue;
        }
        if ft.is_dir() {
            if is_hidden_or_system(&path) {
                continue;
            }
            collect_media(&path, out);
        } else if is_media(&path) {
            out.push(path);
        }
    }
}

/// 숨김/시스템 폴더($RECYCLE.BIN, System Volume Information 등)는 수집에서 제외한다.
/// 정션·재분석 지점도 함께 제외해 무한 재귀를 막는다.
#[cfg(windows)]
fn is_hidden_or_system(path: &Path) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_HIDDEN: u32 = 0x2;
    const FILE_ATTRIBUTE_SYSTEM: u32 = 0x4;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    std::fs::metadata(path)
        .map(|m| {
            m.file_attributes()
                & (FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM | FILE_ATTRIBUTE_REPARSE_POINT)
                != 0
        })
        .unwrap_or(false)
}

#[cfg(not(windows))]
fn is_hidden_or_system(path: &Path) -> bool {
    path.file_name()
        .and_then(|n| n.to_str())
        .map(|n| n.starts_with('.'))
        .unwrap_or(false)
}

/// Windows canonicalize 는 `\\?\` 접두사를 붙이므로 제거해 사람이 읽는 경로로 통일.
/// ⚠️ UNC(`\\?\UNC\server\share`)는 `\\?\`만 떼면 `UNC\server\share` 로 깨진다 → `\\server\share` 로 복원.
pub fn normalize_path(path: &Path) -> String {
    let abs = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let s = abs.to_string_lossy().to_string();
    if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        return format!(r"\\{rest}");
    }
    s.strip_prefix(r"\\?\").map(str::to_string).unwrap_or(s)
}

pub async fn probe_duration(ffprobe: &Path, file: &Path) -> Option<f64> {
    let out = crate::audio::hidden_cmd(ffprobe)
        .args([
            "-v",
            "error",
            "-show_entries",
            "format=duration",
            "-of",
            "default=noprint_wrappers=1:nokey=1",
        ])
        .arg(file)
        .output()
        .await
        .ok()?;
    if !out.status.success() {
        return None;
    }
    String::from_utf8_lossy(&out.stdout).trim().parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn media_ext_filter() {
        assert!(is_media(Path::new("a.MP4")));
        assert!(is_media(Path::new("a.mp3")));
        assert!(!is_media(Path::new("a.txt")));
        assert!(!is_media(Path::new("a.srt")));
    }

    #[test]
    fn collect_recurses() {
        let dir = std::env::temp_dir().join(format!("nyangsub_ingest_{}", std::process::id()));
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("a.mp4"), b"x").unwrap();
        std::fs::write(dir.join("sub/b.mp3"), b"x").unwrap();
        std::fs::write(dir.join("c.txt"), b"x").unwrap();
        let mut out = Vec::new();
        collect_media(&dir, &mut out);
        assert_eq!(out.len(), 2);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn normalize_restores_unc_prefix() {
        // 존재하지 않는 경로라 canonicalize 는 실패하고 원래 문자열을 그대로 쓴다.
        let p = Path::new(r"\\?\UNC\server\share\movie.mp4");
        assert_eq!(normalize_path(p), r"\\server\share\movie.mp4");
        let local = Path::new(r"\\?\C:\media\a.mp4");
        assert_eq!(normalize_path(local), r"C:\media\a.mp4");
    }
}
