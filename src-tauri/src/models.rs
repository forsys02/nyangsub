//! 모델 목록 스캔·선택. 모델 이름은 하드코딩하지 않고 메뉴에서 읽어 변수화한다.
//! 전략: auto_second(기본=2번째) / auto_default / prefer:<이름> / ask

use std::time::Duration;

use serde::{Deserialize, Serialize};
use tauri::State;

use crate::chrome::ChromeState;
use crate::db::Db;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelItem {
    pub index: i64,
    pub label: String,
    pub selected: bool,
}

#[derive(Debug, Serialize)]
pub struct ModelScanResult {
    pub items: Vec<ModelItem>,
    pub chosen: Option<ModelItem>,
    pub strategy: String,
    pub verified: bool,
}

const JS_OPEN_MENU: &str = r#"(function(){
    const btn=[...document.querySelectorAll('button, [role="button"], [role="combobox"]')].find(b=>/모델|model|모드 선택|모델 선택/i.test(((b.getAttribute('aria-label')||'')+' '+(b.innerText||'')).trim()));
    if(!btn) return false;
    btn.click(); return true;
})()"#;

const JS_READ_ITEMS: &str = r#"(function(){
    const vis = el => !!(el.offsetParent || el.getClientRects().length);
    let nodes=[...document.querySelectorAll('[role="menuitem"], [role="menuitemradio"], [role="option"]')].filter(vis);
    // 메뉴 항목 role 이 없는 구형 UI 만 li 로 폴백 (숨은 li 오탐 방지)
    if(!nodes.length) nodes=[...document.querySelectorAll('li')].filter(vis);
    const items=nodes.map(el=>({el, label:(el.innerText||'').trim().split('\n')[0]})).filter(x=>x.label);
    return JSON.stringify(items.map((x,i)=>({
        index:i,
        label:x.label,
        selected: x.el.getAttribute('aria-checked')==='true' || /선택됨|selected/i.test(x.el.getAttribute('aria-label')||'')
    })));
})()"#;

/// 모델 메뉴에서 index 번째 항목을 클릭하는 JS (JS_READ_ITEMS 와 동일한 필터 순서).
fn js_click_item(index: i64) -> String {
    format!(
        r#"(function(i){{
            const vis = el => !!(el.offsetParent || el.getClientRects().length);
            let nodes=[...document.querySelectorAll('[role="menuitem"], [role="menuitemradio"], [role="option"]')].filter(vis);
            if(!nodes.length) nodes=[...document.querySelectorAll('li')].filter(vis);
            const items=nodes.filter(el=>(el.innerText||'').trim());
            if(!items[i]) return false;
            items[i].click(); return true;
        }})({})"#,
        index
    )
}

#[tauri::command]
pub async fn scan_models(
    db: State<'_, Db>,
    chrome: State<'_, ChromeState>,
) -> Result<ModelScanResult, String> {
    scan_impl(&db, &chrome).await.map_err(|e| e.to_string())
}

pub async fn scan_impl(db: &Db, chrome: &ChromeState) -> anyhow::Result<ModelScanResult> {
    let account_id = db.first_account_id()?;
    let mut guard = chrome.inner.lock().await;
    let cdp = guard.cdp().await?;

    let opened = cdp.eval(JS_OPEN_MENU).await?;
    if opened.as_bool() != Some(true) {
        anyhow::bail!("모델 메뉴 버튼을 찾지 못했습니다.");
    }
    tokio::time::sleep(Duration::from_millis(900)).await;

    let raw = cdp.eval(JS_READ_ITEMS).await?;
    let raw_str = raw.as_str().unwrap_or("[]").to_string();
    let items: Vec<ModelItem> = serde_json::from_str(&raw_str).unwrap_or_default();
    if items.is_empty() {
        let _ = cdp.press_escape().await;
        anyhow::bail!("모델 목록을 읽지 못했습니다 (UI 변경 의심).");
    }
    db.save_model_scan(account_id, &raw_str)?;

    let (strategy, prefer) = db.get_model_pref(account_id)?;
    let chosen = choose(&items, &strategy, prefer.as_deref());

    let mut verified = false;
    if let Some(item) = &chosen {
        verified = cdp.eval(&js_click_item(item.index)).await?.as_bool() == Some(true);
        tokio::time::sleep(Duration::from_millis(600)).await;
    } else {
        let _ = cdp.press_escape().await;
    }

    Ok(ModelScanResult {
        items,
        chosen,
        strategy,
        verified,
    })
}

/// 모델 메뉴를 열고 '2번째 항목'을 선택한다 (모델명 무관 · 실측 표준 순서).
/// 호출부가 이미 Chrome 락을 잡고 있을 때 쓰도록 Cdp 만 받는다 (scan_impl 재호출 = 교착 주의).
pub(crate) async fn pick_second_with(cdp: &mut crate::cdp::Cdp) -> anyhow::Result<Option<String>> {
    if cdp.eval(JS_OPEN_MENU).await?.as_bool() != Some(true) {
        return Ok(None);
    }
    tokio::time::sleep(Duration::from_millis(900)).await;
    let raw = cdp.eval(JS_READ_ITEMS).await?;
    let items: Vec<ModelItem> =
        serde_json::from_str(raw.as_str().unwrap_or("[]")).unwrap_or_default();
    if items.len() < 2 {
        let _ = cdp.press_escape().await;
        return Ok(None);
    }
    let clicked = cdp
        .eval(&js_click_item(items[1].index))
        .await?
        .as_bool()
        == Some(true);
    tokio::time::sleep(Duration::from_millis(600)).await;
    Ok(if clicked {
        Some(items[1].label.clone())
    } else {
        None
    })
}

pub fn choose(items: &[ModelItem], strategy: &str, prefer: Option<&str>) -> Option<ModelItem> {
    if items.is_empty() {
        return None;
    }
    match strategy {
        "auto_default" => items
            .iter()
            .find(|m| m.selected)
            .cloned()
            .or_else(|| items.first().cloned()),
        "prefer" => {
            let second = || items.get(1).cloned().or_else(|| items.first().cloned());
            match prefer {
                Some(p) if !p.trim().is_empty() => {
                    let want = normalize(p);
                    items
                        .iter()
                        .find(|m| {
                            let label = normalize(&m.label);
                            !label.is_empty() && (label.contains(&want) || want.contains(&label))
                        })
                        .cloned()
                        .or_else(second)
                }
                _ => second(),
            }
        }
        "ask" => None,
        // auto_second 포함 기본값
        _ => items.get(1).cloned().or_else(|| items.first().cloned()),
    }
}

fn normalize(s: &str) -> String {
    s.to_lowercase()
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '-' && *c != '_')
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn items() -> Vec<ModelItem> {
        vec![
            ModelItem { index: 0, label: "Flash".into(), selected: true },
            ModelItem { index: 1, label: "Pro".into(), selected: false },
            ModelItem { index: 2, label: "Thinking".into(), selected: false },
        ]
    }

    #[test]
    fn auto_second_picks_second() {
        assert_eq!(choose(&items(), "auto_second", None).unwrap().label, "Pro");
    }

    #[test]
    fn auto_default_picks_selected() {
        assert_eq!(choose(&items(), "auto_default", None).unwrap().label, "Flash");
    }

    #[test]
    fn prefer_matches_normalized() {
        assert_eq!(choose(&items(), "prefer", Some("thinking")).unwrap().label, "Thinking");
        assert_eq!(choose(&items(), "prefer", Some("없는모델")).unwrap().label, "Pro");
    }

    #[test]
    fn ask_returns_none() {
        assert!(choose(&items(), "ask", None).is_none());
    }
}
