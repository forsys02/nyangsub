//! 팟플레이어 추적: 창 제목 + 재생목록(.dpl) 역추적으로 '지금 재생 중인 파일'을 찾는다.
//! (korea.srt.py 의 _add_potplayer_recent 알고리즘을 Rust 로 이식)

use std::path::Path;
use std::time::SystemTime;

/// 팟플레이어 프로세스 상태를 조회한다 (PowerShell, 콘솔 숨김, UTF-8 출력 강제).
/// - `None`          : 팟플레이어가 실행 중이 아님
/// - `Some(제목)`     : 실행 중 (창 제목이 없으면 빈 문자열)
///
/// [요청] 팟플이 꺼져 있으면 재생목록(.dpl)의 과거 기록을 읽지 않도록,
///        "실행 중 여부"를 창 제목과 분리해서 판정한다.
fn pot_probe() -> Option<String> {
    let mut cmd = std::process::Command::new("powershell");
    crate::winproc::hide_console(&mut cmd);
    let out = cmd
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "[Console]::OutputEncoding=[Text.Encoding]::UTF8; \
             $p = Get-Process PotPlayer* -ErrorAction SilentlyContinue | Select-Object -First 1; \
             if ($p) { 'RUN'; $p.MainWindowTitle }",
        ])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let s = String::from_utf8_lossy(&out.stdout);
    let mut lines = s.lines();
    if lines.next()?.trim() != "RUN" {
        return None;
    }
    Some(lines.next().unwrap_or("").trim().to_string())
}

/// " - PotPlayer64", " - 팟플레이어" 같은 접미어 제거.
fn strip_suffix(t: &str) -> &str {
    if let Some(i) = t.rfind(" - ") {
        let tail = &t[i + 3..];
        let tl = tail.to_lowercase();
        if tl.starts_with("potplayer") || tail.starts_with("팟플") || tl.starts_with("binu") {
            return t[..i].trim();
        }
    }
    t
}

/// 제목 정규화: 접두어([1/10], 🔍[..], "56. ")·접미어 제거 후
/// 문자/숫자(한글·일본어·중국어 포함)만 소문자로 남긴다.
fn norm(text: &str) -> String {
    let mut s = strip_suffix(text.trim()).trim();
    loop {
        let s2 = s.trim_start();
        if let Some(rest) = s2.strip_prefix("🔍") {
            s = rest;
            continue;
        }
        if s2.starts_with('[') {
            if let Some(end) = s2.find(']') {
                s = &s2[end + 1..];
                continue;
            }
        }
        let digits: usize = s2.chars().take_while(|c| c.is_ascii_digit()).count();
        if digits > 0 && s2[digits..].starts_with(". ") {
            s = &s2[digits + 2..];
            continue;
        }
        s = s2;
        break;
    }
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(|c| c.to_lowercase())
        .collect()
}

/// .dpl 은 UTF-16LE 가 기본이지만 UTF-8 로 저장된 경우도 있다.
fn read_dpl_text(p: &Path) -> String {
    let bytes = std::fs::read(p).unwrap_or_default();
    if bytes.len() >= 2 && bytes[0] == 0xFF && bytes[1] == 0xFE {
        let units: Vec<u16> = bytes[2..]
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        String::from_utf16_lossy(&units)
    } else if bytes.len() > 4 && bytes[1] == 0 && bytes[3] == 0 {
        let units: Vec<u16> = bytes
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        String::from_utf16_lossy(&units)
    } else {
        String::from_utf8_lossy(&bytes).to_string()
    }
}

/// 팟플레이어에서 지금 재생 중인 파일의 전체 경로를 돌려준다.
/// 0순위: 팟플레이어가 실행 중일 때만 조회 (꺼져 있으면 과거 재생 기록도 읽지 않음)
/// 1순위: 창 제목 ↔ 재생목록(.dpl) 파일명 대조
/// 2순위: .dpl 헤더의 playname= (마지막으로 재생한 파일)
#[tauri::command]
pub fn potplayer_current() -> Result<String, String> {
    // [요청] 팟플이 켜져 있을 때 한해서 최근 재생 파일을 가져온다.
    //        꺼져 있으면 .dpl 에 남아 있는 예전 재생 정보를 절대 반환하지 않는다.
    let Some(title) = pot_probe() else {
        return Err("팟플레이어가 실행 중이 아닙니다".to_string());
    };
    let nt = norm(&title);
    let idle = nt.is_empty() || matches!(nt.as_str(), "potplayer" | "potplayer64" | "potplayermini64");

    let appdata = std::env::var("APPDATA").map_err(|_| "APPDATA 경로를 찾을 수 없습니다")?;
    let candidates = [
        format!(r"{appdata}\PotPlayer64\Playlist\PotPlayer64.dpl"),
        format!(r"{appdata}\PotPlayerMini64\Playlist\PotPlayerMini64.dpl"),
        format!(r"{appdata}\PotPlayer\Playlist\PotPlayer.dpl"),
    ];

    let now = SystemTime::now();
    let mut contains_hit: Option<String> = None;
    let mut playname_hit: Option<String> = None;
    for dpl in &candidates {
        let p = Path::new(dpl);
        if !p.is_file() {
            continue;
        }
        // 24시간 이내에 갱신된 재생목록만 신뢰한다
        if let Ok(m) = std::fs::metadata(p).and_then(|md| md.modified()) {
            if now.duration_since(m).map(|d| d.as_secs() > 86400).unwrap_or(false) {
                continue;
            }
        }
        let text = read_dpl_text(p);

        // 헤더의 playname = 마지막으로 재생한 파일 전체 경로
        let mut playname: Option<String> = None;
        for line in text.lines() {
            if let Some(rest) = line.strip_prefix("playname=") {
                let cand = rest.trim();
                if !cand.is_empty() && Path::new(cand).exists() {
                    playname = Some(cand.to_string());
                }
            }
        }
        if playname_hit.is_none() {
            playname_hit = playname.clone();
        }

        if idle {
            continue;
        }
        for line in text.lines() {
            let Some(i) = line.find("*file*") else { continue };
            let cand = line[i + 6..].trim().trim_matches('"').trim_matches('\'');
            if cand.is_empty() || !Path::new(cand).exists() {
                continue;
            }
            let fname = Path::new(cand)
                .file_name()
                .map(|x| x.to_string_lossy().to_string())
                .unwrap_or_default();
            let nf = norm(&fname);
            if nf.is_empty() {
                continue;
            }
            if nf == nt {
                return Ok(cand.to_string()); // 정확 일치 최우선
            }
            if contains_hit.is_none() && (nt.contains(&nf) || nf.contains(&nt)) {
                contains_hit = Some(cand.to_string());
            }
        }
    }

    if let Some(hit) = contains_hit {
        return Ok(hit);
    }
    // 제목이 없거나(창 미표시) 일치하지 않으면 playname 으로 폴백
    if let Some(pn) = playname_hit {
        if idle || nt.is_empty() {
            return Ok(pn);
        }
        let nf = norm(
            &Path::new(&pn)
                .file_name()
                .map(|x| x.to_string_lossy().to_string())
                .unwrap_or_default(),
        );
        if !nf.is_empty() && (nt.contains(&nf) || nf.contains(&nt)) {
            return Ok(pn);
        }
    }

    if idle {
        Err("팟플레이어에서 재생 중인 파일을 찾지 못했습니다".to_string())
    } else {
        Err(format!("재생 중인 파일을 재생목록에서 찾지 못했습니다 (제목: {title})"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_player_noise() {
        assert_eq!(norm("[1/10] 56. My Movie.mp4 - PotPlayer64"), "mymoviemp4");
        assert_eq!(norm("🔍[✅SYNC] 영상 제목.mkv - 팟플레이어"), "영상제목mkv");
        assert_eq!(norm("PotPlayer"), "potplayer");
    }

    #[test]
    fn reads_utf16_dpl() {
        let dir = std::env::temp_dir().join(format!("nyangsub_pot_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("t.dpl");
        let text = "[Playlist]\r\n1*file*C:\\x\\video.mp4\r\n";
        let mut bytes = vec![0xFF, 0xFE];
        for u in text.encode_utf16() {
            bytes.extend_from_slice(&u.to_le_bytes());
        }
        std::fs::write(&f, bytes).unwrap();
        let s = read_dpl_text(&f);
        assert!(s.contains(r"1*file*C:\x\video.mp4"));
    }
}
