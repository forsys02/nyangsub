//! 자막 검수: ffmpeg VAD(음성 구간)와 SRT 큐를 대조해 커버리지·싱크 오차를 수치로 보고한다.

use std::path::Path;

use serde::Serialize;

use crate::subs;

#[derive(Debug, Default, Serialize)]
pub struct ReviewReport {
    pub cues: usize,
    pub media_secs: f64,
    pub first_cue: f64,
    pub last_cue: f64,
    pub speech_secs: f64,
    pub covered_secs: f64,
    pub coverage_pct: f64,
    pub cues_without_speech: usize,
    pub speech_gaps: Vec<(f64, f64)>,
    pub verdict: String,
}

/// 미디어 전체에서 음성(무음 아님) 구간을 VAD 로 검출한다.
pub async fn detect_speech(ffmpeg: &Path, file: &Path, duration: f64) -> Vec<(f64, f64)> {
    // 고정 dB 대신 실제 음량 기반 적응형 임계값 (증폭/BGM 영상에서도 무음을 잡는다).
    let noise = crate::audio::pick_noise(ffmpeg, file, duration).await;
    let out = crate::audio::hidden_cmd(ffmpeg)
        .args(["-nostats", "-i"])
        .arg(file)
        .args([
            "-vn",
            "-af",
            &format!(
                "silencedetect=noise={}:d={}",
                noise,
                crate::audio::VAD_MIN_SILENCE
            ),
            "-f",
            "null",
            "-",
        ])
        .output()
        .await;
    let stderr = out
        .map(|o| String::from_utf8_lossy(&o.stderr).to_string())
        .unwrap_or_default();
    let silences = parse_silences(&stderr);

    let mut speech = Vec::new();
    let mut cur = 0.0_f64;
    for (s, e) in silences {
        if s > cur + 0.2 {
            speech.push((cur, s.min(duration)));
        }
        cur = e.max(cur);
    }
    if duration > cur + 0.2 {
        speech.push((cur, duration));
    }
    speech
}

fn parse_silences(stderr: &str) -> Vec<(f64, f64)> {
    let mut segs = Vec::new();
    let mut current: Option<f64> = None;
    for line in stderr.lines() {
        if let Some(idx) = line.find("silence_start:") {
            if let Some(v) = line[idx + 14..].trim().split_whitespace().next().and_then(|t| t.parse::<f64>().ok()) {
                current = Some(v);
            }
        } else if let Some(idx) = line.find("silence_end:") {
            if let Some(v) = line[idx + 12..].trim().split_whitespace().next().and_then(|t| t.parse::<f64>().ok()) {
                if let Some(s) = current.take() {
                    segs.push((s, v));
                }
            }
        }
    }
    segs
}

fn overlap(a: (f64, f64), b: (f64, f64)) -> f64 {
    (a.1.min(b.1) - a.0.max(b.0)).max(0.0)
}

/// SRT 본문을 VAD 음성 구간과 대조한다.
pub fn review(srt_text: &str, speech: &[(f64, f64)], media_secs: f64) -> ReviewReport {
    let cues = subs::parse_srt(srt_text);
    let speech_secs: f64 = speech.iter().map(|(s, e)| e - s).sum();
    let mut covered = 0.0;
    let mut cues_without_speech = 0;
    for cue in &cues {
        let c = (cue.start, cue.end);
        let best = speech.iter().map(|s| overlap(c, *s)).fold(0.0_f64, f64::max);
        if best <= 0.05 {
            cues_without_speech += 1;
        }
    }
    for s in speech {
        let mut cov = 0.0;
        for cue in &cues {
            cov += overlap(*s, (cue.start, cue.end));
        }
        covered += cov.min(s.1 - s.0);
    }
    let speech_gaps: Vec<(f64, f64)> = speech
        .iter()
        .filter(|s| s.1 - s.0 > 10.0)
        .filter(|s| {
            cues
                .iter()
                .map(|c| overlap(**s, (c.start, c.end)))
                .fold(0.0_f64, f64::max)
                <= 0.05
        })
        .map(|s| ((s.0 * 10.0).round() / 10.0, (s.1 * 10.0).round() / 10.0))
        .collect();
    let coverage_pct = if speech_secs > 0.0 {
        (covered / speech_secs * 100.0 * 10.0).round() / 10.0
    } else {
        0.0
    };
    let first_cue = cues.first().map(|c| c.start).unwrap_or(0.0);
    let last_cue = cues.last().map(|c| c.end).unwrap_or(0.0);
    let pass = coverage_pct >= 90.0 && cues_without_speech == 0;
    ReviewReport {
        cues: cues.len(),
        media_secs: (media_secs * 10.0).round() / 10.0,
        first_cue,
        last_cue,
        speech_secs: (speech_secs * 10.0).round() / 10.0,
        covered_secs: (covered * 10.0).round() / 10.0,
        coverage_pct,
        cues_without_speech,
        speech_gaps: speech_gaps.into_iter().take(15).collect(),
        verdict: if pass { "PASS" } else { "WARN" }.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_missing_coverage() {
        let srt = "1\n00:00:01,000 --> 00:00:02,000\n안녕\n";
        // speech_gaps 는 10초 초과 구간만 보고한다 — 두 번째 구간을 15초로 잡아 공백이 잡히게 한다.
        let speech = vec![(0.5, 3.0), (10.0, 25.0)];
        let r = review(srt, &speech, 25.0);
        assert_eq!(r.cues, 1);
        assert!(r.coverage_pct < 50.0);
        assert_eq!(r.verdict, "WARN");
        assert!(!r.speech_gaps.is_empty());
    }

    #[test]
    fn passes_when_fully_covered() {
        let srt = "1\n00:00:00,500 --> 00:00:03,000\n안녕\n\n2\n00:00:10,000 --> 00:00:14,000\n다음\n";
        let speech = vec![(0.5, 3.0), (10.0, 14.0)];
        let r = review(srt, &speech, 14.0);
        assert_eq!(r.coverage_pct, 100.0);
        assert_eq!(r.verdict, "PASS");
    }
}
