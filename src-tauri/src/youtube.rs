//! 유튜브 링크 작업 등록 + 한글 자막 오버레이 독립 HTML 생성기.

use std::path::{Path, PathBuf};

use serde::Serialize;
use tauri::State;

use crate::config::Paths;
use crate::db::Db;

#[derive(Debug, Clone, Serialize)]
pub struct OverlayCue {
    pub start: f64,
    pub end: f64,
    pub text: String,
}

#[derive(Debug, Serialize)]
pub struct YoutubeJobAdded {
    pub video_id: String,
    pub url: String,
    pub title: String,
    pub added: bool,
}

#[derive(Debug, Serialize)]
pub struct YoutubeHtmlResult {
    pub video_id: String,
    pub title: String,
    pub cue_count: usize,
    pub html_path: String,
    pub html_source: String,
}

/// 유튜브 URL 또는 11자리 ID에서 Video ID를 추출한다.
pub fn extract_video_id(input: &str) -> Option<String> {
    let s = input.trim();
    if s.is_empty() {
        return None;
    }
    if is_valid_id(s) {
        return Some(s.to_string());
    }
    for marker in [
        "v=",
        "youtu.be/",
        "/embed/",
        "/shorts/",
        "/live/",
        "/v/",
    ] {
        if let Some(pos) = s.find(marker) {
            let rest = &s[pos + marker.len()..];
            let cand: String = rest
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
                .collect();
            if is_valid_id(&cand) {
                return Some(cand);
            }
        }
    }
    None
}

pub fn is_valid_id(s: &str) -> bool {
    s.len() == 11
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

pub fn is_youtube_job_path(path: &str) -> bool {
    path.starts_with("https://www.youtube.com/watch?v=")
        || path.starts_with("http://www.youtube.com/watch?v=")
        || path.starts_with("https://youtu.be/")
}

/// YouTube oEmbed로 영상 제목을 가볍게 조회한다 (실패 시 None).
pub fn fetch_oembed_title(video_id: &str) -> Option<String> {
    let url = format!(
        "https://www.youtube.com/oembed?url=https://www.youtube.com/watch?v={video_id}&format=json"
    );
    let resp = ureq::get(&url)
        .timeout(std::time::Duration::from_secs(6))
        .call()
        .ok()?;
    let v: serde_json::Value = resp.into_json().ok()?;
    v.get("title")
        .and_then(|t| t.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn parse_ts(raw: &str) -> Option<f64> {
    let token = raw.trim().split_whitespace().next()?.replace(',', ".");
    let parts: Vec<&str> = token.split(':').collect();
    match parts.len() {
        3 => {
            let h: f64 = parts[0].parse().ok()?;
            let m: f64 = parts[1].parse().ok()?;
            let s: f64 = parts[2].parse().ok()?;
            Some(h * 3600.0 + m * 60.0 + s)
        }
        2 => {
            let m: f64 = parts[0].parse().ok()?;
            let s: f64 = parts[1].parse().ok()?;
            Some(m * 60.0 + s)
        }
        1 => parts[0].parse().ok(),
        _ => None,
    }
}

/// SRT/VTT 텍스트를 오버레이 큐 목록으로 파싱한다.
/// 타임코드 뒤의 화자 태그(man1, woman1 등)는 자동으로 무시해 화면 자막을 깔끔하게 유지한다.
pub fn parse_srt_cues(raw: &str) -> Vec<OverlayCue> {
    let clean = raw
        .trim_start_matches('\u{feff}')
        .replace("\r\n", "\n")
        .replace('\r', "\n");
    let mut out = Vec::new();
    for block in clean.split("\n\n") {
        let lines: Vec<&str> = block.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
        if lines.is_empty() {
            continue;
        }
        let Some(arrow_idx) = lines.iter().position(|l| l.contains("-->")) else {
            continue;
        };
        let mut parts = lines[arrow_idx].splitn(2, "-->");
        let (Some(left), Some(right)) = (parts.next(), parts.next()) else {
            continue;
        };
        let (Some(start), Some(end)) = (parse_ts(left), parse_ts(right)) else {
            continue;
        };
        if arrow_idx + 1 >= lines.len() {
            continue;
        }
        let text = lines[arrow_idx + 1..].join("\n");
        if !text.is_empty() {
            out.push(OverlayCue { start, end, text });
        }
    }
    out
}

fn escape_html(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn sanitize_filename(s: &str) -> String {
    let mut out: String = s
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
            c if c.is_control() => '_',
            _ => c,
        })
        .collect();
    out = out.trim().trim_matches('.').to_string();
    if out.chars().count() > 64 {
        out = out.chars().take(64).collect();
    }
    if out.is_empty() {
        "youtube_sub".to_string()
    } else {
        out
    }
}

/// 유튜브 영상 위에 한글 자막을 오버레이하는 독립 단일 HTML 파일을 생성한다.
pub fn render_overlay_html(video_id: &str, title: &str, cues: &[OverlayCue]) -> String {
    let safe_title = escape_html(title);
    let sub_json = serde_json::to_string(cues)
        .unwrap_or_else(|_| "[]".to_string())
        .replace("</", "<\\/");
    format!(
        r#"<!DOCTYPE html>
<html lang="ko">
<head>
<meta charset="UTF-8">
<meta name="viewport" content="width=device-width, initial-scale=1.0">
<title>{safe_title} (한글 자막)</title>
<link rel="preconnect" href="https://www.youtube-nocookie.com">
<link rel="preconnect" href="https://www.youtube.com">
<link rel="preconnect" href="https://i.ytimg.com">
<link rel="stylesheet" as="style" crossorigin href="https://cdn.jsdelivr.net/gh/orioncactus/pretendard@v1.3.9/dist/web/static/pretendard.min.css" />
<meta property="og:type" content="video.other">
<meta property="og:title" content="{safe_title} (한글 자막)">
<meta property="og:description" content="냥자막으로 제작한 유튜브 한글 자막 오버레이 플레이어입니다.">
<meta property="og:image" content="https://img.youtube.com/vi/{video_id}/hqdefault.jpg">
<style>
:root {{ --fsize: 4.2vmin; }}
*, *::before, *::after {{ box-sizing: border-box; }}
html, body {{ margin: 0; padding: 0; width: 100%; height: 100%; overflow: hidden; background: #000; font-family: 'Pretendard', -apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif; }}
#player {{ position: absolute; inset: 0; width: 100%; height: 100%; border: none; }}
#subtitles {{
  position: absolute; bottom: 11%; left: 0; width: 100%;
  display: flex; flex-direction: column; align-items: center; justify-content: flex-end; gap: 6px;
  text-align: center; pointer-events: none; z-index: 9999; padding: 0 3vw;
  transition: bottom 0.25s cubic-bezier(0.2, 0, 0, 1);
}}
#subtitles.dragging {{ transition: none !important; }}
.sub-line {{
  display: inline-block; max-width: 92vw; width: fit-content;
  background: rgba(12, 14, 18, 0.72); backdrop-filter: blur(10px); -webkit-backdrop-filter: blur(10px);
  color: #fff; font-size: var(--fsize); font-weight: 700; line-height: 1.42; letter-spacing: -0.015em;
  padding: 1.0vmin 2.4vmin 1.2vmin; border-radius: 12px;
  border: 1px solid rgba(255, 255, 255, 0.14);
  box-shadow: 0 6px 24px rgba(0, 0, 0, 0.55);
  text-shadow: 0 2px 6px rgba(0, 0, 0, 0.9);
  word-break: keep-all; overflow-wrap: break-word; white-space: pre-line;
  pointer-events: auto; cursor: grab; user-select: none; touch-action: none;
}}
#subtitles.dragging .sub-line {{ cursor: grabbing; }}
#top-controls {{
  position: absolute; top: 14px; right: 14px; z-index: 10000;
  display: flex; align-items: center; gap: 6px; flex-wrap: wrap;
  transition: opacity 0.35s; opacity: 0.92; user-select: none;
}}
#top-controls.fade-out {{ opacity: 0.18; }}
#top-controls:hover {{ opacity: 1 !important; }}
.ctrl-btn {{
  background: rgba(16, 18, 24, 0.75); color: #f3f3f6;
  border: 1px solid rgba(255, 255, 255, 0.16); border-radius: 8px;
  padding: 6px 11px; font-size: 12.5px; font-weight: 600; cursor: pointer;
  backdrop-filter: blur(8px); -webkit-backdrop-filter: blur(8px);
  transition: background 0.15s, border-color 0.15s;
}}
.ctrl-btn:hover {{ background: rgba(255, 159, 67, 0.24); border-color: rgba(255, 159, 67, 0.65); }}
.ctrl-btn.off {{ opacity: 0.5; }}
#hud {{
  position: absolute; top: 50%; left: 50%; transform: translate(-50%, -50%) scale(0.92);
  background: rgba(14, 16, 22, 0.88); color: #fff; padding: 12px 22px; border-radius: 14px;
  border: 1px solid rgba(255, 255, 255, 0.16); font-size: 16px; font-weight: 700;
  z-index: 10002; pointer-events: none; opacity: 0; transition: opacity 0.18s, transform 0.18s;
}}
#hud.show {{ opacity: 1; transform: translate(-50%, -50%) scale(1); }}
</style>
</head>
<body>
<div id="player"></div>
<div id="subtitles"></div>
<div id="top-controls">
  <button class="ctrl-btn" id="btn-sub" onclick="toggleSub()">자막 ON</button>
  <button class="ctrl-btn" onclick="changeFont(-0.4)">A-</button>
  <button class="ctrl-btn" onclick="changeFont(0.4)">A+</button>
  <button class="ctrl-btn" onclick="shiftSync(-0.5)">싱크 -0.5s</button>
  <button class="ctrl-btn" onclick="shiftSync(0.5)">싱크 +0.5s</button>
  <button class="ctrl-btn" id="btn-fs" onclick="toggleFullScreen()">전체화면</button>
</div>
<div id="hud"></div>
<script>
const VIDEO_ID = "{video_id}";
const SUBS = {sub_json};
let player = null;
let subEnabled = true;
let fontVmin = 4.2;
let syncOffset = 0.0;
let lastKey = "";
let hudTimer = null;
let fadeTimer = null;

function showHud(msg) {{
  const h = document.getElementById("hud");
  h.textContent = msg;
  h.classList.add("show");
  clearTimeout(hudTimer);
  hudTimer = setTimeout(() => h.classList.remove("show"), 1100);
}}

function toggleSub() {{
  subEnabled = !subEnabled;
  const b = document.getElementById("btn-sub");
  b.textContent = subEnabled ? "자막 ON" : "자막 OFF";
  b.classList.toggle("off", !subEnabled);
  if (!subEnabled) {{
    document.getElementById("subtitles").innerHTML = "";
    lastKey = "";
  }}
  showHud(subEnabled ? "자막 켜짐" : "자막 꺼짐");
}}

function changeFont(delta) {{
  fontVmin = Math.max(2.0, Math.min(8.5, +(fontVmin + delta).toFixed(1)));
  document.documentElement.style.setProperty("--fsize", fontVmin + "vmin");
  showHud("글자 크기 " + fontVmin + "vmin");
}}

function shiftSync(delta) {{
  syncOffset = +(syncOffset + delta).toFixed(1);
  const sign = syncOffset >= 0 ? "+" : "";
  showHud("싱크 보정 " + sign + syncOffset + "초");
}}

async function toggleFullScreen() {{
  const isFull = !!(document.fullscreenElement || document.webkitFullscreenElement);
  const btn = document.getElementById("btn-fs");
  if (!isFull) {{
    const req = document.documentElement.requestFullscreen || document.documentElement.webkitRequestFullscreen;
    if (req) try {{ await req.call(document.documentElement); }} catch {{}}
    btn.textContent = "창모드";
  }} else {{
    const ex = document.exitFullscreen || document.webkitExitFullscreen;
    if (ex) try {{ await ex.call(document); }} catch {{}}
    btn.textContent = "전체화면";
  }}
}}

document.addEventListener("fullscreenchange", () => {{
  const isFull = !!(document.fullscreenElement || document.webkitFullscreenElement);
  document.getElementById("btn-fs").textContent = isFull ? "창모드" : "전체화면";
}});

// 자막 세로 드래그 이동
(function initDrag() {{
  const box = document.getElementById("subtitles");
  let dragging = false, startY = 0, startBottomPct = 11;
  box.addEventListener("pointerdown", (e) => {{
    if (!e.target.classList.contains("sub-line")) return;
    dragging = true;
    startY = e.clientY;
    const rect = box.getBoundingClientRect();
    startBottomPct = ((window.innerHeight - rect.bottom) / window.innerHeight) * 100;
    box.classList.add("dragging");
    e.target.setPointerCapture(e.pointerId);
  }});
  window.addEventListener("pointermove", (e) => {{
    if (!dragging) return;
    const dy = startY - e.clientY;
    const pct = Math.max(2, Math.min(82, startBottomPct + (dy / window.innerHeight) * 100));
    box.style.bottom = pct.toFixed(1) + "%";
  }});
  window.addEventListener("pointerup", () => {{
    if (!dragging) return;
    dragging = false;
    box.classList.remove("dragging");
  }});
}})();

// 컨트롤 자동 페이드
function bumpControls() {{
  const c = document.getElementById("top-controls");
  c.classList.remove("fade-out");
  clearTimeout(fadeTimer);
  fadeTimer = setTimeout(() => c.classList.add("fade-out"), 3500);
}}
window.addEventListener("mousemove", bumpControls);
window.addEventListener("touchstart", bumpControls);
bumpControls();

// [korea.srt.py 방식] 완전한 키보드 제어: 숫자(0-9) 위치 이동 · 방향키 · j/l · 볼륨 · 음소거 등
window.addEventListener("keydown", (e) => {{
  if (e.key === "F1" || e.keyCode === 112) {{
    e.preventDefault();
    return;
  }}
  if (e.key === "c" || e.key === "C") {{ toggleSub(); return; }}
  if (e.key === "[") {{ shiftSync(-0.5); return; }}
  if (e.key === "]") {{ shiftSync(0.5); return; }}
  if (!player || !player.getPlayerState || typeof player.getDuration !== "function") return;

  // Ctrl + ArrowLeft/Right: 이전/다음 자막 위치로 이동
  if (e.ctrlKey && e.key === "ArrowLeft") {{
    const t = player.getCurrentTime();
    let target = Math.max(0, t - 5);
    for (let i = SUBS.length - 1; i >= 0; i--) {{
      if (SUBS[i].start < t - 1.5) {{ target = SUBS[i].start; break; }}
    }}
    player.seekTo(target, true);
    e.preventDefault();
    return;
  }}
  if (e.ctrlKey && e.key === "ArrowRight") {{
    const t = player.getCurrentTime();
    let target = t + 5;
    for (let i = 0; i < SUBS.length; i++) {{
      if (SUBS[i].start > t + 0.5) {{ target = SUBS[i].start; break; }}
    }}
    player.seekTo(target, true);
    e.preventDefault();
    return;
  }}

  if (e.key.toLowerCase() === "f") {{
    toggleFullScreen();
    e.preventDefault();
  }} else if (e.key === " " || e.key.toLowerCase() === "k") {{
    if (player.getPlayerState() === 1) player.pauseVideo();
    else player.playVideo();
    e.preventDefault();
  }} else if (e.key === "ArrowLeft") {{
    player.seekTo(Math.max(0, player.getCurrentTime() - 5), true);
    e.preventDefault();
  }} else if (e.key === "ArrowRight") {{
    player.seekTo(player.getCurrentTime() + 5, true);
    e.preventDefault();
  }} else if (e.key === "ArrowUp") {{
    const nextV = Math.min(100, player.getVolume() + 5);
    player.setVolume(nextV);
    showHud("볼륨 " + nextV + "%");
    e.preventDefault();
  }} else if (e.key === "ArrowDown") {{
    const nextV = Math.max(0, player.getVolume() - 5);
    player.setVolume(nextV);
    showHud("볼륨 " + nextV + "%");
    e.preventDefault();
  }} else if (e.key.toLowerCase() === "m") {{
    player.isMuted() ? player.unMute() : player.mute();
    e.preventDefault();
  }} else if (e.key.toLowerCase() === "j") {{
    player.seekTo(Math.max(0, player.getCurrentTime() - 10), true);
    e.preventDefault();
  }} else if (e.key.toLowerCase() === "l") {{
    player.seekTo(player.getCurrentTime() + 10, true);
    e.preventDefault();
  }} else if (e.key >= "0" && e.key <= "9") {{
    // 숫자 키패드 포함: 숫자 = 영상 길이의 10% 단위 위치로 즉시 이동
    const fraction = parseInt(e.key, 10) / 10;
    player.seekTo(player.getDuration() * fraction, true);
    e.preventDefault();
  }}
}});

// [korea.srt.py 방식] iframe 클릭 시 빼앗긴 포커스를 되찾아 단축키가 계속 먹히게 유지
window.addEventListener("blur", function () {{
  setTimeout(() => {{
    if (document.activeElement && document.activeElement.tagName === "IFRAME") {{
      window.focus();
    }}
  }}, 100);
}});

// [korea.srt.py 방식] 자막 위 마우스 휠 / 핀치 줌으로 글자 크기 조절
document.addEventListener("wheel", (e) => {{
  if (e.target.closest('#subtitles') || e.target.classList.contains("sub-line")) {{
    e.preventDefault();
    changeFont(e.deltaY < 0 ? 0.2 : -0.2);
  }}
}}, {{ passive: false }});

let pinchInitDist = 0;
let pinchInitFont = 4.2;
document.addEventListener("touchstart", (e) => {{
  if (e.touches.length === 2 && (e.target.closest('#subtitles') || e.target.classList.contains("sub-line"))) {{
    pinchInitDist = Math.hypot(e.touches[0].clientX - e.touches[1].clientX, e.touches[0].clientY - e.touches[1].clientY);
    pinchInitFont = fontVmin;
    e.preventDefault();
  }}
}}, {{ passive: false }});
document.addEventListener("touchmove", (e) => {{
  if (e.touches.length === 2 && (e.target.closest('#subtitles') || e.target.classList.contains("sub-line"))) {{
    const dist = Math.hypot(e.touches[0].clientX - e.touches[1].clientX, e.touches[0].clientY - e.touches[1].clientY);
    const scale = dist / (pinchInitDist || 1);
    const next = Math.max(2.0, Math.min(15, +(pinchInitFont * scale).toFixed(1)));
    fontVmin = next;
    document.documentElement.style.setProperty("--fsize", next + "vmin");
    e.preventDefault();
  }}
}}, {{ passive: false }});

// [korea.srt.py 방식] setInterval 기반 자막 동기화:
// rAF 체인과 달리 콜백에서 예외가 나도 다음 틱이 계속 돌아 자막이 멈추지 않는다.
let syncTimer = null;

function startSyncTimer(ms) {{
  if (syncTimer) clearInterval(syncTimer);
  syncTimer = setInterval(updateSubs, ms);
}}

function onPlayerStateChange(event) {{
  if (event.data === YT.PlayerState.PLAYING) startSyncTimer(100);
  else startSyncTimer(250); // 일시정지·버퍼링 중에도 시크바 이동 시 자막 갱신
}}

function escHtml(s) {{
  return String(s).replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;");
}}

function updateSubs() {{
  try {{
    if (!subEnabled || !player || typeof player.getCurrentTime !== "function") return;
    const t = player.getCurrentTime() + syncOffset;
    const activeSubs = [];
    for (let i = 0; i < SUBS.length; i++) {{
      if (t >= SUBS[i].start && t <= SUBS[i].end) activeSubs.push(SUBS[i]);
    }}
    let currentHtml = "";
    if (activeSubs.length > 0) {{
      // 겹치는 자막(overlap)은 마지막 매칭 1개만 렌더링 (동일 내용 두 줄 출력 방지)
      const best = activeSubs[activeSubs.length - 1];
      currentHtml = '<div class="sub-line">' + escHtml(best.text) + "</div>";
    }}
    const box = document.getElementById("subtitles");
    if (box && box.innerHTML !== currentHtml) box.innerHTML = currentHtml;
  }} catch (err) {{
    // 플레이어 일시 오류는 무시하고 다음 틱에 계속 시도한다
  }}
}}

window.onYouTubeIframeAPIReady = function () {{
  player = new YT.Player("player", {{
    host: "https://www.youtube-nocookie.com",
    videoId: VIDEO_ID,
    playerVars: {{
      autoplay: 0,
      controls: 1,
      rel: 0,
      playsinline: 1,
      cc_load_policy: 0,
      iv_load_policy: 3,
    }},
    events: {{
      onReady: () => startSyncTimer(250),
      onStateChange: onPlayerStateChange,
    }},
  }});
}};

const tag = document.createElement("script");
tag.src = "https://www.youtube.com/iframe_api";
document.head.appendChild(tag);
</script>
</body>
</html>
"#
    )
}

/// 유튜브 링크 작업의 SRT가 수확됐을 때, 같은 폴더에 오버레이 HTML을 자동 생성한다.
pub fn write_overlay_next_to_srt(
    video_id: &str,
    srt_path: &Path,
    srt_content: &str,
    title_hint: Option<&str>,
) -> anyhow::Result<PathBuf> {
    let cues = parse_srt_cues(srt_content);
    let title = title_hint
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| fetch_oembed_title(video_id))
        .unwrap_or_else(|| format!("YouTube {video_id}"));
    let html = render_overlay_html(video_id, &title, &cues);
    let out = srt_path.with_extension("html");
    std::fs::write(&out, html)?;
    Ok(out)
}

/// UI: 유튜브 링크를 작업 큐에 등록한다 (MP3 추출 없이 바로 스파크 전송 가능).
#[tauri::command]
pub async fn add_youtube_link(
    url: String,
    db: State<'_, Db>,
) -> Result<YoutubeJobAdded, String> {
    let video_id = extract_video_id(&url)
        .ok_or_else(|| "유효한 유튜브 링크 또는 11자리 영상 ID를 입력하세요.".to_string())?;
    let canonical = format!("https://www.youtube.com/watch?v={video_id}");
    let vid_clone = video_id.clone();
    let title = tokio::task::spawn_blocking(move || fetch_oembed_title(&vid_clone))
        .await
        .ok()
        .flatten()
        .unwrap_or_else(|| format!("YouTube {video_id}"));
    let alias_stem = format!("yt_{video_id}");
    let added = db
        .insert_youtube_job(&canonical, &alias_stem, &title)
        .map_err(|e| e.to_string())?;
    Ok(YoutubeJobAdded {
        video_id,
        url: canonical,
        title,
        added,
    })
}

/// UI: 유튜브 링크 + 자막(파일 또는 텍스트)으로 한글 자막 오버레이 독립 HTML 소스를 생성한다.
#[tauri::command]
pub async fn generate_youtube_html(
    url: String,
    srt_path: Option<String>,
    srt_text: Option<String>,
    title: Option<String>,
    paths: State<'_, Paths>,
) -> Result<YoutubeHtmlResult, String> {
    let video_id = extract_video_id(&url)
        .ok_or_else(|| "유효한 유튜브 링크 또는 11자리 영상 ID를 입력하세요.".to_string())?;

    let raw_srt = match (srt_path.as_deref().map(str::trim).filter(|s| !s.is_empty()), srt_text.as_deref()) {
        (Some(p), _) => std::fs::read_to_string(p).map_err(|e| format!("자막 파일 읽기 실패: {e}"))?,
        (None, Some(t)) if !t.trim().is_empty() => t.to_string(),
        _ => return Err("자막 파일(.srt)을 선택하거나 자막 내용을 입력하세요.".to_string()),
    };

    let cues = parse_srt_cues(&raw_srt);
    if cues.is_empty() {
        return Err("자막에서 유효한 타임코드(-->)를 찾지 못했습니다.".to_string());
    }

    let vid_clone = video_id.clone();
    let resolved_title = match title.map(|t| t.trim().to_string()).filter(|t| !t.is_empty()) {
        Some(t) => t,
        None => tokio::task::spawn_blocking(move || fetch_oembed_title(&vid_clone))
            .await
            .ok()
            .flatten()
            .unwrap_or_else(|| format!("YouTube {video_id}")),
    };

    let html_source = render_overlay_html(&video_id, &resolved_title, &cues);

    let out_path = if let Some(p) = srt_path.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let sp = Path::new(p);
        let dir = sp.parent().unwrap_or(Path::new("."));
        let stem = sp
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| video_id.clone());
        dir.join(format!("{stem}.overlay.html"))
    } else {
        let html_dir = paths.data_dir.join("html");
        std::fs::create_dir_all(&html_dir).map_err(|e| e.to_string())?;
        let safe = sanitize_filename(&resolved_title);
        html_dir.join(format!("{safe}_{video_id}.html"))
    };

    std::fs::write(&out_path, &html_source).map_err(|e| format!("HTML 저장 실패: {e}"))?;

    Ok(YoutubeHtmlResult {
        video_id,
        title: resolved_title,
        cue_count: cues.len(),
        html_path: out_path.to_string_lossy().to_string(),
        html_source,
    })
}

/// UI: 생성된 HTML 파일을 기본 브라우저로 연다.
#[tauri::command]
pub fn open_in_browser(path: String) -> Result<(), String> {
    let p = Path::new(&path);
    if !p.exists() {
        return Err(format!("파일을 찾을 수 없습니다: {path}"));
    }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt as _;
        std::process::Command::new("cmd")
            .args(["/c", "start", "", &path])
            .creation_flags(0x08000000)
            .spawn()
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}
