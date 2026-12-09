//! 오디오 계획·추출·검증.
//! 정책은 기존 spark_split.py 실측 설정을 따른다:
//! - 3시간 초과 → 미드포인트 ±90초(2차 ±180초) VAD 무음 2분할
//! - 6시간 초과 → 차단
//! - 64k MP3(24kHz, 메타데이터 제거), 길이 오차 허용 2% 또는 10초

use std::path::Path;

#[cfg(windows)]
use std::os::windows::process::CommandExt as _;

/// Windows 에서 ffmpeg/ffprobe 백그라운드 실행 시 콘솔 창이 뜨지 않게 한다.
/// CREATE_NO_WINDOW = 0x08000000
#[allow(dead_code)]
pub(crate) fn hidden_cmd(program: &Path) -> tokio::process::Command {
    let mut cmd = tokio::process::Command::new(program);
    #[cfg(windows)]
    cmd.as_std_mut().creation_flags(0x08000000);
    cmd
}

use serde::Serialize;

use crate::alias;
use crate::config::Paths;
use crate::db::Db;

pub const SPLIT_THRESHOLD_SEC: f64 = 3.0 * 3600.0;
pub const MAX_SOURCE_SEC: f64 = 6.0 * 3600.0;
pub const VAD_WINDOW_SEC: f64 = 90.0;
pub const VAD_MIN_SILENCE: f64 = 0.8;
pub const VAD_NOISE: &str = "-35dB";
pub const TOL_PCT: f64 = 0.02;
pub const TOL_ABS: f64 = 10.0;

#[derive(Debug, Default, Serialize)]
pub struct PrepareSummary {
    pub jobs: usize,
    pub extracted: usize,
    pub reused_parts: usize,
    pub blocked: usize,
    pub failed: usize,
}

#[tauri::command]
pub async fn prepare_jobs(
    db: tauri::State<'_, Db>,
    paths: tauri::State<'_, Paths>,
) -> Result<PrepareSummary, String> {
    Ok(prepare_impl(&db, &paths).await)
}

/// 선택한 작업 1건만 MP3 추출한다 (자막 만들기에서 자동 호출).
#[tauri::command]
pub async fn prepare_job(
    job_id: i64,
    db: tauri::State<'_, Db>,
    paths: tauri::State<'_, Paths>,
) -> Result<PrepareSummary, String> {
    Ok(prepare_impl_filtered(&db, &paths, Some(&[job_id])).await)
}

pub async fn prepare_impl(db: &Db, paths: &Paths) -> PrepareSummary {
    prepare_impl_filtered(db, paths, None).await
}

async fn prepare_impl_filtered(db: &Db, paths: &Paths, only_ids: Option<&[i64]>) -> PrepareSummary {
    let ffmpeg = paths.ffmpeg();
    let ffprobe = paths.ffprobe();
    let salt = match db.get_setting("alias_salt") {
        Ok(Some(s)) => s,
        _ => {
            let s = alias::new_salt();
            let _ = db.set_setting("alias_salt", &s);
            s
        }
    };

    let jobs = match only_ids {
        // 특정 작업만: state 와 무관하게 id 로 직접 읽는다 (방금 '작업중'으로 올렸어도 처리).
        Some(ids) => {
            let mut v = Vec::new();
            for id in ids {
                if let Ok(Some(j)) = db.job_for_prepare(*id) {
                    v.push(j);
                }
            }
            v
        }
        None => match db.jobs_to_prepare() {
            Ok(j) => j,
            Err(_) => return PrepareSummary::default(),
        },
    };
    let jobs: Vec<_> = jobs
        .into_iter()
        .filter(|j| only_ids.map_or(true, |ids| ids.contains(&j.id)))
        .collect();
    let mut summary = PrepareSummary {
        jobs: jobs.len(),
        ..Default::default()
    };

    for job in jobs {
        let source = Path::new(&job.path);
        let duration = match job.duration.filter(|d| *d > 0.0) {
            Some(d) => d,
            None => match crate::ingest::probe_duration(&ffprobe, source).await {
                Some(d) => d,
                None => {
                    let _ = db.mark_retry(job.id, "길이 판독 불가");
                    summary.failed += 1;
                    continue;
                }
            },
        };

        if duration > MAX_SOURCE_SEC {
            let _ = db.mark_blocked(job.id, "6시간 초과 — 분할 불가");
            summary.blocked += 1;
            continue;
        }

        let alias_stem = alias::make_alias(&salt, &job.path);
        let cut = if duration > SPLIT_THRESHOLD_SEC {
            find_vad_cut(&ffmpeg, source, duration).await
        } else {
            0.0
        };
        let parts = plan_parts(duration, cut);
        let _ = db.mark_planned(job.id, parts.len() as i64);
        let _ = db.replace_parts(job.id, &parts);

        let mut mp3_paths: Vec<String> = Vec::new();
        let mut ok = true;
        for (no, start, end) in &parts {
            let file_name = if parts.len() == 1 {
                format!("{alias_stem}.mp3")
            } else {
                format!("{alias_stem}__p{no}.mp3")
            };
            let out = paths.cache_dir.join(file_name);
            let expected = end - start;

            let reused = out.exists() && verify_mp3(&ffprobe, &out, expected).await;
            if reused {
                summary.reused_parts += 1;
            } else {
                let _ = std::fs::remove_file(&out);
                if let Err(e) = extract_part(&ffmpeg, source, &out, *start, *end, duration).await {
                    let _ = db.mark_retry(job.id, &format!("추출 실패: {e}"));
                    ok = false;
                    break;
                }
                if !verify_mp3(&ffprobe, &out, expected).await {
                    let _ = std::fs::remove_file(&out);
                    let _ = db.mark_retry(job.id, "추출 후 길이 검증 실패");
                    ok = false;
                    break;
                }
            }
            let _ = db.mark_part_extracted(job.id, *no, &out.to_string_lossy());
            mp3_paths.push(out.to_string_lossy().to_string());
        }

        if ok {
            let _ = db.mark_extracted(job.id, &alias_stem, &mp3_paths.join("|"));
            summary.extracted += 1;
        } else {
            summary.failed += 1;
        }
    }
    summary
}

/// 파트 계획. 3시간 초과면 cut 기준 2파트.
pub fn plan_parts(duration: f64, cut: f64) -> Vec<(i64, f64, f64)> {
    if duration > SPLIT_THRESHOLD_SEC && cut > 0.0 && cut < duration {
        let cut = cut.clamp(0.001, duration - 0.001);
        vec![(1, 0.0, cut), (2, cut, duration)]
    } else {
        vec![(1, 0.0, duration)]
    }
}

pub fn within_tolerance(expected: f64, actual: f64) -> bool {
    actual > 0.5 && (actual - expected).abs() <= (expected * TOL_PCT).max(TOL_ABS)
}

pub async fn verify_mp3(ffprobe: &Path, path: &Path, expected: f64) -> bool {
    match crate::ingest::probe_duration(ffprobe, path).await {
        Some(sec) => within_tolerance(expected, sec),
        None => false,
    }
}

/// volumedetect 로 실제 평균 음량(mean_volume)을 읽는다. (음량 증폭/BGM 영상 대응)
pub async fn mean_volume(ffmpeg: &Path, file: &Path) -> Option<f64> {
    let out = hidden_cmd(ffmpeg)
        .args(["-nostats", "-i"])
        .arg(file)
        .args(["-vn", "-af", "volumedetect", "-f", "null", "-"])
        .output()
        .await
        .ok()?;
    let stderr = String::from_utf8_lossy(&out.stderr);
    let line = stderr.lines().find(|l| l.contains("mean_volume:"))?;
    let idx = line.find("mean_volume:")? + "mean_volume:".len();
    line[idx..].trim().split_whitespace().next()?.parse::<f64>().ok()
}

/// mean_volume 기준 무음 임계값 후보 (가까운 것부터).
/// 고정 dB 는 증폭된 음원에서 무음을 0건으로 놓치므로 실제 레벨에서 출발한다.
pub fn noise_candidates(mean: f64) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for delta in [10.0_f64, 6.0, 3.0, 1.0] {
        let t = (mean - delta).clamp(-50.0, -12.0);
        let s = format!("{t:.0}dB");
        if !out.contains(&s) {
            out.push(s);
        }
    }
    out
}

/// 후보 임계값을 2분 샘플에 시험해 실제로 무음이 잡히는 첫 값을 고른다.
/// (전부 실패하면 가장 공격적인 후보 = 가장 높은 임계값)
pub async fn pick_noise(ffmpeg: &Path, file: &Path, duration: f64) -> String {
    let Some(mean) = mean_volume(ffmpeg, file).await else {
        return VAD_NOISE.to_string();
    };
    let cands = noise_candidates(mean);
    let start = (duration / 3.0).max(0.0);
    let scan = 120.0_f64.min((duration - start).max(30.0));
    for noise in &cands {
        let out = hidden_cmd(ffmpeg)
            .args(["-nostats", "-ss", &format!("{start:.3}"), "-t", &format!("{scan:.3}")])
            .arg("-i")
            .arg(file)
            .args(["-vn", "-af", &format!("silencedetect=noise={noise}:d={VAD_MIN_SILENCE}"), "-f", "null", "-"])
            .output()
            .await;
        let stderr = out
            .map(|o| String::from_utf8_lossy(&o.stderr).to_string())
            .unwrap_or_default();
        if stderr.matches("silence_start").count() >= 2 {
            return noise.clone();
        }
    }
    cands.last().cloned().unwrap_or_else(|| VAD_NOISE.to_string())
}

/// 미드포인트 주변 무음 중앙을 커트 지점으로 선택. 무음이 없으면 미드포인트.
pub async fn find_vad_cut(ffmpeg: &Path, file: &Path, duration: f64) -> f64 {
    let target = duration / 2.0;
    if target <= 0.0 {
        return 0.0;
    }
    let noise = pick_noise(ffmpeg, file, duration).await;
    for w in [VAD_WINDOW_SEC, VAD_WINDOW_SEC * 2.0] {
        let start = (target - w).max(0.0);
        let scan = (duration - start).min(w * 2.0);
        let segs = detect_silence(ffmpeg, file, start, scan, &noise).await;
        if segs.is_empty() {
            continue;
        }
        for (s, e) in &segs {
            if *s <= target && target <= *e {
                return ((s + e) / 2.0).clamp(0.001, duration - 0.001);
            }
        }
        let mut best: Option<f64> = None;
        let mut best_delta = w;
        for (s, e) in &segs {
            let mid = (s + e) / 2.0;
            let delta = (mid - target).abs();
            if delta < best_delta {
                best_delta = delta;
                best = Some(mid);
            }
        }
        if let Some(b) = best {
            if b > 0.0 && b < duration {
                return b;
            }
        }
    }
    target
}

async fn detect_silence(ffmpeg: &Path, file: &Path, start: f64, scan: f64, noise: &str) -> Vec<(f64, f64)> {
    let out = hidden_cmd(ffmpeg)
        .args(["-nostats", "-ss", &format!("{start:.3}"), "-t", &format!("{scan:.3}")])
        .arg("-i")
        .arg(file)
        .args(["-vn", "-af", &format!("silencedetect=noise={noise}:d={VAD_MIN_SILENCE}"), "-f", "null", "-"])
        .output()
        .await;
    match out {
        Ok(o) => parse_silences(&String::from_utf8_lossy(&o.stderr), start),
        Err(_) => Vec::new(),
    }
}

fn parse_silences(stderr: &str, offset: f64) -> Vec<(f64, f64)> {
    let mut segs = Vec::new();
    let mut current: Option<f64> = None;
    for line in stderr.lines() {
        if let Some(idx) = line.find("silence_start:") {
            if let Some(v) = line[idx + 14..].trim().split_whitespace().next().and_then(|t| t.parse::<f64>().ok()) {
                current = Some(v + offset);
            }
        } else if let Some(idx) = line.find("silence_end:") {
            if let Some(v) = line[idx + 12..].trim().split_whitespace().next().and_then(|t| t.parse::<f64>().ok()) {
                if let Some(s) = current.take() {
                    segs.push((s, v + offset));
                }
            }
        }
    }
    segs
}

pub async fn extract_part(
    ffmpeg: &Path,
    input: &Path,
    out: &Path,
    start: f64,
    end: f64,
    full_duration: f64,
) -> anyhow::Result<()> {
    let mut cmd = hidden_cmd(ffmpeg);
    cmd.arg("-y");
    if start > 0.0 {
        cmd.args(["-ss", &format!("{start:.3}")]);
    }
    cmd.arg("-i").arg(input).args([
        "-vn",
        "-map_metadata",
        "-1",
        "-c:a",
        "libmp3lame",
        "-b:a",
        "64k",
        "-ar",
        "24000",
        "-write_xing",
        "0",
        "-id3v2_version",
        "0",
    ]);
    if end < full_duration {
        cmd.args(["-t", &format!("{:.3}", end - start)]);
    }
    cmd.arg(out);

    let status = cmd.status().await?;
    if !status.success() {
        anyhow::bail!("ffmpeg 종료 코드 {status}");
    }
    if std::fs::metadata(out).map(|m| m.len()).unwrap_or(0) == 0 {
        anyhow::bail!("0바이트 MP3");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_only_over_three_hours() {
        assert_eq!(plan_parts(3600.0, 0.0).len(), 1);
        assert_eq!(plan_parts(3.0 * 3600.0, 0.0).len(), 1);
        let two = plan_parts(3.0 * 3600.0 + 1.0, 5400.0);
        assert_eq!(two.len(), 2);
        assert_eq!(two[0], (1, 0.0, 5400.0));
        assert_eq!(two[1], (2, 5400.0, 3.0 * 3600.0 + 1.0));
    }

    #[test]
    fn tolerance_is_two_percent_or_ten_seconds() {
        assert!(within_tolerance(100.0, 109.0));
        assert!(!within_tolerance(100.0, 111.0));
        assert!(within_tolerance(3600.0, 3600.0 + 60.0));
        assert!(!within_tolerance(3600.0, 3600.0 + 80.0));
        assert!(!within_tolerance(10.0, 0.4));
    }

    #[test]
    fn parses_silence_lines() {
        let stderr = "[silencedetect @ 0x1] silence_start: 12.5\n\
                      [silencedetect @ 0x1] silence_end: 15.25 | silence_duration: 2.75\n";
        let segs = parse_silences(stderr, 100.0);
        assert_eq!(segs, vec![(112.5, 115.25)]);
    }

    #[test]
    fn noise_candidates_follow_measured_mean() {
        // 실측 사례: 200% 증폭 음원 mean=-19.4dB → 후보는 -29dB 부터, 클램프 상한 -12dB.
        let c = noise_candidates(-19.4);
        assert_eq!(c[0], "-29dB");
        assert!(c.contains(&"-20dB".to_string()));
        // 아주 조용한 음원도 -50dB 아래로 내려가지 않는다.
        let quiet = noise_candidates(-70.0);
        assert!(quiet.iter().all(|s| s != "-80dB"));
    }
}
