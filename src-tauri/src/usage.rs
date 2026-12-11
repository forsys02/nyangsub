//! Gemini 사용량(현재/주간) 조회와 90% 초과 시 자막 생성 일시중단 판단.
//! 페이지: https://gemini.google.com/usage?hl=ko&authuser=<이메일>
//! 실측 텍스트 예:
//!   현재 사용량 / info / 0% 사용됨 / 오후 6:11에 초기화
//!   주간 한도 / 12월 9일 오전 1:11에 초기화 / 2% 사용됨

use std::time::Duration;

use serde::Serialize;

use crate::chrome::{ChromeSession, ChromeState};
use crate::config::Paths;
use crate::db::Db;

pub const USAGE_URL: &str = "https://gemini.google.com/usage?hl=ko";
/// 이 비율 이상이면 자막 생성을 일시중단한다.
pub const PAUSE_PCT: f64 = 90.0;
const REFRESH_SECS: u64 = 600;

#[derive(Debug, Clone, Default, Serialize)]
pub struct UsageInfo {
    pub current_pct: Option<f64>,
    pub weekly_pct: Option<f64>,
    pub current_reset: Option<String>,
    pub weekly_reset: Option<String>,
    pub checked_at: Option<String>,
}

impl UsageInfo {
    /// 일시중단 사유 (90% 초과 시). 없으면 None.
    pub fn blocked(&self) -> Option<String> {
        if let Some(c) = self.current_pct {
            if c >= PAUSE_PCT {
                return Some(format!("현재 사용량 {c:.0}% ≥ {PAUSE_PCT:.0}%"));
            }
        }
        if let Some(w) = self.weekly_pct {
            if w >= PAUSE_PCT {
                return Some(format!("주간 한도 {w:.0}% ≥ {PAUSE_PCT:.0}%"));
            }
        }
        None
    }
}

/// 사용량 페이지 텍스트를 파싱한다 (순수 함수 · 단위 테스트 대상).
pub fn parse(text: &str) -> UsageInfo {
    let cur = text.find("현재 사용량");
    let wk = text.find("주간 한도");
    let cur_sec = match (cur, wk) {
        (Some(c), Some(w)) if c < w => &text[c..w],
        (Some(c), None) => &text[c..],
        _ => "",
    };
    let wk_sec = wk.map(|w| &text[w..]).unwrap_or("");
    UsageInfo {
        current_pct: pct_used(cur_sec),
        weekly_pct: pct_used(wk_sec),
        current_reset: reset_text(cur_sec),
        weekly_reset: reset_text(wk_sec),
        checked_at: None,
    }
}

fn pct_used(sec: &str) -> Option<f64> {
    let i = sec.find("% 사용됨")?;
    let digits: String = sec[..i]
        .chars()
        .rev()
        .take_while(|c| c.is_ascii_digit() || *c == '.')
        .collect::<String>()
        .chars()
        .rev()
        .collect();
    digits.parse().ok()
}

fn reset_text(sec: &str) -> Option<String> {
    sec.lines()
        .map(str::trim)
        .find(|l| l.contains("초기화") && !l.contains('%'))
        .map(|l| l.trim_end_matches("에 초기화").trim().to_string())
}

/// 로그인된 Chrome 으로 사용량 페이지를 읽는다.
/// ⚠️ 보이는 탭을 바꾸지 않도록 **백그라운드 탭**을 만들어 읽고 닫는다.
pub async fn fetch(session: &mut ChromeSession, authuser: Option<&str>) -> anyhow::Result<UsageInfo> {
    let url = match authuser {
        Some(e) => format!("{USAGE_URL}&authuser={e}"),
        None => USAGE_URL.to_string(),
    };
    let cdp = session.cdp().await?;
    let created = cdp
        .cmd_timeout(
            "Target.createTarget",
            serde_json::json!({ "url": url, "background": true }),
            Duration::from_secs(8),
        )
        .await?;
    let target_id = created
        .get("targetId")
        .and_then(|v| v.as_str())
        .ok_or_else(|| anyhow::anyhow!("사용량 탭 생성 실패"))?
        .to_string();
    let attached = cdp
        .cmd_timeout(
            "Target.attachToTarget",
            serde_json::json!({ "targetId": target_id, "flatten": true }),
            Duration::from_secs(5),
        )
        .await?;
    let sid = attached
        .get("sessionId")
        .and_then(|v| v.as_str())
        .ok_or_else(|| anyhow::anyhow!("사용량 탭 연결 실패"))?
        .to_string();

    let mut text = String::new();
    let mut err_streak: u32 = 0;
    for _ in 0..25 {
        tokio::time::sleep(Duration::from_secs(1)).await;
        let r = cdp
            .cmd_in_timeout(
                "Runtime.evaluate",
                serde_json::json!({
                    "expression": "document.body ? document.body.innerText.slice(0, 6000) : ''",
                    "returnByValue": true
                }),
                &sid,
                Duration::from_secs(4),
            )
            .await;
        match r {
            Ok(v) => {
                err_streak = 0;
                text = v
                    .get("result")
                    .and_then(|r| r.get("value"))
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .to_string();
                if text.contains("현재 사용량") || text.contains("주간 한도") {
                    break;
                }
            }
            Err(_) => {
                err_streak += 1;
                if err_streak >= 3 {
                    break;
                }
            }
        }
    }
    let _ = cdp
        .cmd_timeout(
            "Target.closeTarget",
            serde_json::json!({ "targetId": target_id }),
            Duration::from_secs(3),
        )
        .await;

    let info = parse(&text);
    if info.current_pct.is_none() && info.weekly_pct.is_none() {
        anyhow::bail!("사용량 페이지에서 수치를 읽지 못했습니다 (로그인/UI 변경 확인)");
    }
    Ok(info)
}

/// 최근 조회값을 DB 설정에 캐시한다 (UI 부분노출용).
pub fn save(db: &Db, info: &UsageInfo) {
    let put = |k: &str, v: String| {
        let _ = db.set_setting(k, &v);
    };
    if let Some(c) = info.current_pct {
        put("usage_current_pct", format!("{c:.0}"));
    }
    if let Some(w) = info.weekly_pct {
        put("usage_weekly_pct", format!("{w:.0}"));
    }
    if let Some(r) = &info.current_reset {
        put("usage_current_reset", r.clone());
    }
    if let Some(r) = &info.weekly_reset {
        put("usage_weekly_reset", r.clone());
    }
    put(
        "usage_checked_at",
        chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
    );
}

/// DB 에 캐시된 최근 사용량.
pub fn cached(db: &Db) -> UsageInfo {
    let get = |k: &str| db.get_setting(k).ok().flatten();
    UsageInfo {
        current_pct: get("usage_current_pct").and_then(|v| v.parse().ok()),
        weekly_pct: get("usage_weekly_pct").and_then(|v| v.parse().ok()),
        current_reset: get("usage_current_reset"),
        weekly_reset: get("usage_weekly_reset"),
        checked_at: get("usage_checked_at"),
    }
}

/// 작업용 크롬창 노출 여부 (설정 chrome_visible, 기본 on).
/// "sub"(잠수함 모드)도 화면에 보이지 않는 상태이므로 false 로 해석한다.
pub fn chrome_visible(db: &Db) -> bool {
    db.get_setting("chrome_visible")
        .ok()
        .flatten()
        .map(|v| !matches!(v.as_str(), "off" | "0" | "false" | "sub" | "submarine" | "hidden"))
        .unwrap_or(true)
}

/// 앱 시작 6초 후 1회 + 10분 주기로 사용량을 갱신한다.
/// (시작 직후 Chrome 상태 복원·로그인 열기·페르소나 워밍과 락 경합을 피하기 위해 짧게 유예)
pub fn spawn_watcher(handle: tauri::AppHandle) {
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_secs(6)).await;
        loop {
            refresh(&handle).await;
            tokio::time::sleep(Duration::from_secs(REFRESH_SECS)).await;
        }
    });
}

async fn refresh(handle: &tauri::AppHandle) {
    use tauri::Manager;
    let (Some(db), Some(paths), Some(chrome)) = (
        handle.try_state::<Db>(),
        handle.try_state::<Paths>(),
        handle.try_state::<ChromeState>(),
    ) else {
        return;
    };
    // 백그라운드 주기 조회는 사용자 조작(로그인 열기·페르소나 전송)을 절대 막지 않는다.
    let Ok(mut guard) = chrome.inner.try_lock() else {
        return;
    };
    let authuser = db.get_setting("gdrive_account_email").ok().flatten();
    let was_running = guard.is_running();
    // 사용량 조회는 항상 화면 밖(인비저블)에서 잠깐 열고, 새로 띄웠다면 즉시 닫아 빈 페이지가 남지 않게 한다.
    let ok = if was_running {
        true
    } else {
        guard.ensure(&paths, false).await.is_ok()
    };
    if ok {
        if let Ok(Ok(info)) = tokio::time::timeout(
            Duration::from_secs(35),
            fetch(&mut guard, authuser.as_deref()),
        )
        .await
        {
            save(&db, &info);
        }
        if !was_running {
            guard.shutdown().await;
        }
    }
}

#[tauri::command]
pub fn usage_status(db: tauri::State<'_, Db>) -> UsageInfo {
    cached(&db)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "사용량 한도\nPLUS\n\n현재 사용량\ninfo\n0% 사용됨\n오후 6:11에 초기화\n주간 한도\n12월 9일 오전 1:11에 초기화\n2% 사용됨\nAI Pro(으)로 사용량 2배 늘리기";

    #[test]
    fn parses_current_and_weekly() {
        let i = parse(SAMPLE);
        assert_eq!(i.current_pct, Some(0.0));
        assert_eq!(i.weekly_pct, Some(2.0));
        assert_eq!(i.current_reset.as_deref(), Some("오후 6:11"));
        assert_eq!(i.weekly_reset.as_deref(), Some("12월 9일 오전 1:11"));
        assert!(i.blocked().is_none());
    }

    #[test]
    fn blocks_at_ninety() {
        let mut i = parse(SAMPLE);
        i.current_pct = Some(90.0);
        assert!(i.blocked().is_some());
        i.current_pct = Some(10.0);
        i.weekly_pct = Some(95.0);
        assert!(i.blocked().unwrap().contains("주간"));
        i.weekly_pct = Some(89.9);
        assert!(i.blocked().is_none());
    }

    #[test]
    fn missing_markers_is_none() {
        let i = parse("로그인 필요");
        assert!(i.current_pct.is_none() && i.weekly_pct.is_none());
    }
}
