use std::path::{Path, PathBuf};

/// 같은 stem 으로 인정하는 자막 확장자 (ko.srt 는 `stem.ko.srt`).
pub const SUB_EXTS: &[&str] = &["ko.srt", "srt", "smi", "vtt", "ass", "ssa"];

#[derive(Debug, Clone, PartialEq)]
pub struct Cue {
    pub start: f64,
    pub end: f64,
    pub text: String,
    /// 타임코드 라인 뒤에 붙는 화자 태그 (man1, woman1 …). 병합 시 100% 보존한다.
    pub tag: Option<String>,
}

/// SRT 본문을 큐 목록으로 파싱한다. (형식이 깨진 블록은 건너뜀)
pub fn parse_srt(content: &str) -> Vec<Cue> {
    let normalized = content.replace("\r\n", "\n");
    let mut cues = Vec::new();
    for block in normalized.split("\n\n") {
        let lines: Vec<&str> = block.lines().filter(|l| !l.trim().is_empty()).collect();
        if lines.len() < 2 {
            continue;
        }
        let Some(ti) = lines.iter().position(|l| parse_time_line(l).is_some()) else {
            continue;
        };
        let Some((start, end)) = parse_time_line(lines[ti]) else {
            continue;
        };
        let tag = parse_time_line_tag(lines[ti]);
        let text = lines[ti + 1..].join("\n");
        if !text.trim().is_empty() {
            cues.push(Cue { start, end, text, tag });
        }
    }
    cues
}

/// 타임코드 라인의 화자 태그(예: "00:00:01,000 --> 00:00:02,000 man1" 의 man1).
fn parse_time_line_tag(line: &str) -> Option<String> {
    let rest = if let Some((_, b)) = line.split_once("-->") {
        let mut it = b.trim().split_whitespace();
        it.next()?; // 종료 타임코드
        it.collect::<Vec<_>>().join(" ")
    } else {
        // 깨진 형식: "00:03:35,00:03:36,000 man1" → 3번째 필드의 ms(3자) 뒤 나머지
        let parts: Vec<&str> = line.trim().split(',').collect();
        if parts.len() != 3 {
            return None;
        }
        parts[2].trim().get(3..).unwrap_or("").trim().to_string()
    };
    let tag = rest.trim();
    if tag.is_empty() {
        None
    } else {
        Some(tag.to_string())
    }
}

fn parse_time_line(line: &str) -> Option<(f64, f64)> {
    if let Some((a, b)) = line.split_once("-->") {
        let end_token = b.trim().split_whitespace().next()?;
        return Some((parse_ts(a)?, parse_ts(end_token)?));
    }
    // 깨진 형식 복구: "00:03:35,00:03:36,000 man1" (-->, 시작 ms 누락)
    let parts: Vec<&str> = line.trim().split(',').collect();
    if parts.len() == 3 && parts[2].trim().len() >= 3 {
        let ms_end = &parts[2].trim()[..3];
        let a = parse_ts(&format!("{},000", parts[0].trim()))?;
        let b = parse_ts(&format!("{},{}", parts[1].trim(), ms_end))?;
        if b > a {
            return Some((a, b));
        }
    }
    None
}

fn parse_ts(raw: &str) -> Option<f64> {
    let s = raw.trim().replace(',', ".");
    let parts: Vec<&str> = s.split(':').collect();
    if parts.len() != 3 {
        return None;
    }
    let h: f64 = parts[0].parse().ok()?;
    let m: f64 = parts[1].parse().ok()?;
    let sec: f64 = parts[2].parse().ok()?;
    Some(h * 3600.0 + m * 60.0 + sec)
}

fn fmt_ts(sec: f64) -> String {
    let ms = (sec.max(0.0) * 1000.0).round() as u64;
    format!(
        "{:02}:{:02}:{:02},{:03}",
        ms / 3_600_000,
        (ms / 60_000) % 60,
        (ms / 1000) % 60,
        ms % 1000
    )
}

/// 파트별 (오프셋 초, SRT 본문) 을 시간순으로 병합해 하나의 SRT 로 만든다.
pub fn merge_parts(parts: &[(f64, String)]) -> String {
    let mut cues = Vec::new();
    for (offset, content) in parts {
        for mut cue in parse_srt(content) {
            cue.start += offset;
            cue.end += offset;
            cues.push(cue);
        }
    }
    cues.sort_by(|a, b| {
        a.start
            .partial_cmp(&b.start)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let mut out = String::new();
    for (i, cue) in cues.iter().enumerate() {
        let tag = cue
            .tag
            .as_deref()
            .map(|t| format!(" {t}"))
            .unwrap_or_default();
        out.push_str(&format!(
            "{}\n{} --> {}{}\n{}\n\n",
            i + 1,
            fmt_ts(cue.start),
            fmt_ts(cue.end),
            tag,
            cue.text
        ));
    }
    out
}

/// 원본 옆에 비어있지 않은 자막이 있으면 그 경로를 돌려준다.
pub fn find_existing_srt(media: &Path) -> Option<PathBuf> {
    let stem = media.file_stem()?.to_string_lossy();
    let dir = media.parent()?;
    for ext in SUB_EXTS {
        let candidate = dir.join(format!("{stem}.{ext}"));
        if let Ok(meta) = std::fs::metadata(&candidate) {
            if meta.is_file() && meta.len() > 0 {
                return Some(candidate);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn finds_ko_srt_next_to_media() {
        let dir = std::env::temp_dir().join(format!("nyangsub_subs_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let media = dir.join("강연.mp4");
        std::fs::write(&media, b"x").unwrap();
        std::fs::write(dir.join("강연.ko.srt"), "1\n00:00:00,000 --> 00:00:01,000\n안녕\n").unwrap();
        assert_eq!(find_existing_srt(&media), Some(dir.join("강연.ko.srt")));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn ignores_empty_srt() {
        let dir = std::env::temp_dir().join(format!("nyangsub_subs_empty_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let media = dir.join("인터뷰.mp3");
        std::fs::write(&media, b"x").unwrap();
        std::fs::write(dir.join("인터뷰.srt"), b"").unwrap();
        assert_eq!(find_existing_srt(&media), None);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn repairs_broken_timecode_without_arrow() {
        let srt = "43\n00:03:35,00:03:36,000 man1\n어?\n";
        let cues = parse_srt(srt);
        assert_eq!(cues.len(), 1);
        assert!((cues[0].start - 215.0).abs() < 0.01);
        assert!((cues[0].end - 216.0).abs() < 0.01);
    }

    #[test]
    fn preserves_speaker_tag_through_merge() {
        let p = "1\n00:00:01,000 --> 00:00:02,000 man1\n안녕\n";
        let merged = merge_parts(&[(0.0, p.into())]);
        assert!(merged.contains("00:00:01,000 --> 00:00:02,000 man1"), "화자 태그 유실: {merged}");
        assert_eq!(parse_srt(&merged)[0].tag.as_deref(), Some("man1"));
    }

    #[test]
    fn merges_parts_with_offset_and_renumber() {
        let p1 = "1\n00:00:01,000 --> 00:00:02,000\n안녕\n\n2\n00:00:03,000 --> 00:00:04,000\n첫 파트\n";
        let p2 = "1\n00:00:01,000 --> 00:00:02,500\n둘째 파트\n";
        let merged = merge_parts(&[(0.0, p1.into()), (10.0, p2.into())]);
        let cues = parse_srt(&merged);
        assert_eq!(cues.len(), 3);
        assert_eq!(cues[2].start, 11.0);
        assert!(merged.contains("3\n00:00:11,000 --> 00:00:12,500\n둘째 파트"));
    }
}
