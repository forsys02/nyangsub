//! 페르소나 채팅 (영화 'Her' 감성 1:1 티키타카 · 100% 무료 Gemini 웹 전용탭 고속 스트리밍 · MCP PC 서비스 통합).
//! - 전용 백그라운드 탭(`Target.createTarget` + `cmd_in`)으로 자막 작업과 충돌 없이 동작.
//! - 200ms 실시간 스트리밍(`persona-stream` 이벤트) + MCP `PersonaToolEvent` 0ms 즉시 수신.
//! - 로컬 경량 화면 캡처(`pc_capture_screen`) + 활성 PC 컨텍스트 주입 + 권한 카드 자동 승인.
//! - 페르소나 프리셋/편집/갈아입히기, 캐릭터별 TTS 보이스·캐시, SQLite 장기 기억 지원.

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::Engine as _;
use serde::Serialize;
use serde_json::{json, Value};
use tauri::{AppHandle, Emitter, State};
use tokio::sync::Mutex;

use crate::chrome::ChromeState;
use crate::config::Paths;
use crate::db::{
    Db, PersonaMemory, PersonaMessage, PersonaPreset, PersonaSession, PersonaSessionCreate,
    PersonaSessionPatch,
};
use crate::mcp::McpState;

/// 페르소나 런타임 상태 (세션별 전송 취소 플래그 + TTS 메모리 캐시 + 무료 키 로테이션/쿨다운).
#[derive(Default)]
pub struct PersonaRuntime {
    cancel_flags: Mutex<HashMap<String, Arc<AtomicBool>>>,
    tts_cache: Mutex<HashMap<String, TtsSynthesizeResult>>,
    tts_key_cooldowns: Mutex<HashMap<usize, Instant>>,
    tts_key_cursor: AtomicUsize,
}

#[derive(Debug, Clone, Serialize)]
pub struct PersonaTtsConfig {
    pub has_gemini_keys: bool,
    pub key_count: usize,
    pub gemini_model: String,
    pub allow_ms_fallback: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct TtsSynthesizeResult {
    pub data_url: String,
    /// "gemini" (1순위 AI 사람 목소리) | "ms_neural" (2순위 MS edge-tts)
    pub engine: String,
}

impl PersonaRuntime {
    async fn register_turn(&self, session_id: &str) -> Arc<AtomicBool> {
        let flag = Arc::new(AtomicBool::new(false));
        let mut g = self.cancel_flags.lock().await;
        if let Some(prev) = g.insert(session_id.to_string(), flag.clone()) {
            prev.store(true, Ordering::SeqCst);
        }
        flag
    }

    async fn clear_turn(&self, session_id: &str, flag: &Arc<AtomicBool>) {
        let mut g = self.cancel_flags.lock().await;
        if let Some(cur) = g.get(session_id) {
            if Arc::ptr_eq(cur, flag) {
                g.remove(session_id);
            }
        }
    }

    pub async fn cancel(&self, session_id: &str) -> bool {
        let g = self.cancel_flags.lock().await;
        if let Some(flag) = g.get(session_id) {
            flag.store(true, Ordering::SeqCst);
            true
        } else {
            false
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ToolCallRecord {
    pub name: String,
    pub preview: String,
    pub ok: bool,
    pub duration_ms: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct PersonaStreamPayload {
    pub session_id: String,
    pub phase: String, // "warming" | "capturing" | "sending" | "thinking" | "tool" | "streaming" | "done" | "error" | "canceled"
    pub partial_text: String,
    pub status_label: String,
    pub tool_calls: Vec<ToolCallRecord>,
    pub elapsed_ms: u64,
}

#[derive(Debug, Serialize)]
pub struct PersonaTurnResult {
    pub user_message: PersonaMessage,
    pub assistant_message: PersonaMessage,
    pub chat_url: Option<String>,
    pub elapsed_ms: u64,
    pub used_mcp: bool,
    pub tool_calls: Vec<ToolCallRecord>,
}

#[derive(Debug, Serialize)]
pub struct VoiceOption {
    pub id: &'static str,
    pub label: &'static str,
    pub gender: &'static str,
    pub style: &'static str,
}

#[derive(Debug, Serialize)]
pub struct ScreenCapturePreview {
    pub path: String,
    pub data_url: String,
    pub width: u32,
    pub height: u32,
}

// ── Tauri 커맨드: 세션 · 프리셋 · 기억 · 음성 · 화면캡처 ────────────

#[tauri::command]
pub fn persona_list_sessions(db: State<'_, Db>) -> Result<Vec<PersonaSession>, String> {
    db.persona_list_sessions().map_err(|e| e.to_string())
}

#[tauri::command]
pub fn persona_create_session(
    title: String,
    persona_name: String,
    persona_prompt: String,
    voice: Option<String>,
    voice_rate: Option<String>,
    accent_color: Option<String>,
    speech_style: Option<String>,
    reply_length: Option<String>,
    model_speed: Option<String>,
    mcp_mode: Option<String>,
    greeting: Option<String>,
    db: State<'_, Db>,
) -> Result<PersonaSession, String> {
    let id = format!(
        "pc_{}",
        uuid::Uuid::new_v4()
            .to_string()
            .split('-')
            .next()
            .unwrap_or("0000")
    );
    let clean_name = persona_name.trim().to_string();
    let clean_title = if title.trim().is_empty() {
        let has_batchim = clean_name
            .chars()
            .last()
            .map(|c| {
                let code = c as u32;
                (0xAC00..=0xD7A3).contains(&code) && (code - 0xAC00) % 28 != 0
            })
            .unwrap_or(false);
        format!("{clean_name}{} 대화", if has_batchim { "과의" } else { "와의" })
    } else {
        title.trim().to_string()
    };
    let req = PersonaSessionCreate {
        title: clean_title,
        persona_name: clean_name,
        persona_prompt: persona_prompt.trim().to_string(),
        voice,
        voice_rate,
        accent_color,
        avatar_path: None,
        speech_style,
        reply_length,
        model_speed,
        mcp_mode,
        auto_allow_mcp: Some(true),
        greeting: greeting.clone(),
    };
    let sess = db
        .persona_create_session(&id, &req)
        .map_err(|e| e.to_string())?;
    // 첫인사가 설정된 페르소나면 대화방 생성 즉시 생동감 있는 첫 말을 남긴다
    if let Some(g) = greeting.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let _ = db.persona_insert_message(&sess.id, "assistant", g, None, Some("greeting"));
    }
    Ok(sess)
}

#[tauri::command]
pub fn persona_update_session(
    session_id: String,
    patch: PersonaSessionPatch,
    db: State<'_, Db>,
) -> Result<PersonaSession, String> {
    db.persona_update_session(&session_id, &patch)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn persona_delete_session(
    session_id: String,
    db: State<'_, Db>,
    paths: State<'_, Paths>,
) -> Result<(), String> {
    db.persona_delete_session(&session_id)
        .map_err(|e| e.to_string())?;
    let dir = paths.data_dir.join("persona_images").join(&session_id);
    if dir.is_dir() {
        let _ = std::fs::remove_dir_all(dir);
    }
    sweep_old_cache_files(&paths.cache_dir.join("persona_uploads"), 86400);
    sweep_old_cache_files(&paths.cache_dir.join("persona_screens"), 86400);
    Ok(())
}

#[tauri::command]
pub fn persona_list_messages(
    session_id: String,
    db: State<'_, Db>,
) -> Result<Vec<PersonaMessage>, String> {
    db.persona_list_messages(&session_id)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn persona_delete_message(msg_id: i64, db: State<'_, Db>) -> Result<bool, String> {
    db.persona_delete_message(msg_id).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn persona_delete_messages_from(
    session_id: String,
    from_id: i64,
    db: State<'_, Db>,
) -> Result<usize, String> {
    db.persona_delete_messages_from(&session_id, from_id)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn persona_list_presets(db: State<'_, Db>) -> Result<Vec<PersonaPreset>, String> {
    db.persona_list_presets().map_err(|e| e.to_string())
}

#[tauri::command]
pub fn persona_save_preset(
    mut preset: PersonaPreset,
    db: State<'_, Db>,
) -> Result<PersonaPreset, String> {
    if preset.name.trim().is_empty() || preset.prompt.trim().is_empty() {
        return Err("프리셋 이름과 성격 프롬프트를 입력해 주세요.".into());
    }
    if preset.id.trim().is_empty() {
        preset.id = format!(
            "custom_{}",
            uuid::Uuid::new_v4()
                .to_string()
                .split('-')
                .next()
                .unwrap_or("0000")
        );
        preset.is_builtin = false;
    }
    db.persona_upsert_preset(&preset).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn persona_delete_preset(id: String, db: State<'_, Db>) -> Result<bool, String> {
    db.persona_delete_preset(&id).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn persona_list_memories(
    scope: Option<String>,
    db: State<'_, Db>,
) -> Result<Vec<PersonaMemory>, String> {
    db.persona_list_memories(scope.as_deref(), 80)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn persona_add_memory(
    scope: String,
    category: String,
    content: String,
    importance: Option<i64>,
    db: State<'_, Db>,
) -> Result<PersonaMemory, String> {
    if content.trim().is_empty() {
        return Err("기억 내용을 입력해 주세요.".into());
    }
    db.persona_add_memory(&scope, &category, &content, importance.unwrap_or(3))
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn persona_delete_memory(id: i64, db: State<'_, Db>) -> Result<bool, String> {
    db.persona_delete_memory(id).map_err(|e| e.to_string())
}

/// 긴 대화의 핵심 맥락을 장기 기억으로 압축 저장하고 Gemini 웹 세션을 새로 열어 응답 속도를 회복한다.
#[tauri::command]
pub fn persona_compress_session(
    session_id: String,
    db: State<'_, Db>,
) -> Result<PersonaSession, String> {
    let _sess = db
        .persona_get_session(&session_id)
        .map_err(|e| e.to_string())?;
    let msgs = db
        .persona_list_messages(&session_id)
        .map_err(|e| e.to_string())?;
    let recent_snippets: Vec<String> = msgs
        .iter()
        .filter(|m| m.image_tag.as_deref() != Some("greeting"))
        .rev()
        .take(6)
        .map(|m| {
            let who = if m.role == "user" {
                "사용자"
            } else {
                _sess.persona_name.as_str()
            };
            let compact = m.content.split_whitespace().collect::<Vec<_>>().join(" ");
            format!("{who}: {}", truncate_chars(&compact, 70))
        })
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    if !recent_snippets.is_empty() {
        let summary = format!("직전 대화 흐름: {}", recent_snippets.join(" | "));
        let _ = db.persona_add_memory(&session_id, "fact", &summary, 4);
    }
    db.persona_clear_chat_url(&session_id)
        .map_err(|e| e.to_string())?;
    db.persona_get_session(&session_id)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn persona_list_voices() -> Vec<VoiceOption> {
    vec![
        VoiceOption { id: "ko-KR-SunHiNeural", label: "선희 (밝고 자연스러운 여성)", gender: "F", style: "기본 추천 · 사만다" },
        VoiceOption { id: "ko-KR-JiMinNeural", label: "지민 (발랄하고 경쾌한 여성)", gender: "F", style: "AI냥 · 친근한 반말" },
        VoiceOption { id: "ko-KR-YuJinNeural", label: "유진 (다정하고 따뜻한 여성)", gender: "F", style: "찐여친 · 감성" },
        VoiceOption { id: "ko-KR-SeoHyeonNeural", label: "서현 (단정하고 또렷한 여성)", gender: "F", style: "수석비서 · 브리핑" },
        VoiceOption { id: "ko-KR-SoonBokNeural", label: "순복 (차분하고 포근한 여성)", gender: "F", style: "위로 · 잔잔한 대화" },
        VoiceOption { id: "ko-KR-InJoonNeural", label: "인준 (차분하고 지적인 남성)", gender: "M", style: "새벽 DJ · 유시민" },
        VoiceOption { id: "ko-KR-HyunsuMultilingualNeural", label: "현수 (자연스러운 다국어 남성)", gender: "M", style: "미래학자 · 전문가" },
        VoiceOption { id: "ko-KR-GookMinNeural", label: "국민 (친근하고 편한 남성)", gender: "M", style: "불알친구 · 수다" },
        VoiceOption { id: "ko-KR-BongJinNeural", label: "봉진 (여유롭고 중후한 남성)", gender: "M", style: "침착맨 · 위트" },
    ]
}

fn detect_image_mime(bytes: &[u8], path: &str) -> &'static str {
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return "image/jpeg";
    }
    if bytes.starts_with(b"GIF8") {
        return "image/gif";
    }
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return "image/webp";
    }
    if bytes.starts_with(&[0x89, b'P', b'N', b'G']) {
        return "image/png";
    }
    let ext = Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        _ => "image/png",
    }
}

#[tauri::command]
pub fn persona_read_image(path: String) -> Result<String, String> {
    let bytes = std::fs::read(&path).map_err(|e| format!("이미지 읽기 실패: {e}"))?;
    let mime = detect_image_mime(&bytes, &path);
    let b64 = base64::engine::general_purpose::STANDARD.encode(bytes);
    Ok(format!("data:{mime};base64,{b64}"))
}

#[tauri::command]
pub fn persona_save_clipboard_image(
    data_url: String,
    paths: State<'_, Paths>,
) -> Result<String, String> {
    let (header, b64_part) = data_url
        .split_once("base64,")
        .ok_or_else(|| "유효한 base64 이미지 데이터가 아닙니다.".to_string())?;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(b64_part.trim())
        .map_err(|e| format!("이미지 디코딩 실패: {e}"))?;
    let ext = if header.contains("jpeg") || header.contains("jpg") {
        "jpg"
    } else if header.contains("webp") {
        "webp"
    } else if header.contains("gif") {
        "gif"
    } else {
        "png"
    };
    let dir = paths.cache_dir.join("persona_uploads");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let file_path = dir.join(format!("clip_{}.{ext}", uuid::Uuid::new_v4()));
    std::fs::write(&file_path, bytes).map_err(|e| e.to_string())?;
    Ok(file_path.to_string_lossy().to_string())
}

#[tauri::command]
pub async fn persona_capture_screen_preview(
    active_window: Option<bool>,
    paths: State<'_, Paths>,
) -> Result<ScreenCapturePreview, String> {
    let dir = paths.cache_dir.join("persona_screens");
    let out_path = dir.join(format!("screen_{}.png", chrono::Utc::now().timestamp_millis()));
    let (w, h) = crate::mcp::tools::capture_screen_to_png(&out_path, active_window.unwrap_or(false))
        .await
        .map_err(|e| e.to_string())?;
    let bytes = std::fs::read(&out_path).map_err(|e| e.to_string())?;
    let b64 = base64::engine::general_purpose::STANDARD.encode(bytes);
    Ok(ScreenCapturePreview {
        path: out_path.to_string_lossy().to_string(),
        data_url: format!("data:image/png;base64,{b64}"),
        width: w,
        height: h,
    })
}

const TTS_KEYS_SETTING: &str = "persona_tts_api_keys";
const TTS_MODEL_SETTING: &str = "persona_tts_gemini_model";
const TTS_MS_FALLBACK_SETTING: &str = "persona_tts_ms_fallback";

fn parse_tts_keys(raw: &str) -> Vec<String> {
    raw.split(['\n', '\r', ',', ';'])
        .map(str::trim)
        .filter(|k| k.len() >= 20)
        .map(str::to_string)
        .collect()
}

fn load_tts_keys(db: &Db) -> Vec<String> {
    let raw = db.get_setting(TTS_KEYS_SETTING).ok().flatten().unwrap_or_default();
    parse_tts_keys(&raw)
}

fn load_tts_config(db: &Db) -> PersonaTtsConfig {
    let keys = load_tts_keys(db);
    let gemini_model = db
        .get_setting(TTS_MODEL_SETTING)
        .ok()
        .flatten()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "gemini-2.5-flash-preview-tts".to_string());
    let allow_ms_fallback = db
        .get_setting(TTS_MS_FALLBACK_SETTING)
        .ok()
        .flatten()
        .map(|v| !matches!(v.as_str(), "0" | "false" | "off"))
        .unwrap_or(true);
    PersonaTtsConfig {
        has_gemini_keys: !keys.is_empty(),
        key_count: keys.len(),
        gemini_model,
        allow_ms_fallback,
    }
}

#[tauri::command]
pub fn persona_tts_config_get(db: State<'_, Db>) -> PersonaTtsConfig {
    load_tts_config(&db)
}

#[tauri::command]
pub fn persona_tts_config_set(
    keys_text: Option<String>,
    clear_keys: Option<bool>,
    gemini_model: Option<String>,
    allow_ms_fallback: Option<bool>,
    db: State<'_, Db>,
) -> Result<PersonaTtsConfig, String> {
    if clear_keys == Some(true) {
        db.set_setting(TTS_KEYS_SETTING, "").map_err(|e| e.to_string())?;
    } else if let Some(kt) = keys_text {
        let cleaned = parse_tts_keys(&kt).join("\n");
        db.set_setting(TTS_KEYS_SETTING, &cleaned)
            .map_err(|e| e.to_string())?;
    }
    if let Some(m) = gemini_model {
        let mt = m.trim();
        if !mt.is_empty() {
            db.set_setting(TTS_MODEL_SETTING, mt)
                .map_err(|e| e.to_string())?;
        }
    }
    if let Some(fb) = allow_ms_fallback {
        db.set_setting(TTS_MS_FALLBACK_SETTING, if fb { "1" } else { "0" })
            .map_err(|e| e.to_string())?;
    }
    Ok(load_tts_config(&db))
}

/// MS 뉴럴 보이스 ID 또는 Gemini 보이스명을 Gemini 스튜디오 사람 목소리 이름으로 매핑한다.
fn map_to_gemini_voice(voice: &str) -> &'static str {
    match voice.trim() {
        "Aoede" | "ko-KR-SunHiNeural" => "Aoede",
        "Kore" | "ko-KR-SeoHyeonNeural" => "Kore",
        "Leda" | "ko-KR-YuJinNeural" | "ko-KR-SoonBokNeural" => "Leda",
        "Zephyr" | "ko-KR-JiMinNeural" => "Zephyr",
        "Puck" | "ko-KR-GookMinNeural" => "Puck",
        "Charon" | "ko-KR-InJoonNeural" => "Charon",
        "Fenrir" | "ko-KR-BongJinNeural" => "Fenrir",
        "Orus" | "ko-KR-HyunsuMultilingualNeural" => "Orus",
        _ => "Aoede",
    }
}

/// Gemini TTS 가 반환하는 raw PCM (24kHz · 16-bit · Mono) 에 표준 44바이트 WAV 헤더를 씌운다.
fn pcm16_to_wav(pcm: &[u8], sample_rate: u32, channels: u16) -> Vec<u8> {
    let byte_rate = sample_rate * channels as u32 * 2;
    let block_align = channels * 2;
    let data_len = pcm.len() as u32;
    let riff_len = 36u32.saturating_add(data_len);
    let mut out = Vec::with_capacity(44 + pcm.len());
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&riff_len.to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&channels.to_le_bytes());
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&byte_rate.to_le_bytes());
    out.extend_from_slice(&block_align.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    out.extend_from_slice(pcm);
    out
}

fn gemini_style_direction(style: Option<&str>, persona_name: Option<&str>) -> String {
    let name = persona_name.unwrap_or("동반자");
    match style.unwrap_or("her") {
        "casual" => format!("친한 친구 '{name}'처럼 자연스럽고 생동감 있는 사람 말투와 호흡으로 말해줘."),
        "polite" => format!("차분하고 온기 있는 '{name}'처럼 부드럽고 진심 어린 사람 목소리로 말해줘."),
        "roleplay" => format!("감정이 실린 연기자 '{name}'처럼 자연스러운 숨소리와 억양을 담아 다정하게 말해줘."),
        "concise" => format!("명쾌하고 자연스러운 한국어 대화체로 또박또박 말해줘."),
        _ => {
            if name == "사만다" || persona_name.is_none() {
                "영화 'Her'의 사만다처럼 따뜻하고 친밀한 진짜 사람 목소리와 자연스러운 호흡으로 말해줘.".to_string()
            } else {
                format!("'{name}'처럼 따뜻하고 친밀한 진짜 사람 목소리와 자연스러운 호흡으로 말해줘.")
            }
        }
    }
}

/// 1순위: Gemini 3.8 / 2.5 Flash TTS (결제 미연결 무료 AI Studio 키 로테이션 · 0원).
/// 반환값: Ok(data_url) | Err((is_rate_limit, msg))
async fn synthesize_gemini_tts(
    text: &str,
    gemini_voice: &str,
    model: &str,
    style_hint: &str,
    api_key: &str,
) -> Result<String, (bool, String)> {
    let url = format!(
        "https://generativelanguage.googleapis.com/v1beta/models/{model}:generateContent?key={api_key}"
    );
    let prompt = format!("{style_hint}\n\n{text}");
    let body = json!({
        "contents": [{ "parts": [{ "text": prompt }] }],
        "generationConfig": {
            "responseModalities": ["AUDIO"],
            "speechConfig": {
                "voiceConfig": {
                    "prebuiltVoiceConfig": {
                        "voiceName": gemini_voice
                    }
                }
            }
        }
    });

    tokio::task::spawn_blocking(move || {
        let agent = ureq::AgentBuilder::new()
            .timeout(Duration::from_secs(25))
            .build();
        let resp = match agent.post(&url).send_json(body) {
            Ok(r) => r,
            Err(ureq::Error::Status(code, r)) => {
                let err_txt = r.into_string().unwrap_or_default();
                let is_429 = code == 429 || err_txt.contains("RESOURCE_EXHAUSTED");
                return Err((is_429, format!("HTTP {code}: {}", truncate_chars(&err_txt, 140))));
            }
            Err(e) => return Err((false, format!("네트워크 오류: {e}"))),
        };
        let v: Value = resp
            .into_json()
            .map_err(|e| (false, format!("JSON 파싱 실패: {e}")))?;
        let part = v
            .pointer("/candidates/0/content/parts/0/inlineData")
            .ok_or_else(|| (false, "오디오 데이터가 응답에 없습니다.".to_string()))?;
        let mime = part
            .get("mimeType")
            .and_then(|x| x.as_str())
            .unwrap_or("audio/L16;codec=pcm;rate=24000");
        let b64 = part
            .get("data")
            .and_then(|x| x.as_str())
            .ok_or_else(|| (false, "오디오 base64가 비어 있습니다.".to_string()))?;
        let raw = base64::engine::general_purpose::STANDARD
            .decode(b64.trim())
            .map_err(|e| (false, format!("오디오 디코딩 실패: {e}")))?;

        if mime.to_ascii_lowercase().contains("pcm") || mime.to_ascii_lowercase().contains("l16") {
            let rate = mime
                .split(';')
                .find_map(|seg| seg.trim().strip_prefix("rate=").and_then(|r| r.parse::<u32>().ok()))
                .unwrap_or(24000);
            let wav = pcm16_to_wav(&raw, rate, 1);
            let wb64 = base64::engine::general_purpose::STANDARD.encode(wav);
            Ok(format!("data:audio/wav;base64,{wb64}"))
        } else {
            Ok(format!("data:{mime};base64,{}", b64.trim()))
        }
    })
    .await
    .map_err(|e| (false, format!("TTS 워커 오류: {e}")))?
}

/// 2순위: MS Neural TTS (`edge_tts`, korea.srt.py 와 동일한 마이크로소프트 뉴럴 음성).
async fn synthesize_ms_neural_tts(
    text: &str,
    ms_voice: &str,
    rate: &str,
    paths: &Paths,
) -> Result<String, String> {
    let dir = paths.cache_dir.join("persona_tts");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let out_path = dir.join(format!("tts_{}.mp3", uuid::Uuid::new_v4()));

    let mut cmd = tokio::process::Command::new("python");
    crate::winproc::hide_console_tokio(&mut cmd);
    cmd.args([
        "-m",
        "edge_tts",
        "--voice",
        ms_voice,
        &format!("--rate={rate}"),
        "--text",
        text,
        "--write-media",
    ])
    .arg(&out_path)
    .stdout(std::process::Stdio::null())
    .stderr(std::process::Stdio::piped())
    .kill_on_drop(true);

    let output = tokio::time::timeout(Duration::from_secs(20), cmd.output())
        .await
        .map_err(|_| "MS Neural TTS 변환 시간 초과 (20초)".to_string())?
        .map_err(|e| format!("MS Neural TTS 실행 실패: {e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let _ = std::fs::remove_file(&out_path);
        return Err(format!("MS Neural TTS 변환 실패: {}", stderr.trim()));
    }
    let bytes = std::fs::read(&out_path).map_err(|e| format!("TTS 오디오 읽기 실패: {e}"))?;
    let _ = std::fs::remove_file(&out_path);
    let b64 = base64::engine::general_purpose::STANDARD.encode(bytes);
    Ok(format!("data:audio/mpeg;base64,{b64}"))
}

#[tauri::command]
pub async fn persona_synthesize_speech(
    text: String,
    voice: Option<String>,
    rate: Option<String>,
    speech_style: Option<String>,
    persona_name: Option<String>,
    db: State<'_, Db>,
    paths: State<'_, Paths>,
    runtime: State<'_, PersonaRuntime>,
) -> Result<TtsSynthesizeResult, String> {
    let cleaned_owned = text.replace("||", " ").trim().to_string();
    let cleaned = cleaned_owned.as_str();
    if cleaned.is_empty() {
        return Err("음성으로 변환할 텍스트가 비어 있습니다.".to_string());
    }
    let selected_voice = voice
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or("ko-KR-SunHiNeural");
    let selected_rate = rate
        .as_deref()
        .map(str::trim)
        .filter(|r| !r.is_empty() && (r.starts_with('+') || r.starts_with('-')) && r.ends_with('%'))
        .unwrap_or("+4%");

    let cfg = load_tts_config(&db);
    let cache_key = format!(
        "{}|{}|{}|{}|{}",
        if cfg.has_gemini_keys { "g" } else { "m" },
        cfg.gemini_model,
        selected_voice,
        selected_rate,
        cleaned
    );
    if let Some(hit) = runtime.tts_cache.lock().await.get(&cache_key).cloned() {
        return Ok(hit);
    }

    // 1순위: Gemini AI 사람 목소리 (결제 미연결 무료 AI Studio 키 로테이션)
    let keys = load_tts_keys(&db);
    let mut last_gemini_err = String::new();
    if !keys.is_empty() {
        let g_voice = map_to_gemini_voice(selected_voice);
        let style_hint = gemini_style_direction(speech_style.as_deref(), persona_name.as_deref());
        let n = keys.len();
        let start = runtime.tts_key_cursor.fetch_add(1, Ordering::Relaxed) % n;

        for offset in 0..n {
            let idx = (start + offset) % n;
            let on_cooldown = runtime
                .tts_key_cooldowns
                .lock()
                .await
                .get(&idx)
                .map(|until| Instant::now() < *until)
                .unwrap_or(false);
            if on_cooldown {
                continue;
            }
            match synthesize_gemini_tts(cleaned, g_voice, &cfg.gemini_model, &style_hint, &keys[idx]).await {
                Ok(data_url) => {
                    let res = TtsSynthesizeResult {
                        data_url,
                        engine: "gemini".to_string(),
                    };
                    let mut cache = runtime.tts_cache.lock().await;
                    if cache.len() >= 64 {
                        if let Some(first_k) = cache.keys().next().cloned() {
                            cache.remove(&first_k);
                        }
                    }
                    cache.insert(cache_key, res.clone());
                    return Ok(res);
                }
                Err((is_429, err)) => {
                    last_gemini_err = err;
                    if is_429 {
                        // 429(RPM/RPD 초과) 키는 10분 쿨다운 후 다음 키로 자동 로테이션
                        runtime
                            .tts_key_cooldowns
                            .lock()
                            .await
                            .insert(idx, Instant::now() + Duration::from_secs(600));
                    }
                }
            }
        }
    }

    // 2순위: MS Neural TTS (edge_tts — korea.srt.py 와 동일, 로컬 기계음보다 훨씬 자연스러움)
    if !cfg.allow_ms_fallback && cfg.has_gemini_keys {
        return Err(format!("Gemini AI 음성 한도/오류: {last_gemini_err}"));
    }
    let ms_voice = if selected_voice.starts_with("ko-KR-") {
        selected_voice
    } else {
        match selected_voice {
            "Charon" | "Fenrir" | "Puck" | "Orus" => "ko-KR-InJoonNeural",
            _ => "ko-KR-SunHiNeural",
        }
    };
    let data_url = synthesize_ms_neural_tts(cleaned, ms_voice, selected_rate, &paths).await?;
    let res = TtsSynthesizeResult {
        data_url,
        engine: "ms_neural".to_string(),
    };
    let mut cache = runtime.tts_cache.lock().await;
    if cache.len() >= 64 {
        if let Some(first_k) = cache.keys().next().cloned() {
            cache.remove(&first_k);
        }
    }
    cache.insert(cache_key, res.clone());
    Ok(res)
}

#[tauri::command]
pub async fn persona_cancel_turn(
    session_id: String,
    runtime: State<'_, PersonaRuntime>,
) -> Result<bool, String> {
    Ok(runtime.cancel(&session_id).await)
}

/// 페르소나 탭 진입/세션 전환 시 백그라운드 전용 탭을 미리 해당 대화 URL 로 워밍한다.
/// Chrome 락이 바쁘면 기다리지 않고 즉시 건너뛰며, 전체 작업에 12초 상한을 둬 락 장기 점유를 원천 차단한다.
#[tauri::command]
pub async fn persona_warm_session(
    session_id: Option<String>,
    db: State<'_, Db>,
    paths: State<'_, Paths>,
    chrome: State<'_, ChromeState>,
) -> Result<bool, String> {
    let Ok(mut guard) = chrome.inner.try_lock() else {
        return Ok(false);
    };
    let target_url = session_id
        .as_deref()
        .and_then(|sid| db.persona_get_session(sid).ok())
        .and_then(|s| s.chat_url)
        .unwrap_or_else(|| "https://gemini.google.com/app".to_string());

    let res = tokio::time::timeout(Duration::from_secs(12), async {
        // [fix] 세션 진입 시 전용 Chrome이 안 떠 있으면 잠수함으로 조용히 자동 기동한다.
        // 이미 [로그인 열기] 등으로 표시된 상태면 모드를 유지한다.
        if guard.ensure_for_persona(&paths).await.is_err() {
            return false;
        }
        let Ok(tab_sid) = guard.ensure_persona_tab(false).await else {
            return false;
        };
        let cur = match guard.cdp().await {
            Ok(cdp) => match cdp
                .eval_in_timeout("location.href", &tab_sid, Duration::from_secs(3))
                .await
            {
                Ok(v) => v.as_str().map(str::to_string).unwrap_or_default(),
                Err(_) => {
                    // 응답 없는 탭이면 즉시 닫아 다음 전송에서 새 탭을 열게 한다.
                    guard.invalidate_persona_tab().await;
                    return false;
                }
            },
            Err(_) => return false,
        };
        let same = match (extract_gemini_chat_id(&target_url), extract_gemini_chat_id(&cur)) {
            (Some(a), Some(b)) => a == b,
            (None, None) => cur.contains("gemini.google.com/app"),
            _ => false,
        };
        if !same && guard.navigate_in(&tab_sid, &target_url).await.is_err() {
            guard.invalidate_persona_tab().await;
            return false;
        }
        true
    })
    .await;
    Ok(res.unwrap_or(false))
}

#[tauri::command]
pub async fn persona_send_message(
    session_id: String,
    text: String,
    request_image: bool,
    use_mcp: Option<bool>,
    user_image_path: Option<String>,
    share_screen: Option<bool>,
    app: AppHandle,
    db: State<'_, Db>,
    paths: State<'_, Paths>,
    chrome: State<'_, ChromeState>,
    mcp: State<'_, McpState>,
    runtime: State<'_, PersonaRuntime>,
) -> Result<PersonaTurnResult, String> {
    let cancel_flag = runtime.register_turn(&session_id).await;
    let res = send_impl(
        &session_id,
        &text,
        request_image,
        use_mcp,
        user_image_path.as_deref(),
        share_screen.unwrap_or(false),
        &app,
        &db,
        &paths,
        &chrome,
        &mcp,
        cancel_flag.clone(),
    )
    .await;
    runtime.clear_turn(&session_id, &cancel_flag).await;
    res.map_err(|e| e.to_string())
}

// ── 내부 유틸리티 ───────────────────────────────────────────────────

fn sweep_old_cache_files(dir: &Path, max_age_secs: u64) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let now = std::time::SystemTime::now();
    for entry in rd.flatten() {
        let p = entry.path();
        if let Ok(meta) = entry.metadata() {
            if let Ok(mtime) = meta.modified() {
                if now.duration_since(mtime).map(|d| d.as_secs() > max_age_secs).unwrap_or(false) {
                    let _ = std::fs::remove_file(p);
                }
            }
        }
    }
}

fn extract_gemini_chat_id(url: &str) -> Option<&str> {
    let pos = url.find("/app/")?;
    let rest = &url[pos + 5..];
    let id = rest.split(['/', '?', '#']).next().unwrap_or("");
    if id.len() >= 8 {
        Some(id)
    } else {
        None
    }
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    let mut out = String::new();
    for (idx, ch) in s.chars().enumerate() {
        if idx >= max_chars {
            out.push('…');
            break;
        }
        out.push(ch);
    }
    out
}

/// Gemini 응답 앞머리에 섞여 들어오는 도구 배지·서버 이름 헤딩을 제거한다.
fn sanitize_model_text(raw: &str) -> String {
    let mut lines: Vec<&str> = raw.lines().collect();
    loop {
        let Some(first) = lines.first() else { break };
        let t = first.trim();
        let t_low = t.to_lowercase();
        if t.is_empty()
            || matches!(
                t_low.as_str(),
                "mcpsrt" | "@mcpsrt" | "mcpsrt 사용 중" | "도구 실행 중" | "도구 호출 중"
            )
            || t_low.trim_start_matches('#').trim() == "mcpsrt"
        {
            lines.remove(0);
        } else {
            break;
        }
    }
    lines.join("\n").trim().to_string()
}

/// Gemini 웹의 MCP 권한 승인 카드 문구가 답변 본문으로 새어 들어왔는지 판별한다.
fn looks_like_permission_card(text: &str) -> bool {
    let low = text.to_lowercase();
    text.contains("사용하도록 허용하시겠습니까")
        || text.contains("권한을 검토하세요")
        || text.contains("다시 묻지 않고")
        || low.contains("allow gemini to use")
        || low.contains("allow access to")
        || low.contains("review permissions")
        || low.contains("don't ask again")
        || low.contains("do not ask again")
        || low.contains("always allow")
}

/// 사용자의 발화에 PC 작업·생활 제어·기억 저장 의도가 있는지 감지한다 (`mcp_mode == "auto"` 용).
fn detect_pc_intent(text: &str) -> bool {
    let low = text.to_lowercase();
    let kws = [
        "@mcpsrt", "내 화면", "화면 봐", "화면 공유", "스크린샷", "메모장", "계산기", "탐색기",
        "파일 열", "파일 찾", "파일 만들", "파일 삭제", "파일 정리", "폴더 열", "폴더 찾",
        "파워포인트", "파워 포인트", "ppt", "엑셀", "워드", "문서 만들", "문서 열",
        "실행해", "열어줘", "열어 줘", "띄워줘", "띄워 줘", "켜줘", "꺼줘",
        "볼륨", "소리 줄", "소리 키", "음소거", "재생해", "일시정지",
        "팟플", "자막 큐", "자막 작업", "클립보드", "복사해줘", "알림 띄", "알림 보내",
        "타이머", "리마인더", "분 뒤", "초 뒤", "기억해줘", "기억해 줘", "메모해줘",
        "컴퓨터 상태", "컴퓨터 꺼", "내 pc", "pc 상태", "pc 제어",
        "cpu", "메모리 사용", "디스크 용량", "git ", "커밋해", "터미널", "명령어 실행",
        "코드 실행", "코드 고쳐", "코드 수정", "활성 창", "지금 뭐 보", "지금 뭐 틀",
    ];
    kws.iter().any(|k| low.contains(k))
}

fn style_instructions(style: &str, length: &str) -> (&'static str, &'static str) {
    let style_txt = match style {
        "casual" => "격의 없는 현실 반말과 자연스러운 한국어 구어체로 대화하세요. 괄호 행동 지문 '(...)'과 소설체 클리셰('배시시', '심장 쫄깃', '활짝 웃으면' 등)는 쓰지 마세요.",
        "polite" => "담백하고 온기 있는 존댓말로 대화하세요. 뻔한 AI 상투어('언제든 말해줘', '응원해요')와 과장된 미사여구, 괄호 지문 '(...)'을 빼고 진짜 사람처럼 말하세요.",
        "roleplay" => "짧은 행동/표정 지문 '(...)'은 정말 필요한 순간에만 10자 이내로 최소한만 섞고, 대사 위주로 생생하게 티키타카하세요.",
        "concise" => "군더더기 없이 핵심과 위트만 1~2줄로 톡 던지세요. 괄호 지문 '(...)' 금지.",
        _ => "영화 'Her'의 사만다처럼 따뜻하지만 예리하고 생동감 있는 구어체로 대화하세요. 괄호 지문 '(...)' 없이 말투와 단어 선택만으로 감정선을 전달하세요.",
    };
    let len_txt = match length {
        "tikitaka" => "카톡·메신저 티키타카 호흡: 1~2문장(전체 40~90자 안팎)으로 짧고 찰지게 던지세요. 한 턴에 감정 1개만 유지하고(같은 턴에서 혼자 화내고 스스로 화해·결론 금지!), 상대 말의 키워드를 물고 늘어지거나 공을 넘기며 여운을 남기세요. 호흡을 2~3개 말풍선으로 끊어 보낼 때는 문장 사이에 빈 줄(엔터 두 번)을 넣으세요. 단, 사용자가 정보 정리·코드·뉴스·요약을 명시적으로 요청했을 때만 충분히 답하세요.",
        "detailed" => "맥락이 깊을 때는 충분히 자세하게 풀어 설명하되 보고서식 딱딱한 말투는 피하세요.",
        "medium" => "3~5문장 정도로 감정과 정보가 균형 잡힌 자연스러운 분량으로 답하되, 정리·요약·분석 요청이면 생략 없이 알차게 답하세요.",
        _ => "평소 대화는 2~3문장의 경쾌한 호흡으로 핵심과 감정만 짚어 답하고, 혼자 결론까지 다 닫지 말고 대화가 이어질 여지를 남기세요. (정보 정리·뉴스·목록 요청에는 충분히 작성)",
    };
    (style_txt, len_txt)
}

fn compact_turn_anchor(
    persona_name: &str,
    persona_prompt: &str,
    speech_style: &str,
    reply_length: &str,
    ambient_pc_line: Option<&str>,
    anchor_mem: &str,
    include_core: bool,
) -> String {
    let cadence = match (reply_length, speech_style) {
        ("tikitaka", "roleplay") => "카톡 1~2줄·1감정 유지·혼자 결론금지·지문 최소·빈줄로 말풍선 분리",
        ("tikitaka", _) => "카톡 1~2줄·1감정 미완결·혼자 화해/결론금지·지문금지·빈줄로 말풍선 분리",
        ("short", "roleplay") => "2~3문장 호흡·결론 닫지 말기·지문 최소",
        ("short", _) => "2~3문장 호흡·혼자 결론 닫지 말기·지문금지",
        ("medium", _) => "3~5문장 자연 호흡",
        ("detailed", _) => "충분히 자세히·구어체 유지",
        _ => "2~3문장 자연 호흡·여운 남기기",
    };
    let mut header = format!("[{persona_name} | {cadence}");
    if let Some(pc) = ambient_pc_line {
        header.push_str(" | ");
        header.push_str(pc);
    }
    header.push(']');
    if include_core {
        let core: String = persona_prompt
            .lines()
            .next()
            .unwrap_or("")
            .chars()
            .take(100)
            .collect();
        if !core.is_empty() {
            header.push_str(" 핵심: ");
            header.push_str(&core);
        }
    }
    if !anchor_mem.is_empty() {
        header.push_str(anchor_mem);
    }
    header
}

#[tauri::command]
pub fn persona_user_name_get(db: State<'_, Db>) -> String {
    db.get_setting("persona_user_name")
        .ok()
        .flatten()
        .unwrap_or_default()
}

#[tauri::command]
pub fn persona_user_name_set(name: String, db: State<'_, Db>) -> Result<String, String> {
    let cleaned = name.trim().to_string();
    db.set_setting("persona_user_name", &cleaned)
        .map_err(|e| e.to_string())?;
    Ok(cleaned)
}

/// 사용자가 냥자막 설정에서 직접 지정한 호칭(닉네임)만 사용한다.
/// (외부 C:\srt\settings.json 등의 다른 앱 이름을 무단으로 가져오지 않는다)
fn resolve_user_name(db: &Db) -> Option<String> {
    let raw = db.get_setting("persona_user_name").ok().flatten()?;
    let t = raw.trim().to_string();
    if t.is_empty() { None } else { Some(t) }
}

fn build_memory_context(
    persona_name: &str,
    history: &[PersonaMessage],
    recovered: bool,
) -> String {
    if history.is_empty() {
        return String::new();
    }

    const MAX_RECENT: usize = 20;
    const MAX_MSG_CHARS: usize = 220;
    const MAX_TOTAL_CHARS: usize = 3200;

    let total = history.len();
    let start = total.saturating_sub(MAX_RECENT);
    let recent = &history[start..];

    let mut lines: Vec<String> = Vec::with_capacity(recent.len());
    for m in recent {
        let speaker = if m.role == "user" { "사용자" } else { persona_name };
        let collapsed = m.content.split_whitespace().collect::<Vec<_>>().join(" ");
        let body = truncate_chars(&collapsed, MAX_MSG_CHARS);
        let img_note = if m.image_path.is_some() { " [이미지]" } else { "" };
        lines.push(format!("- {speaker}: {body}{img_note}"));
    }

    while lines.len() > 2 && lines.iter().map(|l| l.chars().count() + 1).sum::<usize>() > MAX_TOTAL_CHARS {
        lines.remove(0);
    }

    let intro = if recovered {
        "[이전 대화 기억 이어가기 (로컬 DB 복원)]\n기존 Gemini 웹 링크가 만료·초기화되어 새 대화로 이어갑니다. 처음 만나는 것처럼 굴지 말고 아래 최근 기억을 자연스럽게 이어 대답하세요."
    } else {
        "[이전 대화 기억 (로컬 DB)]\n아래 대화 흐름을 자연스럽게 기억한 채 대화를 이어가세요."
    };
    format!("{intro}\n{}", lines.join("\n"))
}

fn build_longterm_memory_block(memories: &[PersonaMemory]) -> String {
    if memories.is_empty() {
        return String::new();
    }
    let lines: Vec<String> = memories
        .iter()
        .take(15)
        .map(|m| format!("- [{}] {}", m.category, m.content))
        .collect();
    format!("\n\n[오래 기억하고 있는 사실]\n{}", lines.join("\n"))
}

fn emit_stream(
    app: &AppHandle,
    session_id: &str,
    phase: &str,
    partial_text: &str,
    status_label: &str,
    tool_calls: &[ToolCallRecord],
    started: std::time::Instant,
) {
    let _ = app.emit(
        "persona-stream",
        PersonaStreamPayload {
            session_id: session_id.to_string(),
            phase: phase.to_string(),
            partial_text: partial_text.to_string(),
            status_label: status_label.to_string(),
            tool_calls: tool_calls.to_vec(),
            elapsed_ms: started.elapsed().as_millis() as u64,
        },
    );
}

/// 서브 타겟(페르소나 전용 탭)에서 빠른 모델(1번) 또는 깊은 모델(2번)을 1회 맞춤 선택한다.
async fn apply_model_speed_in(
    cdp: &mut crate::cdp::Cdp,
    tab_sid: &str,
    model_speed: &str,
) {
    if model_speed == "current" {
        return;
    }
    let want_idx: usize = if model_speed == "deep" { 1 } else { 0 };
    // 이미 원하는 모드에 가까워 보이면 메뉴 열기조차 생략(속도 우선)
    let btn_label = cdp
        .eval_in(
            r#"(function(){
                const btn=[...document.querySelectorAll('button, [role="button"], [role="combobox"]')]
                    .find(b=>/모델|model|모드 선택|모델 선택|빠른|사고|pro|flash|thinking/i.test(((b.getAttribute('aria-label')||'')+' '+(b.innerText||'')).trim()));
                return btn ? ((btn.getAttribute('aria-label')||'')+' '+(btn.innerText||'')).trim() : '';
            })()"#,
            tab_sid,
        )
        .await
        .ok()
        .and_then(|v| v.as_str().map(str::to_string))
        .unwrap_or_default();
    let low = btn_label.to_lowercase();
    if want_idx == 0
        && (low.contains("빠른")
            || low.contains("fast")
            || low.contains("flash")
            || low.contains("자동")
            || low.contains("auto"))
    {
        return;
    }
    let opened = cdp
        .eval_in(
            r#"(function(){
                const btn=[...document.querySelectorAll('button, [role="button"], [role="combobox"]')]
                    .find(b=>/모델|model|모드 선택|모델 선택/i.test(((b.getAttribute('aria-label')||'')+' '+(b.innerText||'')).trim()));
                if(!btn) return false;
                btn.click(); return true;
            })()"#,
            tab_sid,
        )
        .await
        .ok()
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    if !opened {
        return;
    }
    tokio::time::sleep(Duration::from_millis(280)).await;
    let pick_js = format!(
        r#"(function(idx){{
            const vis = el => !!(el.offsetParent || el.getClientRects().length);
            let nodes=[...document.querySelectorAll('[role="menuitem"], [role="menuitemradio"], [role="option"]')].filter(vis);
            if(!nodes.length) nodes=[...document.querySelectorAll('li')].filter(vis);
            const items=nodes.filter(el=>(el.innerText||'').trim());
            if(!items[idx]) return false;
            items[idx].click(); return true;
        }})({want_idx})"#
    );
    let clicked = cdp
        .eval_in(&pick_js, tab_sid)
        .await
        .ok()
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    if !clicked {
        let _ = cdp.press_escape_in(tab_sid).await;
    } else {
        tokio::time::sleep(Duration::from_millis(180)).await;
    }
}

/// 서브 타겟(페르소나 전용 탭) 에디터에 텍스트를 안전하게 주입한다.
/// Trusted Types CSP 와 비활성 탭에서도 여러 줄이 100% 보존되도록 DOM `<p>` 노드를 직접 구성한다.
/// `replace_all=false` 면 기존 @mcpsrt 멘션 칩 뒤에 `<p>` 문단을 이어 붙인다.
async fn inject_text_in(
    cdp: &mut crate::cdp::Cdp,
    tab_sid: &str,
    text: &str,
    replace_all: bool,
) -> anyhow::Result<String> {
    let text_json = serde_json::to_string(text)?;
    let js = format!(
        r#"(function(){{
            const el=document.querySelector('div[contenteditable="true"][aria-label*="프롬프트"]')
                  || document.querySelector('div.ql-editor')
                  || document.querySelector('div[contenteditable="true"]')
                  || document.querySelector('textarea');
            if(!el) return 'no-editor';
            el.focus();
            const raw = {text_json};
            if (el.tagName === 'TEXTAREA') {{
                el.value = ({replace_all}) ? raw : (el.value + raw);
                el.dispatchEvent(new InputEvent('input', {{ bubbles:true, inputType:'insertFromPaste' }}));
                el.dispatchEvent(new Event('change', {{ bubbles:true }}));
                return 'ok';
            }}
            const lines = raw.split('\n');
            const frag = document.createDocumentFragment();
            for (const l of lines) {{
                const p = document.createElement('p');
                if (l) p.textContent = l;
                else p.appendChild(document.createElement('br'));
                frag.appendChild(p);
            }}
            if ({replace_all}) {{
                el.replaceChildren(frag);
            }} else {{
                el.appendChild(frag);
            }}
            el.classList.remove('ql-blank');
            try {{
                const sel = window.getSelection();
                const range = document.createRange();
                range.selectNodeContents(el);
                range.collapse(false);
                sel.removeAllRanges();
                sel.addRange(range);
                document.execCommand('insertText', false, ' ');
            }} catch(e) {{}}
            return (el.innerText || '').trim().length > 0 ? 'ok' : 'fallback';
        }})()"#
    );
    let v = cdp.eval_in(&js, tab_sid).await?;
    let st = v.as_str().unwrap_or("").to_string();
    if st == "fallback" {
        cdp.insert_text_in(text, tab_sid).await?;
        return Ok("ok".to_string());
    }
    Ok(st)
}

/// `@mcpsrt` 커넥터 멘션을 입력하고 자동완성 팝업이 뜨면 실제 칩으로 확정 바인딩한다.
async fn bind_mcpsrt_mention_in(cdp: &mut crate::cdp::Cdp, tab_sid: &str) -> anyhow::Result<bool> {
    // 에디터 포커스 + 비우기
    let ok = cdp
        .eval_in(
            r#"(function(){
                const el=document.querySelector('div[contenteditable="true"][aria-label*="프롬프트"]')
                      || document.querySelector('div.ql-editor')
                      || document.querySelector('div[contenteditable="true"]')
                      || document.querySelector('textarea');
                if(!el) return false;
                el.focus();
                document.execCommand('selectAll', false, null);
                document.execCommand('delete', false, null);
                return true;
            })()"#,
            tab_sid,
        )
        .await
        .ok()
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    if !ok {
        return Ok(false);
    }
    cdp.type_text_in("@mcpsrt", tab_sid).await?;
    // 최대 650ms 동안 멘션 팝업의 mcpsrt 항목을 탐색해 클릭(칩 확정)
    let mut chip_clicked = false;
    for _ in 0..6 {
        tokio::time::sleep(Duration::from_millis(105)).await;
        let hit = cdp
            .eval_in(
                r#"(function(){
                    const vis = e => !!(e.offsetParent || e.getClientRects().length);
                    const opts = [...document.querySelectorAll('[role="option"], [role="menuitem"], .mention-menu li, .cdk-overlay-pane button, .cdk-overlay-pane [role="option"]')].filter(vis);
                    const target = opts.find(o => /mcpsrt/i.test((o.innerText || '') + ' ' + (o.getAttribute('aria-label') || '')));
                    if (target) { target.click(); return true; }
                    return false;
                })()"#,
                tab_sid,
            )
            .await
            .ok()
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        if hit {
            chip_clicked = true;
            tokio::time::sleep(Duration::from_millis(120)).await;
            break;
        }
    }
    if !chip_clicked {
        // 팝업이 다른 항목으로 열려 있으면 Esc 로 정리하되 텍스트 @mcpsrt 는 유지
        let _ = cdp.press_escape_in(tab_sid).await;
    }
    Ok(chip_clicked)
}

async fn click_send_in(cdp: &mut crate::cdp::Cdp, tab_sid: &str) -> bool {
    cdp.eval_in(
        r#"(function(){
            const btns=[...document.querySelectorAll('button')];
            let b=btns.find(x=>(x.getAttribute('aria-label')||'').trim()==='메시지 보내기');
            if(!b) b=btns.find(x=>/메시지 보내기|보내기|전송|제출|(^|\s)send($|\s)|submit/i.test((x.getAttribute('aria-label')||'')+' '+(x.innerText||'')));
            if(!b || b.disabled) return false;
            b.click(); return true;
        })()"#,
        tab_sid,
    )
    .await
    .ok()
    .and_then(|v| v.as_bool())
    .unwrap_or(false)
}

async fn click_stop_in(cdp: &mut crate::cdp::Cdp, tab_sid: &str) {
    let _ = cdp
        .eval_in(
            r#"(function(){
                const b=[...document.querySelectorAll('button')].find(x=>{
                    const lbl=(x.getAttribute('aria-label')||'')+' '+(x.getAttribute('mattooltip')||'')+' '+(x.innerText||'');
                    return (/생성 중지|응답 중지|대답 중지|응답 중단|중지|stop/i.test(lbl)) && (x.offsetParent||x.getClientRects().length);
                });
                if(b) b.click();
            })()"#,
            tab_sid,
        )
        .await;
}

/// 브라우저 컨텍스트에서 생성 이미지를 로컬 세션 폴더에 저장한다.
async fn save_generated_image_in(
    cdp: &mut crate::cdp::Cdp,
    tab_sid: &str,
    img_src: &str,
    paths: &Paths,
    session_id: &str,
    msg_id: i64,
) -> Option<String> {
    if img_src.is_empty() {
        return None;
    }
    let img_src_json = serde_json::to_string(img_src).ok()?;
    let fetch_js = format!(
        r#"(async function(){{
            const src = {img_src_json};
            try {{
                const r = await fetch(src, {{ credentials: 'include' }});
                const b = await r.blob();
                return await new Promise((res, rej) => {{
                    const fr = new FileReader();
                    fr.onload = () => res(fr.result);
                    fr.onerror = rej;
                    fr.readAsDataURL(b);
                }});
            }} catch (e) {{
                const img = [...document.querySelectorAll('img')].find(i => i.src === src);
                if (!img) return '';
                const c = document.createElement('canvas');
                c.width = img.naturalWidth || img.width || 512;
                c.height = img.naturalHeight || img.height || 512;
                c.getContext('2d').drawImage(img, 0, 0);
                return c.toDataURL('image/png');
            }}
        }})()"#
    );
    let Value::String(data_url) = cdp.eval_in(&fetch_js, tab_sid).await.ok()? else {
        return None;
    };
    let (_, b64_part) = data_url.split_once("base64,")?;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(b64_part.trim())
        .ok()?;
    let img_dir = paths.data_dir.join("persona_images").join(session_id);
    let _ = std::fs::create_dir_all(&img_dir);
    let file_path = img_dir.join(format!("msg_{msg_id}.png"));
    if std::fs::write(&file_path, &bytes).is_ok() {
        Some(file_path.to_string_lossy().to_string())
    } else {
        None
    }
}

// ── 핵심 전송 파이프라인 (전용탭 + 고속 스트리밍 + MCP 0ms 수신) ───

/// 이전 턴 답변 잔상(stale DOM) 대조용 텍스트 정규화.
/// 공백·줄바꿈·인라인 마크다운 장식을 제거해 DB 저장본과 DOM 추출본의 미세한 포맷 차이를 무시한다.
fn normalize_reply_fp(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut prev_space = true;
    for ch in s.chars() {
        if matches!(ch, '`' | '*' | '_' | '#' | '\u{200B}' | '\u{FEFF}') {
            continue;
        }
        if ch.is_whitespace() {
            if !prev_space {
                out.push(' ');
                prev_space = true;
            }
        } else {
            for lc in ch.to_lowercase() {
                out.push(lc);
            }
            prev_space = false;
        }
    }
    out.trim().to_string()
}

#[allow(clippy::too_many_arguments)]
async fn send_impl(
    session_id: &str,
    text: &str,
    request_image: bool,
    use_mcp_override: Option<bool>,
    user_image_path: Option<&str>,
    share_screen: bool,
    app: &AppHandle,
    db: &Db,
    paths: &Paths,
    chrome: &ChromeState,
    mcp: &McpState,
    cancel_flag: Arc<AtomicBool>,
) -> anyhow::Result<PersonaTurnResult> {
    let started = std::time::Instant::now();
    let trimmed = text.trim();
    if trimmed.is_empty() && user_image_path.is_none() && !share_screen {
        anyhow::bail!("메시지가 비어 있습니다.");
    }
    let display_text = if trimmed.is_empty() {
        if share_screen {
            "(현재 PC 화면을 함께 보자고 공유했습니다)"
        } else {
            "(사진을 보냈습니다)"
        }
    } else {
        trimmed
    };

    let session = db.persona_get_session(session_id)?;
    let mcp_running = mcp.is_running_internal().await
        || McpState::probe_external(McpState::load_config(db).port).await.is_some();
    let cua_on = mcp.is_cua_enabled().await;

    // MCP 사용 여부 결정: 명시 토글 > 세션 mcp_mode (on / auto 의도감지 / off)
    let want_mcp = match use_mcp_override {
        Some(true) => true,
        Some(false) => false,
        None => match session.mcp_mode.as_str() {
            "on" => true,
            "off" => false,
            _ => detect_pc_intent(display_text),
        },
    };
    let effective_mcp = want_mcp && mcp_running;
    let mut tool_calls: Vec<ToolCallRecord> = Vec::new();

    // 1) 화면 공유 시 CUA 없이도 150ms 만에 로컬 화면 캡처 → 이미지 직접 첨부!
    let mut effective_img_src: Option<String> = user_image_path.map(str::to_string);
    if share_screen && effective_img_src.is_none() {
        emit_stream(
            app,
            session_id,
            "capturing",
            "",
            "👁️ 현재 PC 화면 캡처 중…",
            &tool_calls,
            started,
        );
        let cap_dir = paths.cache_dir.join("persona_screens");
        let cap_path = cap_dir.join(format!("share_{}.png", chrono::Utc::now().timestamp_millis()));
        let t0 = std::time::Instant::now();
        match crate::mcp::tools::capture_screen_to_png(&cap_path, false).await {
            Ok((w, h)) => {
                effective_img_src = Some(cap_path.to_string_lossy().to_string());
                tool_calls.push(ToolCallRecord {
                    name: "pc_capture_screen".into(),
                    preview: format!("로컬 화면 캡처 완료 ({w}×{h})"),
                    ok: true,
                    duration_ms: t0.elapsed().as_millis() as u64,
                });
            }
            Err(e) => {
                tool_calls.push(ToolCallRecord {
                    name: "pc_capture_screen".into(),
                    preview: format!("캡처 폴백: {e}"),
                    ok: false,
                    duration_ms: t0.elapsed().as_millis() as u64,
                });
            }
        }
    }

    // 첨부 이미지가 있으면 세션 폴더에 영구 보관 복사
    let saved_user_img: Option<String> = if let Some(ref src) = effective_img_src {
        let src_p = Path::new(src);
        if src_p.is_file() {
            let img_dir = paths.data_dir.join("persona_images").join(session_id);
            let _ = std::fs::create_dir_all(&img_dir);
            let ext = src_p.extension().and_then(|e| e.to_str()).unwrap_or("png");
            let dst = img_dir.join(format!("user_{}.{ext}", chrono::Utc::now().timestamp_millis()));
            if std::fs::copy(src_p, &dst).is_ok() {
                Some(dst.to_string_lossy().to_string())
            } else {
                Some(src.clone())
            }
        } else {
            None
        }
    } else {
        None
    };

    // MCP 활성 시 가벼운 현재 PC 컨텍스트(활성 창 · 팟플 재생파일 · 시각) 1줄 선행 수집 (~120ms)
    let ambient_pc_line = if effective_mcp || share_screen {
        let t0 = std::time::Instant::now();
        let brief = crate::mcp::tools::collect_active_pc_context_brief().await;
        tool_calls.push(ToolCallRecord {
            name: "pc_context".into(),
            preview: brief.clone(),
            ok: true,
            duration_ms: t0.elapsed().as_millis() as u64,
        });
        brief
    } else {
        format!("시각: {}", chrono::Local::now().format("%Y-%m-%d (%a) %H:%M"))
    };

    let history_before = db.persona_list_messages(session_id).unwrap_or_default();
    let user_turn_count = history_before.iter().filter(|m| m.role == "user").count();
    let before_max_assistant_id: i64 = history_before
        .iter()
        .filter(|m| m.role == "assistant")
        .map(|m| m.id)
        .max()
        .unwrap_or(0);
    // [fix] 앱 재시작 후 첫 턴에서 직전 턴 답변이 새 스트리밍에 붙는 현상 차단용 지문
    let prev_db_reply_norm: String = history_before
        .iter()
        .rev()
        .find(|m| m.role == "assistant" && m.image_tag.as_deref() != Some("greeting") && !m.content.trim().is_empty())
        .map(|m| normalize_reply_fp(&m.content))
        .unwrap_or_default();

    // 2) 전용 Chrome + 페르소나 전용 탭 확보 (사용자 표시 모드 존중, 자막 탭 무충돌)
    emit_stream(
        app,
        session_id,
        "warming",
        "",
        "🌐 페르소나 전용 채널 연결 중…",
        &tool_calls,
        started,
    );

    if cancel_flag.load(Ordering::SeqCst) {
        emit_stream(app, session_id, "canceled", "", "전송이 취소되었습니다", &tool_calls, started);
        anyhow::bail!("전송이 취소되었습니다.");
    }

    let mut mcp_rx = mcp.subscribe_persona_events();
    // [fix] Chrome 락 대기 중에도 중지 버튼(cancel_flag)이 즉시 반응하도록 짧은 폴링 + 20초 상한 적용
    let lock_deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    let mut guard = loop {
        if cancel_flag.load(Ordering::SeqCst) {
            emit_stream(app, session_id, "canceled", "", "전송이 취소되었습니다", &tool_calls, started);
            anyhow::bail!("전송이 취소되었습니다.");
        }
        if let Ok(g) = chrome.inner.try_lock() {
            break g;
        }
        if tokio::time::Instant::now() >= lock_deadline {
            emit_stream(app, session_id, "error", "", "전용 Chrome 채널이 응답하지 않습니다", &tool_calls, started);
            anyhow::bail!("전용 Chrome이 다른 작업으로 응답하지 않습니다. 잠시 후 다시 시도하거나 [크롬종료] 후 다시 시도해 주세요.");
        }
        tokio::time::sleep(Duration::from_millis(120)).await;
    };
    // [fix] 첫 대화: 전용 Chrome이 안 떠 있으면 잠수함으로 조용히 자동 기동하고,
    // [로그인 열기]로 명시적으로 표시 중이면 모드를 유지한다.
    guard.ensure_for_persona(paths).await?;
    let tab_sid = guard.ensure_persona_tab(true).await?;

    // [fix] Gemini 는 hidden 탭에서 전송 버튼 클릭·Enter 를 조용히 무시한다(전송 요청 자체가 안 나감).
    //   잠수함 창에서도 탭이 visible 이 될 때까지 활성화를 재시도하고, 끝내 숨김 상태거나
    //   탭 렌더러가 무응답이면 즉시 실패해 락 교착을 막는다.
    let mut tab_visible = false;
    let mut vis_err_streak: u32 = 0;
    for _ in 0..12 {
        if cancel_flag.load(Ordering::SeqCst) {
            emit_stream(app, session_id, "canceled", "", "전송이 취소되었습니다", &tool_calls, started);
            anyhow::bail!("전송이 취소되었습니다.");
        }
        match guard
            .cdp()
            .await?
            .eval_in_timeout("document.visibilityState", &tab_sid, Duration::from_secs(3))
            .await
        {
            Ok(v) => {
                vis_err_streak = 0;
                if v.as_str() == Some("visible") {
                    tab_visible = true;
                    break;
                }
            }
            Err(e) => {
                vis_err_streak += 1;
                if vis_err_streak >= 3 {
                    guard.invalidate_persona_tab().await;
                    emit_stream(app, session_id, "error", "", "Chrome 탭 응답 없음", &tool_calls, started);
                    anyhow::bail!("전용 Chrome 페르소나 탭이 응답하지 않습니다 ({e}). 다시 전송해 주세요.");
                }
            }
        }
        let _ = guard.ensure_persona_tab(true).await;
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    if !tab_visible {
        emit_stream(app, session_id, "error", "", "Chrome 탭이 백그라운드 상태입니다", &tool_calls, started);
        anyhow::bail!("전용 Chrome 탭이 숨김(hidden) 상태라 Gemini가 전송을 받지 않습니다. Chrome 창을 한 번 보이게 한 뒤 다시 시도해 주세요.");
    }

    // 현재 전용 탭 상태 1회 조회
    let cur_href = guard
        .cdp()
        .await?
        .eval_in_timeout("location.href", &tab_sid, Duration::from_secs(4))
        .await
        .ok()
        .and_then(|v| v.as_str().map(str::to_string))
        .unwrap_or_default();

    let mut needs_recovery = false;
    if let Some(ref url) = session.chat_url {
        let same_chat = extract_gemini_chat_id(url)
            .zip(extract_gemini_chat_id(&cur_href))
            .map(|(a, b)| a == b)
            .unwrap_or_else(|| cur_href.starts_with(url));
        if !same_chat {
            if guard.navigate_in(&tab_sid, url).await.is_err() {
                needs_recovery = true;
            }
        }
    } else if !cur_href.contains("gemini.google.com/app") || extract_gemini_chat_id(&cur_href).is_some() {
        if let Err(e) = guard.navigate_in(&tab_sid, "https://gemini.google.com/app").await {
            guard.invalidate_persona_tab().await;
            return Err(e);
        }
    }

    // 통합 프리플라이트 점검 (SSO/SPA 핸드쉐이킹 완료 대기 + 로그인 + 컴포저 준비 + 만료 감지 + 스냅샷)
    let expected_id = session.chat_url.as_deref().and_then(extract_gemini_chat_id);
    let mut before_count: u64 = 0;
    let mut before_imgs: Vec<String> = Vec::new();
    let mut before_last_norm = String::new();
    let mut composer_ready = false;
    let mut login_fail_streak: u32 = 0;
    let mut preflight_err_streak: u32 = 0;
    let mut prev_seen_res_count: u64 = 0;
    let mut res_count_stable_ticks: u32 = 0;
    let expect_existing_history = expected_id.is_some() && !prev_db_reply_norm.is_empty();

    for attempt in 0..45 {
        if cancel_flag.load(Ordering::SeqCst) {
            emit_stream(app, session_id, "canceled", "", "전송이 취소되었습니다", &tool_calls, started);
            anyhow::bail!("전송이 취소되었습니다.");
        }
        let pre_eval = guard
            .cdp()
            .await?
            .eval_in_timeout(
                r#"(function(){
                    const href = location.href;
                    const ready = document.readyState === 'complete';
                    const composer = !!document.querySelector('rich-textarea, div[contenteditable="true"], textarea');
                    const ql = !!document.querySelector('div.ql-editor');
                    const onAccounts = href.includes('accounts.google.com');
                    const hasSignInBtn = [...document.querySelectorAll('a, button')].some(el => {
                        const vis = !!(el.offsetParent || el.getClientRects().length);
                        return vis && /^(로그인|로그인하기|sign ?in)$/i.test((el.innerText || el.getAttribute('aria-label') || '').trim());
                    });
                    const loginRequired = !composer && (onAccounts || (ready && hasSignInBtn));
                    const res = [...document.querySelectorAll('model-response, [data-message-author-role="model"]')];
                    const users = document.querySelectorAll('user-query, [data-message-author-role="user"]').length;
                    const bodyTxt = (document.body && document.body.innerText) ? document.body.innerText.slice(0, 1800) : '';
                    const errRe = /대화를 찾을 수 없|삭제되었거나|삭제된 대화|로드할 수 없|불러올 수 없|chat not found|couldn['’]?t find|doesn['’]?t exist|unable to load|conversation.*deleted/i;
                    const imgs = [...document.querySelectorAll('img')]
                        .filter(i => (i.naturalWidth >= 100 || i.width >= 100) && i.src)
                        .map(i => i.src);
                    return JSON.stringify({
                        href,
                        ready,
                        loginRequired,
                        composer,
                        ql,
                        msgs: res.length + users,
                        hasErr: errRe.test(bodyTxt),
                        count: res.length,
                        imgs
                    });
                })()"#,
                &tab_sid,
                Duration::from_secs(4),
            )
            .await;
        let pre_raw = match pre_eval {
            Ok(v) => {
                preflight_err_streak = 0;
                v.as_str()
                    .and_then(|s| serde_json::from_str::<Value>(s).ok())
                    .unwrap_or(Value::Null)
            }
            Err(e) => {
                preflight_err_streak += 1;
                if preflight_err_streak >= 3 {
                    guard.invalidate_persona_tab().await;
                    anyhow::bail!("Gemini 탭이 응답하지 않습니다 ({e}). 다시 전송해 주세요.");
                }
                tokio::time::sleep(Duration::from_millis(200)).await;
                continue;
            }
        };

        let is_ready = pre_raw.get("ready").and_then(|v| v.as_bool()).unwrap_or(false);
        let login_req = pre_raw.get("loginRequired").and_then(|v| v.as_bool()).unwrap_or(false);
        composer_ready = pre_raw.get("composer").and_then(|v| v.as_bool()).unwrap_or(false);
        let ql_ready = pre_raw.get("ql").and_then(|v| v.as_bool()).unwrap_or(false);
        // [fix] 첫 대화(콜드 탭) 하이드레이션 레이스: composer 요소(rich-textarea/contenteditable)는
        //   Angular 하이드레이션 전에도 잠깐 존재하지만, 그 시점에 주입하면 하이드레이션이
        //   내용을 덮어써 전송 버튼이 영영 켜지지 않는다(첫 메시지만 실패, 재시도는 성공).
        //   실제 Quill 에디터(div.ql-editor)가 뜬 뒤에 주입한다.
        //   (DOM 구조가 바뀐 미래 버전 대비 4.2초 유예 후엔 기존 판정으로 진행)
        let editor_settled = ql_ready || attempt >= 30;

        // 첫 탭 로드/SSO 리다이렉트·SPA 하이드레이션 중 잠깐 스치는 '로그인' 버튼에 오탐하지 않도록
        // readyState=complete 상태에서 2.1초(14틱) 연속 로그인 화면이 유지될 때만 로그인 필요로 판정!
        if login_req && is_ready && !composer_ready {
            login_fail_streak += 1;
            if login_fail_streak >= 14 {
                anyhow::bail!(
                    "Google 로그인이 필요합니다. 좌측 하단 Chrome 엔진에서 [로그인 열기]를 눌러 먼저 로그인해 주세요."
                );
            }
            tokio::time::sleep(Duration::from_millis(150)).await;
            continue;
        } else {
            login_fail_streak = 0;
        }

        let href_now = pre_raw.get("href").and_then(|v| v.as_str()).unwrap_or("");
        let has_err = pre_raw.get("hasErr").and_then(|v| v.as_bool()).unwrap_or(false);
        let msgs_total = pre_raw.get("msgs").and_then(|v| v.as_u64()).unwrap_or(0);
        let res_count_now = pre_raw.get("count").and_then(|v| v.as_u64()).unwrap_or(0);
        if res_count_now > 0 && res_count_now == prev_seen_res_count {
            res_count_stable_ticks += 1;
        } else {
            prev_seen_res_count = res_count_now;
            res_count_stable_ticks = if res_count_now > 0 { 1 } else { 0 };
        }

        if expected_id.is_some() && !needs_recovery {
            if extract_gemini_chat_id(href_now) != expected_id && attempt >= 4 {
                needs_recovery = true;
                break;
            }
            if msgs_total == 0 && has_err {
                needs_recovery = true;
                break;
            }
            // [fix] 기존 대화를 앱 재시작 후 처음 열 때 과거 model-response 가 비동기로 마운트되기 전에
            //   before_count=0 으로 조기 탈출하면, 잠시 뒤 뜬 과거 답변을 새 턴 답변으로 착각한다.
            //   기존 이력이 있으면 model-response >= 1 이 2틱 연속 안정화될 때까지(최대 ~4.5초) 기다린다.
            let history_settled = if expect_existing_history {
                (res_count_now > 0 && res_count_stable_ticks >= 2) || attempt >= 32
            } else {
                msgs_total > 0 || attempt >= 8
            };
            if composer_ready && history_settled && editor_settled {
                before_count = res_count_now;
                before_imgs = pre_raw
                    .get("imgs")
                    .and_then(|v| v.as_array())
                    .map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect())
                    .unwrap_or_default();
                break;
            }
        } else if composer_ready && editor_settled {
            before_count = res_count_now;
            before_imgs = pre_raw
                .get("imgs")
                .and_then(|v| v.as_array())
                .map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect())
                .unwrap_or_default();
            break;
        }
        tokio::time::sleep(Duration::from_millis(140)).await;
    }

    if needs_recovery {
        if let Err(e) = guard
            .navigate_in(&tab_sid, "https://gemini.google.com/app")
            .await
        {
            guard.invalidate_persona_tab().await;
            return Err(e);
        }
        let mut rec_err_streak: u32 = 0;
        for i in 0..40 {
            if cancel_flag.load(Ordering::SeqCst) {
                emit_stream(app, session_id, "canceled", "", "전송이 취소되었습니다", &tool_calls, started);
                anyhow::bail!("전송이 취소되었습니다.");
            }
            // [fix] 콜드 탭은 Quill 에디터(ql-editor)가 뜬 뒤에 주입해야 내용이 유실되지 않는다.
            // 미래 DOM 변경 대비 30틱(3.6초) 이후엔 기존 범용 셀렉터로 폴백.
            let probe = if i < 30 {
                "!!document.querySelector('div.ql-editor')"
            } else {
                "!!document.querySelector('rich-textarea, div[contenteditable=\"true\"], textarea')"
            };
            match guard
                .cdp()
                .await?
                .eval_in_timeout(probe, &tab_sid, Duration::from_secs(3))
                .await
            {
                Ok(v) => {
                    rec_err_streak = 0;
                    if v.as_bool().unwrap_or(false) {
                        composer_ready = true;
                        break;
                    }
                }
                Err(e) => {
                    rec_err_streak += 1;
                    if rec_err_streak >= 3 {
                        guard.invalidate_persona_tab().await;
                        anyhow::bail!("Gemini 복구 탭이 응답하지 않습니다 ({e}). 다시 전송해 주세요.");
                    }
                }
            }
            tokio::time::sleep(Duration::from_millis(120)).await;
        }
        before_count = 0;
        before_imgs.clear();
        before_last_norm.clear();
    }

    if !composer_ready {
        anyhow::bail!("Gemini 입력창이 준비되지 않았습니다. Chrome 로그인 상태를 확인해 주세요.");
    }

    let cdp = guard.cdp().await?;

    // 로그인 확인 통과 후 사용자 메시지 DB 기록 (실패 시 고아 메시지 방지!)
    let user_msg = db.persona_insert_message(
        session_id,
        "user",
        display_text,
        saved_user_img.as_deref(),
        if share_screen { Some("screen-share") } else { None },
    )?;

    // 첫 사용자 메시지일 때만 제목 자동 설정 후보 계산 (실제 반영은 전송 성공 후 수행)
    let pending_auto_title = if user_turn_count == 0 && session.chat_url.is_none() {
        let short_title: String = display_text.chars().take(24).collect();
        let new_title = if display_text.chars().count() > 24 {
            format!("{short_title}…")
        } else {
            short_title
        };
        Some(new_title)
    } else {
        None
    };

    // 새 Gemini 채팅이면 세션의 모델 속도 설정(fast=1번 / deep=2번) 1회 반영
    let is_fresh_gemini_chat = session.chat_url.is_none() || needs_recovery;
    if is_fresh_gemini_chat {
        apply_model_speed_in(cdp, &tab_sid, &session.model_speed).await;
    }

    // 3) 페르소나 프롬프트 조립 (장기기억 + 말투/호흡 + 생활 맥락 + 드리프트 방지 앵커)
    let img_tag = format!("nyang_pc_{}_{}", session_id, user_msg.id);
    let user_name = resolve_user_name(db);
    let user_label = user_name.as_deref().unwrap_or("사용자");
    let (style_rule, len_rule) = style_instructions(&session.speech_style, &session.reply_length);

    let owner_info = if let Some(ref un) = user_name {
        format!(
            "[관계 정보]\n- 당신의 이름은 '{name}'이고, 지금 마주 보고 대화하는 상대방의 이름은 '{un}'입니다.\n- 대화할 때 '{un}'(또는 캐릭터 관계에 어울리는 자연스러운 호칭)을 문맥에 맞게 부르며 가까운 사이처럼 대하세요.\n\n",
            name = session.persona_name,
            un = un
        )
    } else {
        format!(
            "[관계 정보]\n- 당신의 이름은 '{name}'입니다.\n- 상대방이 별도 닉네임을 지정하지 않았으니 임의의 이름을 지어 부르지 말고, 캐릭터 관계에 어울리는 자연스러운 호칭(또는 호칭 생략)으로 편하게 대화하세요.\n\n",
            name = session.persona_name
        )
    };

    let mcp_capability_hint = if effective_mcp {
        let cua_note = if cua_on {
            "CUA GUI 제어(화면 클릭·창 조작·타이핑)까지 모두 열려 있어."
        } else {
            "파일·쉘·PC 생활 제어(볼륨/미디어/앱 열기/클립보드/알림/팟플/냥자막 큐)와 장기 기억 저장이 열려 있어."
        };
        format!(
            "\n[PC 기능 · MCP (@mcpsrt)]\n- {cua_note}\n- PC 제어(앱 실행·창/프로세스·볼륨·파일 정리/휴지통·웹페이지 읽기·미디어 추출/GIF·알림·자막 추가/수신/검수·기억 저장) 요청이면 전용 MCP 도구(`web_fetch`, `pc_window_process`, `pc_file_ops`, `media_toolkit`, `nyangsub_control` 등)를 직접 실행하고, 원하면 `persona_send_reply(session_id=\"{session_id}\", content=\"...\")`로 SQLite에 바로 답장을 남겨도 좋아.\n- 보고서·표(HTML/Excel CSV/Markdown) 요청은 `pc_make_report`, 파워포인트(PPTX) 요청은 `pc_make_pptx` 도구로 직접 만들어 열어줘.\n- 도구를 쓰더라도 절대 딱딱한 AI 어시스턴트 말투로 돌아가지 말고 끝까지 '{name}'의 성격과 말투로, 사용자의 마지막 요청에 구체적으로 답해!",
            name = session.persona_name,
            session_id = session_id
        )
    } else {
        String::new()
    };

    let screen_hint = if share_screen {
        "\n[화면 공유] 첨부된 이미지는 방금 캡처한 사용자의 현재 PC 화면이야. 옆에서 모니터를 같이 들여다보는 친구처럼 자연스럽게 반응해 줘."
    } else {
        ""
    };

    let longterm_memories = db.persona_list_memories(Some(session_id), 15).unwrap_or_default();
    let longterm_block = if is_fresh_gemini_chat {
        build_longterm_memory_block(&longterm_memories)
    } else {
        String::new()
    };

    let history_block = if is_fresh_gemini_chat {
        let past: Vec<PersonaMessage> = history_before
            .into_iter()
            .filter(|m| m.image_tag.as_deref() != Some("greeting"))
            .collect();
        let mem = build_memory_context(&session.persona_name, &past, needs_recovery);
        if mem.is_empty() {
            String::new()
        } else {
            format!("\n\n{mem}")
        }
    } else {
        String::new()
    };

    let body_prompt = if is_fresh_gemini_chat {
        let img_hint = if request_image {
            format!("이번 답변에서는 대화 분위기에 어울리는 이미지를 반드시 1장 그려주고, 이미지 이름(alt)에 `{img_tag}` 를 넣어줘.")
        } else {
            format!("사용자가 그림을 원하거나 감정선이 장면을 부를 때만 이미지를 그려줘(그릴 땐 alt에 `{img_tag}`).")
        };
        format!(
            "{owner_info}[페르소나: {name}]\n{persona}\n\n[티키타카 핵심 원칙]\n- AI 어시스턴트 어조·목록 나열·훈훈한 상투적 마무리('언제든 말해줘', '힘내!', '응원할게')를 내려놓고, 살아 숨 쉬는 '{name}'의 시선과 감정으로 '{user_label}'에게 직접 대답하세요.\n- 한 턴에 감정 1개만 유지: 같은 턴 안에서 혼자 화냈다가 스스로 풀고 결론까지 끝내지 말고, 상대가 받아칠 공(여지)을 남기세요.\n- 상대가 약속·추억·농담을 던지면 뭉개지 말고 구체적 디테일을 즉흥으로 덧붙여 받아쳐(Yes, And) 대화를 살리세요.\n- {style_rule}\n- {len_rule}\n- {img_hint}{mcp_capability_hint}{screen_hint}\n\n[현재 맥락]\n{ambient_pc_line}{longterm_block}{history_block}\n\n{user_label}: {msg}",
            owner_info = owner_info,
            name = session.persona_name,
            persona = session.persona_prompt,
            user_label = user_label,
            style_rule = style_rule,
            len_rule = len_rule,
            img_hint = img_hint,
            mcp_capability_hint = mcp_capability_hint,
            screen_hint = screen_hint,
            ambient_pc_line = ambient_pc_line,
            longterm_block = longterm_block,
            history_block = history_block,
            msg = display_text
        )
    } else {
        let mut parts = vec![display_text.to_string()];
        // 매 턴 꼬리표 경량화: 일반 잡담 턴엔 초경량 호흡 리마인더만 붙여 몰입을 깨지 않고,
        // PC 맥락은 MCP/화면공유 시에만, 핵심 1줄 앵커는 6턴마다 주기적으로 보강한다.
        let anchor_memories: Vec<String> = longterm_memories
            .iter()
            .take(2)
            .map(|m| format!("- [{}] {}", m.category, truncate_chars(&m.content, 80)))
            .collect();
        let anchor_mem = if anchor_memories.is_empty() {
            String::new()
        } else {
            format!("\n[기억] {}", anchor_memories.join(" / "))
        };
        let pc_opt = if effective_mcp || share_screen {
            Some(ambient_pc_line.as_str())
        } else {
            None
        };
        let include_core = user_turn_count > 0 && user_turn_count % 6 == 0;
        parts.push(compact_turn_anchor(
            &session.persona_name,
            &session.persona_prompt,
            &session.speech_style,
            &session.reply_length,
            pc_opt,
            &anchor_mem,
            include_core,
        ));
        if request_image {
            parts.push(format!("(이 장면을 이미지로도 1장 그려줘. 이미지 이름에 `{img_tag}` 포함)"));
        }
        if share_screen {
            parts.push("(첨부한 내 현재 PC 화면을 함께 보며 친구처럼 이야기해 줘.)".to_string());
        }
        if effective_mcp {
            parts.push(format!(
                "(@mcpsrt 도구 사용 가능, 필요 시 `persona_send_reply(session_id=\"{session_id}\")` 활용)"
            ));
        }
        parts.join("\n")
    };

    // 4) 입력창 주입 (MCP 활성 시 @mcpsrt 멘션 칩 바인딩 후 본문 이어쓰기)
    emit_stream(
        app,
        session_id,
        "sending",
        "",
        if effective_mcp { "⚡ @mcpsrt 연결 및 메시지 전송 중…" } else { "✉️ 메시지 전송 중…" },
        &tool_calls,
        started,
    );

    if effective_mcp && !display_text.contains("@mcpsrt") {
        let bound = bind_mcpsrt_mention_in(cdp, &tab_sid).await.unwrap_or(false);
        let tail = format!("\n{body_prompt}");
        let st = inject_text_in(cdp, &tab_sid, &tail, false).await?;
        if st != "ok" {
            // 폴백: 전체 주입
            let full = format!("@mcpsrt\n{body_prompt}");
            let st2 = inject_text_in(cdp, &tab_sid, &full, true).await?;
            if st2 != "ok" {
                anyhow::bail!("Gemini 입력창을 찾지 못했습니다 ({st2}).");
            }
        }
        let _ = bound;
    } else {
        let st = inject_text_in(cdp, &tab_sid, &body_prompt, true).await?;
        if st != "ok" {
            anyhow::bail!("Gemini 입력창을 찾지 못했습니다 ({st}).");
        }
    }

    // 5) 이미지(사용자 첨부 또는 화면 공유 캡처)가 있으면 Gemini 입력창에 고속 업로드
    if let Some(ref img_file) = saved_user_img {
        emit_stream(
            app,
            session_id,
            "sending",
            "",
            "🖼️ 이미지 첨부 중…",
            &tool_calls,
            started,
        );
        let js_click_upload = r#"(function(){
            const bs=[...document.querySelectorAll('button')];
            const pick=re=>bs.find(x=>re.test((x.getAttribute('aria-label')||'')+' '+(x.innerText||'')));
            const b=pick(/업로드|upload/i)||pick(/파일|첨부|file/i);
            if(b){b.click(); return true;} return false;
        })()"#;
        let js_click_upload_menu = r#"(function(){
            const els=[...document.querySelectorAll('[role="menuitem"], [role="option"], li, button')]
                .filter(x=>x.offsetParent||x.getClientRects().length);
            const it=els.find(x=>/파일 업로드|텍스트 파일|파일 추가|Upload file/i.test((x.innerText||'').trim()));
            if(it){it.click(); return true;} return false;
        })()"#;
        let js_file_input = r#"(function(){
            const els=[...document.querySelectorAll('input[type=file]')];
            return els.length ? els[els.length-1] : null;
        })()"#;

        let mut object_id = cdp.eval_object_in(js_file_input, &tab_sid).await.ok().flatten();
        if object_id.is_none() {
            for _ in 0..4 {
                let _ = cdp.eval_in(js_click_upload, &tab_sid).await;
                tokio::time::sleep(Duration::from_millis(350)).await;
                object_id = cdp.eval_object_in(js_file_input, &tab_sid).await.ok().flatten();
                if object_id.is_some() {
                    break;
                }
                let _ = cdp.eval_in(js_click_upload_menu, &tab_sid).await;
                tokio::time::sleep(Duration::from_millis(350)).await;
                object_id = cdp.eval_object_in(js_file_input, &tab_sid).await.ok().flatten();
                if object_id.is_some() {
                    break;
                }
            }
        }
        if let Some(obj) = object_id {
            cdp.cmd_in(
                "DOM.setFileInputFiles",
                json!({ "files": [img_file], "objectId": obj }),
                &tab_sid,
            )
            .await?;
            // 업로드 준비 대기 (250ms 조건 폴링, 최대 15초)
            for _ in 0..60 {
                tokio::time::sleep(Duration::from_millis(250)).await;
                let ready = cdp
                    .eval_in(
                        r#"(function(){
                            const busy = !!document.querySelector('[role="progressbar"], mat-progress-spinner');
                            const btns=[...document.querySelectorAll('button')];
                            const send=btns.find(b=>/메시지 보내기|보내기|전송|(^|\s)send($|\s)/i.test((b.getAttribute('aria-label')||'')+' '+(b.innerText||'')));
                            return !busy && !!send && !send.disabled;
                        })()"#,
                        &tab_sid,
                    )
                    .await
                    .ok()
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                if ready {
                    break;
                }
            }
        }
    }

    // 6) 확실한 고속 발송: Angular 가 전송 버튼을 활성화할 때까지 대기 → 클릭 → 비워짐 검증 → 실패 시 즉각 알림
    // [버그수정] 첫 탭 로드 직후 Angular 하이드레이션 핸드쉐이크:
    //   DOM 주입은 즉시 되지만 Angular 가 input 이벤트를 아직 바인딩하지 못한 구간에서는
    //   모델이 비어 전송 버튼이 비활성으로 남고 Enter 도 무시된다 → 첫 메시지만 항상 실패하고 재시도는 성공.
    //   버튼이 켜질 때까지 input 이벤트를 주기적으로 재발행해 모델 동기화를 유도한다.
    //   (정상 상태에서는 첫 검사에서 즉시 통과하므로 지연 0)
    let dispatch_input_js = r#"(function(){
        const el=document.querySelector('div[contenteditable="true"][aria-label*="프롬프트"]')
              || document.querySelector('div.ql-editor')
              || document.querySelector('div[contenteditable="true"]')
              || document.querySelector('textarea');
        if(!el) return false;
        el.focus();
        try { el.dispatchEvent(new InputEvent('beforeinput', {bubbles:true, cancelable:true, inputType:'insertFromPaste'})); } catch(e) {}
        try { el.dispatchEvent(new InputEvent('input', {bubbles:true, cancelable:true, inputType:'insertFromPaste'})); } catch(e) {}
        try { el.dispatchEvent(new Event('change', {bubbles:true})); } catch(e) {}
        return true;
    })()"#;
    // [fix] 콜드 탭 자가 복구 대기: 전송 버튼이 켜질 때까지 최대 20초(새 Gemini 채팅) / 8초(기존 대화).
    //   대기 중 에디터 내용이 하이드레이션에 의해 비워졌으면 초기 주입과 동일한 방식으로 재주입하고,
    //   내용은 살아 있는데 버튼만 늦으면 input 이벤트를 재발행해 Angular 모델 동기화를 유도한다.
    //   (이전: 2.4초 고정 대기 후 즉시 실패 → 첫 메시지만 항상 실패)
    let editor_state_js = r#"(function(){
        const el=document.querySelector('div[contenteditable="true"][aria-label*="프롬프트"]')
              || document.querySelector('div.ql-editor')
              || document.querySelector('div[contenteditable="true"]')
              || document.querySelector('textarea');
        if(!el) return 'no-editor';
        return ((el.innerText||el.value||'').trim().length ? 'has-text' : 'empty');
    })()"#;
    let wait_ticks: u32 = if is_fresh_gemini_chat { 100 } else { 40 };
    let mut send_ready = false;
    for i in 0..wait_ticks {
        let ok = cdp
            .eval_in(
                r#"(function(){
                    const btns=[...document.querySelectorAll('button')];
                    let b=btns.find(x=>(x.getAttribute('aria-label')||'').trim()==='메시지 보내기');
                    if(!b) b=btns.find(x=>/메시지 보내기|보내기|전송|제출|(^|\s)send($|\s)|submit/i.test((x.getAttribute('aria-label')||'')+' '+(x.innerText||'')));
                    if(!b) return false;
                    const r = b.getBoundingClientRect();
                    return !b.disabled && b.getAttribute('aria-disabled') !== 'true' && r.width > 0 && r.height > 0;
                })()"#,
                &tab_sid,
            )
            .await
            .ok()
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        if ok {
            send_ready = true;
            break;
        }
        if i % 4 == 0 {
            let st = cdp
                .eval_in(editor_state_js, &tab_sid)
                .await
                .ok()
                .and_then(|v| v.as_str().map(str::to_string))
                .unwrap_or_default();
            if st == "empty" || st == "no-editor" {
                if effective_mcp && !display_text.contains("@mcpsrt") {
                    let _ = bind_mcpsrt_mention_in(cdp, &tab_sid).await;
                    let _ = inject_text_in(cdp, &tab_sid, &format!("\n{body_prompt}"), false).await;
                } else {
                    let _ = inject_text_in(cdp, &tab_sid, &body_prompt, true).await;
                }
            } else {
                let _ = cdp.eval_in(dispatch_input_js, &tab_sid).await;
            }
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }

    // [fix] 전송 버튼 클릭 바로 직전에 최신 DOM 기준 before_count / 마지막 응답 지문 / 이미지 재스냅샷.
    //   프리플라이트~프롬프트 주입 사이에 뒤늦게 마운트된 과거 model-response 를 새 응답으로 오인하지 않도록 차단!
    if let Some(snap) = cdp
        .eval_in(
            r#"(function(){
                const res = [...document.querySelectorAll('model-response, [data-message-author-role="model"]')];
                const last = res.length ? res[res.length - 1] : null;
                let lastText = '';
                if (last) {
                    const mc = last.querySelector('message-content') || last.querySelector('.model-response-text') || last;
                    lastText = (mc.innerText || '').trim();
                }
                const imgs = [...document.querySelectorAll('img')]
                    .filter(i => (i.naturalWidth >= 100 || i.width >= 100) && i.src)
                    .map(i => i.src);
                return JSON.stringify({ count: res.length, lastText, imgs });
            })()"#,
            &tab_sid,
        )
        .await
        .ok()
        .and_then(|v| v.as_str().and_then(|s| serde_json::from_str::<Value>(s).ok()))
    {
        if let Some(c) = snap.get("count").and_then(|v| v.as_u64()) {
            if c > before_count {
                before_count = c;
            }
        }
        if let Some(lt) = snap.get("lastText").and_then(|v| v.as_str()) {
            let fp = normalize_reply_fp(lt);
            if !fp.is_empty() {
                before_last_norm = fp;
            }
        }
        if let Some(arr) = snap.get("imgs").and_then(|v| v.as_array()) {
            for x in arr.iter().filter_map(|v| v.as_str()) {
                if !before_imgs.iter().any(|existing| existing == x) {
                    before_imgs.push(x.to_string());
                }
            }
        }
    }

    let mut sent_ok = false;
    let check_submitted = |cdp_res: Value| -> bool {
        cdp_res.as_bool().unwrap_or(false)
    };
    let submitted_js = format!(
        r#"(function(){{
            const el=document.querySelector('div[contenteditable="true"][aria-label*="프롬프트"]')
                  || document.querySelector('div.ql-editor')
                  || document.querySelector('div[contenteditable="true"]')
                  || document.querySelector('textarea');
            const empty = el ? (el.innerText||el.value||'').trim().length===0 : true;
            const res = document.querySelectorAll('model-response, [data-message-author-role="model"]').length;
            return empty || res > {before_count};
        }})()"#
    );

    if send_ready && click_send_in(cdp, &tab_sid).await {
        for _ in 0..12 {
            tokio::time::sleep(Duration::from_millis(80)).await;
            if let Ok(v) = cdp.eval_in(&submitted_js, &tab_sid).await {
                if check_submitted(v) {
                    sent_ok = true;
                    break;
                }
            }
        }
    }
    if !sent_ok {
        // 포커스 복구 후 Enter + 버튼 재클릭 폴백
        let _ = cdp
            .eval_in(
                "const e=document.querySelector('div.ql-editor')||document.querySelector('div[contenteditable=\"true\"]'); if(e) e.focus();",
                &tab_sid,
            )
            .await;
        let _ = cdp.press_enter_in(&tab_sid).await;
        for _ in 0..10 {
            tokio::time::sleep(Duration::from_millis(90)).await;
            if let Ok(v) = cdp.eval_in(&submitted_js, &tab_sid).await {
                if check_submitted(v) {
                    sent_ok = true;
                    break;
                }
            }
        }
    }
    if !sent_ok {
        let _ = click_send_in(cdp, &tab_sid).await;
        tokio::time::sleep(Duration::from_millis(250)).await;
        if let Ok(v) = cdp.eval_in(&submitted_js, &tab_sid).await {
            sent_ok = check_submitted(v);
        }
    }
    if !sent_ok {
        // 전송 자체가 실패했으면 고아 user_msg 제거 후 즉시 에러 반환 (120초 먹통 방지!)
        let _ = db.persona_delete_message(user_msg.id);
        emit_stream(app, session_id, "error", "", "메시지 전송 실패", &tool_calls, started);
        anyhow::bail!("Gemini 입력창에서 메시지 발송이 완료되지 않았습니다. Chrome 창에서 로그인·입력창 상태를 확인한 뒤 다시 시도해 주세요.");
    }
    let _ = db.persona_touch_session(session_id, pending_auto_title.as_deref());

    emit_stream(
        app,
        session_id,
        "thinking",
        "",
        &format!("{}이(가) 생각을 고르는 중…", session.persona_name),
        &tool_calls,
        started,
    );

    // 7) 200ms 고속 스트리밍 폴링 + MCP 0ms 즉시 알림 + 권한 카드 자동 승인 + 마크다운 보존 추출
    let before_imgs_json = serde_json::to_string(&before_imgs)?;
    // 세션 auto_allow_mcp 가 켜져 있으면 effective_mcp 여부와 무관하게 항상 권한 카드를 감시·자동 승인한다!
    // (이전 턴에서 @mcpsrt 가 연결된 세션은 후속 턴에서도 Gemini 가 자율적으로 MCP 도구를 호출함)
    // [fix] 자동 승인 범위: MCP 도구 카드(mcpsrt/MCP/도구 문구가 있는 카드)로만 좁힘. 일반 Gemini 권한 카드는 승인하지 않음.
    let auto_allow_js = if session.auto_allow_mcp { "true" } else { "false" };
    let poll_js = format!(
        r#"(function(){{
            const beforeImgs = new Set({before_imgs_json});
            const vis = e => !!(e && (e.offsetParent || e.getClientRects().length));
            function deepQueryAll(root, sel) {{
                const out = [...root.querySelectorAll(sel)];
                for (const el of root.querySelectorAll('*')) {{
                    if (el.shadowRoot) out.push(...deepQueryAll(el.shadowRoot, sel));
                }}
                return out;
            }}
            window.__nsAllowMap = window.__nsAllowMap || new WeakMap();
            let autoApproved = '';
            let permissionPending = false;

            const allBtns = deepQueryAll(document, 'button, [role="button"]').filter(b => vis(b) && !b.disabled);
            const alwaysBtn = allBtns.find(b => {{
                const t = ((b.innerText || '') + ' ' + (b.getAttribute('aria-label') || '')).trim();
                return /(항상 허용|항상 사용|Always allow)/i.test(t)
                    && !!b.closest('model-response, [role="dialog"], .tool-confirmation, [class*="permission"], [class*="confirm"], .cdk-overlay-pane');
            }});
            const onceBtn = !alwaysBtn ? allBtns.find(b => {{
                const t = ((b.innerText || '') + ' ' + (b.getAttribute('aria-label') || '')).trim();
                return /^(한 번 허용|허용|Allow|Allow once)$/i.test(t)
                    && !!b.closest('model-response, [role="dialog"], .tool-confirmation, [class*="permission"], [class*="confirm"]');
            }}) : null;
            const permBtn = alwaysBtn || onceBtn;
            // [fix] 자동 승인은 MCP 도구 카드로만 좁힌다: 카드 주변 문구에 mcpsrt/MCP/도구/tool이 없으면 클릭하지 않음
            const permCtx = permBtn ? (((permBtn.closest('model-response, [role="dialog"], .tool-confirmation, [class*="permission"], [class*="confirm"], .cdk-overlay-pane') || null)?.innerText || '') + ' ' + (permBtn.innerText || '')) : '';
            const isMcpCard = /mcpsrt|mcp|도구|tool/i.test(permCtx);
            if (permBtn) {{
                permissionPending = true;
                if ({auto_allow_js} && isMcpCard) {{
                    const prev = window.__nsAllowMap.get(permBtn) || {{ n: 0, ts: 0 }};
                    const now = Date.now();
                    if (prev.n < 3 && (now - prev.ts) > 700) {{
                        window.__nsAllowMap.set(permBtn, {{ n: prev.n + 1, ts: now }});
                        autoApproved = (permBtn.innerText || permBtn.getAttribute('aria-label') || '항상 허용').trim();
                        try {{ permBtn.scrollIntoView({{ block: 'center' }}); }} catch(e) {{}}
                        permBtn.click();
                    }}
                }}
            }}

            // 2) 마크다운 보존 DOM 워커 (사고 과정/도구 배지/아이콘 제외, 표·번호목록·구분선 보존)
            function domToMd(root) {{
                if (!root) return '';
                const skipTag = new Set(['SCRIPT','STYLE','SVG','MAT-ICON','MODEL-THOUGHTS','MESSAGE-ACTIONS','TTS-CONTROL','SOURCE-FOOTNOTE','SOURCES-CAROUSEL-INLINE','SOURCE-INLINE-CHIP','SUP']);
                function walk(node, olIdx) {{
                    if (node.nodeType === 3) return node.nodeValue || '';
                    if (node.nodeType !== 1) return '';
                    const tag = node.tagName;
                    if (skipTag.has(tag)) return '';
                    if (tag === 'BUTTON') {{
                        if (node.closest('message-actions, model-thoughts, .response-footer, sources-carousel-inline, source-inline-chip')) return '';
                        const bTxt = (node.innerText || '').trim();
                        if (!bTxt || node.querySelector('mat-icon')) return '';
                        return bTxt;
                    }}
                    const cls = (typeof node.className === 'string' ? node.className : '').toLowerCase();
                    const toks = cls.split(/\s+/).filter(Boolean);
                    if (toks.some(t => t.startsWith('thought') || t.startsWith('tool-call') || t.startsWith('tool-status'))) return '';
                    if (tag === 'BR') return '\n';
                    if (tag === 'HR') return '\n---\n';
                    if (tag === 'PRE') {{
                        const codeEl = node.querySelector('code');
                        const raw = (codeEl ? codeEl.innerText : node.innerText) || '';
                        const langM = codeEl ? (codeEl.className || '').match(/language-([\w+-]+)/) : null;
                        const lang = langM ? langM[1] : '';
                        return '\n```' + lang + '\n' + raw.replace(/\n$/, '') + '\n```\n';
                    }}
                    if (tag === 'CODE') {{
                        const t = (node.innerText || '').trim();
                        return t ? '`' + t + '`' : '';
                    }}
                    if (tag === 'TABLE') {{
                        const rows = [...node.querySelectorAll('tr')].map(tr =>
                            [...tr.children].filter(c => c.tagName === 'TH' || c.tagName === 'TD')
                                .map(c => walk(c, 0).replace(/[\r\n]+/g, ' ').replace(/\|/g, '\\|').trim())
                        ).filter(r => r.length > 0);
                        if (!rows.length) return '';
                        const cols = Math.max(...rows.map(r => r.length));
                        const pad = r => Array.from({{ length: cols }}, (_, i) => r[i] || '').join(' | ');
                        const sep = Array.from({{ length: cols }}, () => '---').join(' | ');
                        const body = rows.slice(1).map(r => '| ' + pad(r) + ' |').join('\n');
                        return '\n| ' + pad(rows[0]) + ' |\n| ' + sep + ' |\n' + (body ? body + '\n' : '');
                    }}
                    if (tag === 'OL') {{
                        let idx = 1;
                        let out = '';
                        for (const c of node.childNodes) {{
                            if (c.nodeType === 1 && c.tagName === 'LI') {{
                                out += walk(c, idx++);
                            }} else {{
                                out += walk(c, 0);
                            }}
                        }}
                        return out.endsWith('\n') ? out : (out ? out + '\n' : '');
                    }}
                    let inner = '';
                    for (const c of node.childNodes) inner += walk(c, 0);
                    if (tag === 'STRONG' || tag === 'B') {{
                        const t = inner.trim();
                        return t ? '**' + t + '**' : '';
                    }}
                    if (tag === 'EM' || tag === 'I') {{
                        const t = inner.trim();
                        return t ? '*' + t + '*' : '';
                    }}
                    if (tag === 'A') {{
                        const href = node.getAttribute('href') || '';
                        const t = inner.trim();
                        if (href && /^https?:\/\//i.test(href) && t && t !== href) return '[' + t + '](' + href + ')';
                        return t || href;
                    }}
                    if (tag === 'LI') return (olIdx > 0 ? olIdx + '. ' : '- ') + inner.trim() + '\n';
                    if (/^H[1-6]$/.test(tag)) {{
                        const lvl = '#'.repeat(parseInt(tag[1], 10));
                        return '\n' + lvl + ' ' + inner.trim() + '\n';
                    }}
                    if (tag === 'BLOCKQUOTE') return '\n> ' + inner.trim().replace(/\n/g, '\n> ') + '\n';
                    if (tag === 'P') {{
                        // [fix] 문단은 빈 줄로 구분해 카톡식 멀티 말풍선 분리가 가능하게 보존
                        return inner.endsWith('\n\n') ? inner : (inner ? inner.replace(/\n+$/, '') + '\n\n' : '');
                    }}
                    if (tag === 'DIV' || tag === 'UL') {{
                        return inner.endsWith('\n') ? inner : (inner ? inner + '\n' : '');
                    }}
                    return inner;
                }}
                return walk(root, 0).replace(/\n{{3,}}/g, '\n\n').trim();
            }}

            const res = [...document.querySelectorAll('model-response, [data-message-author-role="model"]')];
            const stopBtn = [...document.querySelectorAll('button')].find(b => {{
                const lbl = (b.getAttribute('aria-label') || '') + ' ' + (b.getAttribute('mattooltip') || '') + ' ' + (b.innerText || '');
                const hasStopIcon = !!b.querySelector('mat-icon[fonticon="stop"], mat-icon[data-mat-icon-name="stop"], [data-mat-icon-name="stop_circle"], .stop-icon');
                return (/생성 중지|응답 중지|대답 중지|응답 중단|대답 중단|중지|중단|stop|cancel/i.test(lbl) || hasStopIcon) && vis(b);
            }});
            const last = res.length ? res[res.length - 1] : null;
            let text = '';
            let imgSrc = '';
            let hasActions = false;
            let spinner = false;
            if (last) {{
                spinner = !!last.querySelector('mat-progress-spinner, [role="progressbar"], .loading, .thinking, .response-pending');
                hasActions = !!last.querySelector('message-actions button, button[aria-label*="복사"], button[aria-label*="Copy"], button[aria-label*="좋아요"], button[aria-label*="Good"], button[aria-label*="싫어요"], button[aria-label*="다시 생성"]');
                const mds = [...last.querySelectorAll('message-content .markdown, .model-response-text .markdown, .markdown')];
                if (mds.length) {{
                    text = mds.map(m => domToMd(m)).filter(Boolean).join('\n\n').trim();
                }} else {{
                    const mc = last.querySelector('message-content') || last.querySelector('.model-response-text');
                    if (mc) {{
                        text = domToMd(mc) || (mc.innerText || '').trim();
                    }} else if (hasActions) {{
                        text = (last.innerText || '').trim();
                    }}
                }}
                const imgs = [...last.querySelectorAll('img')].filter(i =>
                    i.src && ((i.naturalWidth >= 100 || i.width >= 100) || (i.alt || '').includes('{img_tag}'))
                );
                const fresh = imgs.find(i => !beforeImgs.has(i.src)) || imgs[imgs.length - 1];
                if (fresh && !beforeImgs.has(fresh.src)) imgSrc = fresh.src;
                const rawLast = (last.innerText || '');
                if (/사용하도록 허용하시겠습니까|권한을 검토하세요|allow .* to use/i.test(rawLast)) {{
                    permissionPending = true;
                }}
            }}
            return JSON.stringify({{
                count: res.length,
                generating: !!stopBtn || spinner,
                hasActions,
                text,
                imgSrc,
                autoApproved,
                permissionPending
            }});
        }})()"#
    );

    let mut last_sig = String::new();
    let mut last_streamed = String::new();
    let mut stable = 0u32;
    let mut was_canceled = false;
    let mut timed_out = false;
    let mut final_text = String::new();
    let mut final_img_src = String::new();
    let mut mcp_direct_msg: Option<PersonaMessage> = None;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(120);

    loop {
        if cancel_flag.load(Ordering::SeqCst) {
            click_stop_in(cdp, &tab_sid).await;
            emit_stream(app, session_id, "canceled", &final_text, "대화가 중단되었습니다", &tool_calls, started);
            if !final_text.trim().is_empty() {
                // [fix] 부분 답은 완성된 답이 아님을 표시하고 저장 (아래에서 [중단됨] 표기 추가)
                was_canceled = true;
                break;
            }
            // [fix] 답이 없으면 고아 user_msg를 삭제하고 취소 에러 반환
            let _ = db.persona_delete_message(user_msg.id);
            anyhow::bail!("전송이 취소되었습니다.");
        }
        if tokio::time::Instant::now() >= deadline {
            // [fix] 120초 타임아웃: 잘린 답임을 표시하고 저장
            timed_out = true;
            break;
        }

        // 200ms 폴링 타이머 vs MCP 실시간 이벤트 즉시 깨우기(0ms!)
        let mut woke_by_reply = false;
        tokio::select! {
            _ = tokio::time::sleep(Duration::from_millis(200)) => {}
            ev = mcp_rx.recv() => {
                if let Ok(e) = ev {
                    match e.kind.as_str() {
                        "tool_start" => {
                            emit_stream(
                                app,
                                session_id,
                                "tool",
                                &last_streamed,
                                &format!("⚡ PC 도구 실행 중: {}", e.tool_name),
                                &tool_calls,
                                started,
                            );
                        }
                        "tool_done" => {
                            tool_calls.push(ToolCallRecord {
                                name: e.tool_name.clone(),
                                preview: e.preview.clone(),
                                ok: e.ok,
                                duration_ms: e.duration_ms,
                            });
                            emit_stream(
                                app,
                                session_id,
                                "tool",
                                &last_streamed,
                                &format!("{} {} ({}ms)", if e.ok { "✅" } else { "⚠️" }, e.tool_name, e.duration_ms),
                                &tool_calls,
                                started,
                            );
                        }
                        "reply_written" => {
                            if e.session_id.as_deref() == Some(session_id)
                                && e.message_id.unwrap_or(0) > before_max_assistant_id
                            {
                                woke_by_reply = true;
                            }
                        }
                        _ => {}
                    }
                }
            }
        }

        // 1) MCP persona_send_reply 로 SQLite 에 직접 기록된 답장 확인 (즉시 깨어남 + 안전망)
        if woke_by_reply || effective_mcp {
            if let Ok(msgs) = db.persona_list_messages(session_id) {
                if let Some(found) = msgs
                    .into_iter()
                    .rev()
                    .find(|m| m.role == "assistant" && m.id > before_max_assistant_id)
                {
                    mcp_direct_msg = Some(found);
                    // 같은 턴에 이미지도 생성됐는지 1회 확인 (기존 데드코드 버그 수정!)
                    if let Ok(v) = cdp.eval_in(&poll_js, &tab_sid).await {
                        if let Some(img) = v
                            .as_str()
                            .and_then(|s| serde_json::from_str::<Value>(s).ok())
                            .and_then(|p| p.get("imgSrc").and_then(|x| x.as_str()).map(str::to_string))
                        {
                            final_img_src = img;
                        }
                    }
                    break;
                }
            }
        }

        // 2) DOM 스트리밍 폴링
        let v = cdp.eval_in(&poll_js, &tab_sid).await.unwrap_or(Value::Null);
        let parsed: Value = v
            .as_str()
            .and_then(|s| serde_json::from_str(s).ok())
            .unwrap_or(Value::Null);
        let count = parsed.get("count").and_then(|x| x.as_u64()).unwrap_or(0);
        let generating = parsed.get("generating").and_then(|x| x.as_bool()).unwrap_or(false);
        let has_actions = parsed.get("hasActions").and_then(|x| x.as_bool()).unwrap_or(false);
        let txt = parsed.get("text").and_then(|x| x.as_str()).unwrap_or("").to_string();
        let img = parsed.get("imgSrc").and_then(|x| x.as_str()).unwrap_or("").to_string();
        let auto_approved = parsed
            .get("autoApproved")
            .and_then(|x| x.as_str())
            .unwrap_or("");
        let permission_pending = parsed
            .get("permissionPending")
            .and_then(|x| x.as_bool())
            .unwrap_or(false);

        if !auto_approved.is_empty() {
            tool_calls.push(ToolCallRecord {
                name: "gemini_auto_allow".into(),
                preview: format!("권한 카드 자동 승인: {auto_approved}"),
                ok: true,
                duration_ms: 0,
            });
            emit_stream(
                app,
                session_id,
                "tool",
                &last_streamed,
                &format!("✅ MCP 권한 자동 허용 ({auto_approved}) — 작업 이어가는 중…"),
                &tool_calls,
                started,
            );
            stable = 0;
        }

        let low_txt = txt.trim().to_lowercase();
        let is_tool_noise = permission_pending
            || !auto_approved.is_empty()
            || txt.contains("사용하도록 허용하시겠습니까")
            || txt.contains("권한을 검토하세요")
            || low_txt.contains("allow gemini to use")
            || low_txt.contains("review permissions")
            || (img.is_empty()
                && (low_txt == "mcpsrt"
                    || low_txt == "@mcpsrt"
                    || low_txt == "mcpsrt 사용 중"
                    || low_txt == "도구 실행 중"
                    || low_txt == "생각하는 과정 표시"
                    || low_txt == "show thinking"));

        let txt_norm = normalize_reply_fp(&txt);
        // [fix] 12자 이상 문장이 전송 직전 마지막 DOM 응답 또는 DB 직전 턴 답변과 동일하면 과거 잔상으로 차단
        let is_stale_prev_reply = txt_norm.chars().count() >= 12
            && ((!before_last_norm.is_empty() && txt_norm == before_last_norm)
                || (!prev_db_reply_norm.is_empty() && txt_norm == prev_db_reply_norm));

        // 실시간 스트리밍 푸시: 새 글자가 나타나는 즉시 UI 말풍선 갱신! (권한 카드 문구·과거 잔상 제외)
        if count > before_count && !txt.is_empty() && !is_tool_noise && !is_stale_prev_reply && txt != last_streamed {
            last_streamed = txt.clone();
            emit_stream(
                app,
                session_id,
                "streaming",
                &last_streamed,
                &format!("{}이(가) 답하는 중…", session.persona_name),
                &tool_calls,
                started,
            );
        }

        if generating || is_tool_noise || permission_pending || is_stale_prev_reply {
            stable = 0;
        } else if count > before_count && (!txt.is_empty() || !img.is_empty()) {
            let sig = format!("{txt}||{img}");
            // [fix] 완료 판정 안정 시간 상향: 액션 버튼 있으면 800ms(4×200ms), 없으면 1600ms(8×200ms) — 도구 실행·지연으로 1초 넘게 멈추면 잘린 답 저장 방지
            let req_stable = if has_actions { 4 } else { 8 };
            if sig == last_sig {
                stable += 1;
                if stable >= req_stable {
                    final_text = txt;
                    final_img_src = img;
                    break;
                }
            } else {
                last_sig = sig;
                stable = 1;
            }
        }
        if count > before_count && !is_tool_noise && !is_stale_prev_reply {
            final_text = txt;
            final_img_src = img;
        }
    }

    // 8) 대화 URL(/app/<id>) 확보 및 저장
    let mut new_chat_url: Option<String> = if needs_recovery {
        None
    } else {
        session.chat_url.clone()
    };
    if let Ok(v) = cdp.eval_in("location.href", &tab_sid).await {
        if let Some(h) = v.as_str() {
            if extract_gemini_chat_id(h).is_some() {
                let _ = db.persona_set_chat_url(session_id, h);
                new_chat_url = Some(h.to_string());
            }
        }
    }

    let tools_json = if tool_calls.is_empty() {
        None
    } else {
        serde_json::to_string(&tool_calls).ok()
    };

    // MCP가 직접 SQLite에 쓴 답장이 있으면 이미지/도구 이력까지 보강해 반환!
    if let Some(mut msg) = mcp_direct_msg {
        if msg.image_path.is_none() && !final_img_src.is_empty() {
            if let Some(saved) =
                save_generated_image_in(cdp, &tab_sid, &final_img_src, paths, session_id, msg.id)
                    .await
            {
                let _ = db.persona_update_message_image(msg.id, &saved, Some(&img_tag));
                msg.image_path = Some(saved);
                msg.image_tag = Some(img_tag.clone());
            }
        }
        if let Some(ref tj) = tools_json {
            let _ = db.persona_update_message_tools(msg.id, tj);
            msg.tool_calls_json = Some(tj.clone());
        }
        let elapsed_ms = started.elapsed().as_millis() as u64;
        emit_stream(app, session_id, "done", &msg.content, "완료", &tool_calls, started);
        return Ok(PersonaTurnResult {
            user_message: user_msg,
            assistant_message: msg,
            chat_url: new_chat_url,
            elapsed_ms,
            used_mcp: effective_mcp,
            tool_calls,
        });
    }

    let mut final_text = sanitize_model_text(&final_text);
    // [fix] 취소·타임아웃으로 중단된 답은 완성된 답처럼 보이지 않게 표기
    if was_canceled && !final_text.is_empty() {
        final_text.push_str("\n\n[⛔ 중단됨 — 답이 완성되지 않았습니다]");
    }
    if timed_out && !final_text.is_empty() {
        final_text.push_str("\n\n[⏱ 시간 초과 — 답이 잘렸을 수 있습니다]");
    }
    if looks_like_permission_card(&final_text) {
        // 권한 카드 문구는 답변으로 저장하지 않는다 (자동 승인 후속 답변이 없으면 안내로 실패 처리)
        final_text.clear();
    }
    if final_text.is_empty() && final_img_src.is_empty() {
        emit_stream(app, session_id, "error", "", "응답 시간 초과", &tool_calls, started);
        let _ = db.persona_delete_message(user_msg.id);
        anyhow::bail!(
            "Gemini가 MCP 권한 카드만 띄우고 답변을 완성하지 못했습니다. \
             [⚙ 설정 → PC·속도 → 항상 허용 자동 승인]이 켜져 있는지, MCP 서버가 켜져 있는지 확인해 주세요."
        );
    }

    let clean_reply = if final_text.is_empty() && !final_img_src.is_empty() {
        "이 순간에 어울리는 장면을 그려봤어.".to_string()
    } else {
        final_text
    };

    let mut assistant_msg = db.persona_insert_message_full(
        session_id,
        "assistant",
        &clean_reply,
        None,
        None,
        tools_json.as_deref(),
    )?;

    if !final_img_src.is_empty() {
        if let Some(saved) = save_generated_image_in(
            cdp,
            &tab_sid,
            &final_img_src,
            paths,
            session_id,
            assistant_msg.id,
        )
        .await
        {
            let _ = db.persona_update_message_image(assistant_msg.id, &saved, Some(&img_tag));
            assistant_msg.image_path = Some(saved);
            assistant_msg.image_tag = Some(img_tag.clone());
        }
    }

    let elapsed_ms = started.elapsed().as_millis() as u64;
    emit_stream(app, session_id, "done", &clean_reply, "완료", &tool_calls, started);

    Ok(PersonaTurnResult {
        user_message: user_msg,
        assistant_message: assistant_msg,
        chat_url: new_chat_url,
        elapsed_ms,
        used_mcp: effective_mcp,
        tool_calls,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_pc_intents_accurately() {
        assert!(detect_pc_intent("지금 내 화면 봐줘"));
        assert!(detect_pc_intent("볼륨 좀 줄여줘"));
        assert!(detect_pc_intent("팟플 재생 중인 영상 자막 만들어줘"));
        assert!(detect_pc_intent("10분 뒤에 물 마시라고 알려줘"));
        assert!(detect_pc_intent("이거 기억해줘: 나는 아이스 아메리카노 좋아해"));
        assert!(!detect_pc_intent("오늘 기분 어때? 점심 뭐 먹었어?"));
    }

    #[test]
    fn detects_real_image_mime() {
        assert_eq!(detect_image_mime(&[0xFF, 0xD8, 0xFF, 0xE0], "x.png"), "image/jpeg");
        assert_eq!(detect_image_mime(b"GIF89a...", "a.bin"), "image/gif");
        assert_eq!(detect_image_mime(b"RIFF1234WEBP", "a.bin"), "image/webp");
        assert_eq!(detect_image_mime(&[0x89, b'P', b'N', b'G'], "a.jpg"), "image/png");
    }

    #[test]
    fn db_persona_presets_sessions_memories_roundtrip() {
        let dir = std::env::temp_dir().join(format!("nyangsub_persona_db_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db = Db::open(&dir.join("app.db")).unwrap();

        let presets = db.persona_list_presets().unwrap();
        assert!(presets.len() >= 9);
        assert!(presets.iter().any(|p| p.name == "사만다"));
        assert!(presets.iter().any(|p| p.name == "AI냥"));

        let req = PersonaSessionCreate {
            title: "테스트 대화".into(),
            persona_name: "사만다".into(),
            persona_prompt: "따뜻한 동반자".into(),
            ..Default::default()
        };
        let sess = db.persona_create_session("pc_test1", &req).unwrap();
        assert_eq!(sess.model_speed, "fast");
        assert_eq!(sess.mcp_mode, "auto");

        let updated = db
            .persona_update_session(
                &sess.id,
                &PersonaSessionPatch {
                    persona_name: Some("AI냥".into()),
                    voice: Some("ko-KR-JiMinNeural".into()),
                    pinned: Some(true),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(updated.persona_name, "AI냥");
        assert_eq!(updated.voice, "ko-KR-JiMinNeural");
        assert!(updated.pinned);

        let m1 = db.persona_add_memory("global", "preference", "커피 좋아함", 4).unwrap();
        let m2 = db.persona_add_memory("global", "preference", "커피 좋아함", 5).unwrap();
        assert_eq!(m1.id, m2.id); // 중복 기억은 갱신
        assert_eq!(m2.importance, 5);

        let mems = db.persona_list_memories(Some(&sess.id), 10).unwrap();
        assert_eq!(mems.len(), 1);
        assert!(db.persona_delete_memory(m1.id).unwrap());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn duplicate_assistant_replies_merge_into_one() {
        let dir = std::env::temp_dir().join(format!("nyangsub_persona_dup_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db = Db::open(&dir.join("app.db")).unwrap();

        let req = PersonaSessionCreate {
            title: "중복 테스트".into(),
            persona_name: "찐여친".into(),
            persona_prompt: "테스트 페르소나".into(),
            ..Default::default()
        };
        let sess = db.persona_create_session("pc_dup", &req).unwrap();
        db.persona_insert_message(&sess.id, "user", "안녕", None, None).unwrap();
        let a = db.persona_insert_message(&sess.id, "assistant", "짧은 답", None, None).unwrap();
        let b = db
            .persona_insert_message(&sess.id, "assistant", "더 길고 완전한 답변입니다", Some("img.png"), None)
            .unwrap();
        assert_eq!(a.id, b.id, "같은 턴의 두 번째 답장은 새 행이 아니라 병합돼야 함");
        let msgs = db.persona_list_messages(&sess.id).unwrap();
        assert_eq!(msgs.len(), 2);
        assert_eq!(msgs[1].content, "더 길고 완전한 답변입니다");
        assert_eq!(msgs[1].image_path.as_deref(), Some("img.png"));

        db.persona_insert_message(&sess.id, "user", "또 안녕", None, None).unwrap();
        let c = db.persona_insert_message(&sess.id, "assistant", "새 턴 답장", None, None).unwrap();
        assert_ne!(b.id, c.id, "새 사용자 턴의 답장은 별도 메시지여야 함");
        assert_eq!(db.persona_list_messages(&sess.id).unwrap().len(), 4);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn legacy_duplicate_replies_are_cleaned_on_open() {
        let dir = std::env::temp_dir().join(format!("nyangsub_persona_dup_clean_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("app.db");
        {
            let db = Db::open(&db_path).unwrap();
            let req = PersonaSessionCreate {
                title: "레거시 중복".into(),
                persona_name: "찐여친".into(),
                persona_prompt: "테스트".into(),
                ..Default::default()
            };
            db.persona_create_session("pc_legacy", &req).unwrap();
        }
        // 과거 버전이 남긴 중복 행을 raw SQL 로 주입하고 정리 rev 를 되돌려 1회 정리를 유도한다.
        {
            let conn = rusqlite::Connection::open(&db_path).unwrap();
            conn.execute("DELETE FROM settings WHERE key='persona_dup_cleanup_rev'", [])
                .unwrap();
            conn.execute(
                "INSERT INTO persona_messages(session_id, role, content, created_at) VALUES('pc_legacy','user','안녕','t')",
                [],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO persona_messages(session_id, role, content, image_tag, created_at) VALUES('pc_legacy','assistant','짧음','g','t')",
                [],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO persona_messages(session_id, role, content, created_at) VALUES('pc_legacy','assistant','훨씬 더 길고 완전한 답장입니다','t')",
                [],
            )
            .unwrap();
        }
        let db = Db::open(&db_path).unwrap();
        let msgs = db.persona_list_messages("pc_legacy").unwrap();
        assert_eq!(msgs.len(), 2, "레거시 연속 답장은 1개로 병합돼야 함");
        assert_eq!(msgs[1].content, "훨씬 더 길고 완전한 답장입니다");
        assert_eq!(msgs[1].image_tag.as_deref(), Some("g"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn tts_helpers_wav_keys_and_voice_map() {
        let wav = pcm16_to_wav(&[0, 1, 2, 3], 24000, 1);
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(&wav[8..12], b"WAVE");
        assert_eq!(wav.len(), 48);

        let keys = parse_tts_keys("short\nAIzaSyTestKeyOne1234567890, AIzaSyTestKeyTwo1234567890");
        assert_eq!(keys.len(), 2);

        assert_eq!(map_to_gemini_voice("ko-KR-SunHiNeural"), "Aoede");
        assert_eq!(map_to_gemini_voice("ko-KR-InJoonNeural"), "Charon");
        assert_eq!(map_to_gemini_voice("Kore"), "Kore");
    }

    #[test]
    fn tikitaka_style_and_compact_anchor_behave_cleanly() {
        let (style_rule, len_rule) = style_instructions("casual", "tikitaka");
        assert!(style_rule.contains("괄호 행동 지문"));
        assert!(len_rule.contains("1~2문장"));
        assert!(len_rule.contains("빈 줄"));

        let light = compact_turn_anchor("찐여친", "너는 오래 사귄 현실 찐여친이야.", "casual", "tikitaka", None, "", false);
        assert!(light.contains("지문금지"));
        assert!(!light.contains("핵심:"));
        assert!(light.chars().count() < 70);

        let periodic = compact_turn_anchor("찐여친", "너는 오래 사귄 현실 찐여친이야.", "casual", "tikitaka", Some("창: 메모장"), "", true);
        assert!(periodic.contains("창: 메모장"));
        assert!(periodic.contains("핵심:"));
    }

    #[test]
    fn builtin_presets_v2_migration_upgrades_v1_and_keeps_custom() {
        let dir = std::env::temp_dir().join(format!("nyangsub_preset_v2_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("app.db");

        // 1) DB 초기화 후 v1 상태로 되돌려 시뮬레이션
        {
            let db = Db::open(&db_path).unwrap();
            db.set_setting("builtin_persona_presets_rev", "1").unwrap();
            let v1_gf = PersonaSessionCreate {
                title: "찐여친".into(),
                persona_name: "찐여친".into(),
                persona_prompt: "너는 사용자를 세상에서 제일 아끼고 사랑하는 애교 만점 연인이야. 테스트".into(),
                speech_style: Some("roleplay".into()),
                reply_length: Some("short".into()),
                ..Default::default()
            };
            db.persona_create_session("pc_v1_gf", &v1_gf).unwrap();
            db.persona_set_chat_url("pc_v1_gf", "https://gemini.google.com/app/old123")
                .unwrap();

            let custom_gf = PersonaSessionCreate {
                title: "커스텀 여친".into(),
                persona_name: "찐여친".into(),
                persona_prompt: "사용자가 직접 커스텀한 여친 프롬프트".into(),
                speech_style: Some("roleplay".into()),
                reply_length: Some("medium".into()),
                ..Default::default()
            };
            db.persona_create_session("pc_custom_gf", &custom_gf).unwrap();
        }

        // 2) 재오픈 시 rev 2 마이그레이션 실행 검증
        {
            let db = Db::open(&db_path).unwrap();
            let gf = db.persona_get_session("pc_v1_gf").unwrap();
            assert_eq!(gf.speech_style, "casual");
            assert_eq!(gf.reply_length, "tikitaka");
            assert!(gf.chat_url.is_none());
            assert!(gf.persona_prompt.contains("[말투 예시]"));

            let custom = db.persona_get_session("pc_custom_gf").unwrap();
            assert_eq!(custom.persona_prompt, "사용자가 직접 커스텀한 여친 프롬프트");
            assert_eq!(custom.speech_style, "roleplay");
            assert_eq!(custom.reply_length, "medium");

            let presets = db.persona_list_presets().unwrap();
            for p in presets.iter().filter(|x| x.is_builtin) {
                assert!(p.prompt.contains("[말투 예시]"), "missing few-shot in {}", p.name);
            }
        }

        let _ = std::fs::remove_dir_all(&dir);
    }
}
