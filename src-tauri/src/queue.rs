//! 큐 유지보수: 이어하기 재조정(reconcile) + MP3 고아 스윕.
//! 정책(AGENTS 설계):
//! - 재시작 시 dispatching 은 1회 재조정(현재는 needs_reconcile 로 표시, M6에서 구드 조회)
//! - extracted 는 MP3 존재·길이 재검증, 실패면 삭제 후 재추출 대기
//! - 고아 스윕: 시작 직후 1회 + 10분 주기, 10분 유예, 재시도 대기 MP3 만 TTL 48시간
//! - 원본 입력 파일은 cache 밖이므로 절대 건드리지 않는다

use std::collections::HashMap;
use std::path::Path;
use std::time::{Duration, SystemTime};

use serde::Serialize;
use tauri::Manager;

use crate::audio;
use crate::config::Paths;
use crate::db::Db;
use crate::ingest;

pub const SWEEP_GRACE: Duration = Duration::from_secs(600);
pub const RETRY_TTL: Duration = Duration::from_secs(48 * 3600);
pub const SWEEP_INTERVAL: Duration = Duration::from_secs(600);

#[derive(Debug, Default, Serialize)]
pub struct SweepSummary {
    pub scanned: usize,
    pub deleted: usize,
    pub kept: usize,
}

#[derive(Debug, Default, Serialize)]
pub struct ReconcileSummary {
    pub checked: usize,
    pub verified: usize,
    pub reextract: usize,
    pub reconciled: usize,
}

#[tauri::command]
pub fn sweep_cache(db: tauri::State<'_, Db>, paths: tauri::State<'_, Paths>) -> Result<SweepSummary, String> {
    Ok(sweep_orphans(&db, &paths, SWEEP_GRACE))
}

#[tauri::command]
pub async fn reconcile_now(
    db: tauri::State<'_, Db>,
    paths: tauri::State<'_, Paths>,
) -> Result<ReconcileSummary, String> {
    Ok(startup_reconcile(&db, &paths).await)
}

pub fn sweep_orphans(db: &Db, paths: &Paths, grace: Duration) -> SweepSummary {
    let mut summary = SweepSummary::default();
    let Ok(entries) = std::fs::read_dir(&paths.cache_dir) else {
        return summary;
    };
    let refs: HashMap<String, String> = db
        .referenced_mp3()
        .unwrap_or_default()
        .into_iter()
        .collect();
    let now = SystemTime::now();

    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = entry.metadata() else { continue };
        if !meta.is_file() {
            continue;
        }
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .unwrap_or_default();
        let is_candidate = ext == "mp3" || ext == "part" || meta.len() == 0;
        if !is_candidate {
            continue;
        }
        summary.scanned += 1;

        let age = meta
            .modified()
            .ok()
            .and_then(|m| now.duration_since(m).ok())
            .unwrap_or_default();
        let key = path.to_string_lossy().to_string();

        let delete = match refs.get(&key) {
            Some(state) => state == "retry_wait" && age > RETRY_TTL,
            None => age > grace,
        };
        if delete {
            if std::fs::remove_file(&path).is_ok() {
                summary.deleted += 1;
            }
        } else {
            summary.kept += 1;
        }
    }
    summary
}

pub async fn startup_reconcile(db: &Db, paths: &Paths) -> ReconcileSummary {
    let ffprobe = paths.ffprobe();
    let mut summary = ReconcileSummary::default();
    let jobs = db.all_jobs_lite().unwrap_or_default();

    for job in jobs {
        summary.checked += 1;
        match job.state.as_str() {
            "dispatching" => {
                // 전송 도중 종료됨. 발송 URL(chat_url)이 남아 있으면 자막 수신(sent)으로
                // 이어가고, 없으면 안전하게 재전송 대기로 되돌린다.
                if job.chat_url.as_deref().map(|u| !u.trim().is_empty()).unwrap_or(false) {
                    let _ = db.set_state(job.id, "sent", "재시작: 전송 확인됨 → 자막 수신 재개");
                } else {
                    let _ = db.set_state(job.id, "retry_wait", "재시작: 전송 미확인 → 재전송 대기");
                }
                summary.reconciled += 1;
            }
            "planned" => {
                // MP3 추출 도중 종료됨 → 다시 추출 대기열로.
                let _ = db.set_state(job.id, "retry_wait", "재시작: 추출 중단 → 재추출 대기");
                summary.reextract += 1;
            }
            "extracted" => {
                let mp3s: Vec<&str> = job
                    .mp3_path
                    .as_deref()
                    .unwrap_or("")
                    .split('|')
                    .filter(|p| !p.is_empty())
                    .collect();
                if mp3s.is_empty() {
                    let _ = db.set_state(job.id, "retry_wait", "이어하기: MP3 참조 없음");
                    summary.reextract += 1;
                    continue;
                }
                let parts = db.parts_for_job(job.id).unwrap_or_default();
                let mut all_ok = true;
                for (i, mp3) in mp3s.iter().enumerate() {
                    let path = Path::new(mp3);
                    let expected = parts.get(i).map(|(_, s, e)| e - s).unwrap_or(0.0);
                    let ok = path.exists()
                        && if expected > 0.0 {
                            audio::verify_mp3(&ffprobe, path, expected).await
                        } else {
                            ingest::probe_duration(&ffprobe, path).await.unwrap_or(0.0) > 0.5
                        };
                    if !ok {
                        let _ = std::fs::remove_file(path);
                        all_ok = false;
                    }
                }
                if all_ok {
                    summary.verified += 1;
                } else {
                    let _ = db.set_state(job.id, "retry_wait", "이어하기: MP3 검증 실패 → 재추출");
                    summary.reextract += 1;
                }
            }
            _ => {}
        }
    }
    summary
}

/// 시작 직후 1회 + 10분 주기 유지보수 루프.
pub fn spawn_maintenance(handle: tauri::AppHandle) {
    tauri::async_runtime::spawn(async move {
        if let (Some(db), Some(paths)) = (handle.try_state::<Db>(), handle.try_state::<Paths>()) {
            let _ = startup_reconcile(&db, &paths).await;
            sweep_orphans(&db, &paths, SWEEP_GRACE);
        }
        loop {
            tokio::time::sleep(SWEEP_INTERVAL).await;
            if let (Some(db), Some(paths)) = (handle.try_state::<Db>(), handle.try_state::<Paths>()) {
                sweep_orphans(&db, &paths, SWEEP_GRACE);
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn constants_match_policy() {
        assert_eq!(SWEEP_GRACE.as_secs(), 600);
        assert_eq!(RETRY_TTL.as_secs(), 48 * 3600);
    }
}
