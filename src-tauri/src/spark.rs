//! Gemini Spark 전송: 전용 Chrome(숨김) → 파일 업로드 → `/srt` 스킬 호출 → 발송 확인.
//! UI 셀렉터는 Gemini UI 변경에 대비해 후보 체인으로 탐색한다.

use std::time::Duration;

use serde::Serialize;
use serde_json::json;
use tauri::State;

use crate::cdp::Cdp;
use crate::chrome::ChromeState;
use crate::config::Paths;
use crate::db::Db;

#[derive(Debug, Serialize)]
pub struct DispatchResult {
    pub job_id: i64,
    pub files: usize,
    pub sent: bool,
    pub message: String,
}

#[tauri::command]
pub async fn spark_dispatch(
    job_id: i64,
    db: State<'_, Db>,
    paths: State<'_, Paths>,
    chrome: State<'_, ChromeState>,
) -> Result<DispatchResult, String> {
    dispatch_impl(job_id, &db, &paths, &chrome)
        .await
        .map_err(|e| e.to_string())
}

pub(crate) async fn dispatch_impl(
    job_id: i64,
    db: &Db,
    paths: &Paths,
    chrome: &ChromeState,
) -> anyhow::Result<DispatchResult> {    let job = db.get_job(job_id)?;
    if job.state != "extracted" && job.state != "retry_wait" {
        anyhow::bail!("전송 가능한 상태가 아님: {}", job.state);
    }
    let is_yt = crate::youtube::is_youtube_job_path(&job.path);
    let files: Vec<String> = job
        .mp3_path
        .as_deref()
        .unwrap_or("")
        .split('|')
        .filter(|p| !p.is_empty())
        .map(str::to_string)
        .collect();
    if !is_yt && files.is_empty() {
        anyhow::bail!("MP3 가 없습니다. 먼저 [음원추출] 를 실행하세요.");
    }

    let account_id = db.ensure_default_account(&paths.chrome_dir.join("default").to_string_lossy())?;
    // 🖥️ 작업용 크롬창 노출 여부 (설정 chrome_visible, 기본 on = 노출).
    //    앱 완성 전까지는 항상 노출해 사용자가 오류를 눈으로 확인할 수 있게 한다.
    let chrome_visible = db
        .get_setting("chrome_visible")
        .ok()
        .flatten()
        .map(|v| !matches!(v.as_str(), "off" | "0" | "false"))
        .unwrap_or(true);
    let mut guard = chrome.inner.lock().await;
    guard.ensure(paths, chrome_visible).await?;

    // 🚦 사용량 가드: 현재/주간 사용량이 90% 를 넘으면 자막 생성을 일시중단한다.
    let authuser = db.get_setting("gdrive_account_email").ok().flatten();
    if let Ok(info) = crate::usage::fetch(&mut *guard, authuser.as_deref()).await {
        crate::usage::save(db, &info);
        if let Some(why) = info.blocked() {
            let _ = db.set_state(job_id, "held_quota", &format!("Gemini 사용량 초과: {why}"));
            anyhow::bail!("Gemini 사용량이 90% 를 초과해 자막 생성을 일시중단합니다 ({why})");
        }
    }
    guard.navigate("https://gemini.google.com/app").await?;

    let login = guard.login_state().await?;
    if login != "logged_in" {
        let _ = db.set_state(job_id, "held_account", "구글 로그인 필요");
        anyhow::bail!("구글 로그인이 필요합니다. Chrome 보임 모드에서 로그인하세요.");
    }

    db.mark_dispatching(job_id, account_id)?;

    let cdp = guard.cdp().await?;
    // 0) 「태스크」 모드 진입 + 모델 선택 (스파크 캔버스).
    //    ⚠️ 채팅 모드로 보내면 일반 대화로 처리되어 Drive 산출물(.srt)이 생기지 않는다.
    let task_mode = enter_task_mode(cdp).await.unwrap_or(false);
    println!("task_mode={task_mode}");
    if !task_mode {
        // 채팅 모드로 보내면 일반 대화로 처리되어 Drive 산출물(.srt)이 생기지 않는다 →
        // 수확이 영원히 대기하므로 전송하지 않고 재시도 대기로 돌린다.
        let _ = db.set_state(job_id, "retry_wait", "Gemini '태스크' 모드 진입 실패");
        anyhow::bail!(
            "Gemini '태스크(작업)' 모드로 전환하지 못했습니다. \
             크롬 창에서 상단의 [태스크] 탭을 직접 선택한 뒤 다시 [스파크 전송]을 눌러 주세요."
        );
    }
    // 🧹 광고/공지 팝업 닫기 (팝업이 버튼을 가리는 경우 대응) - 동의 다이얼로그는 사용자 판단으로 남긴다
    let js_dismiss_popups = r#"(function(){
        const visible = el => !!(el.offsetParent || el.getClientRects().length);
        let closed = 0;
        const dialogs = [...document.querySelectorAll('[role="dialog"], dialog, gem-dialog, [role="alertdialog"]')].filter(visible);
        for (const d of dialogs) {
            const txt = d.innerText || '';
            if (/작업 맡기기|작업을 수행|동의/.test(txt)) continue;
            const b = [...d.querySelectorAll('button, [role="button"], a')].find(x => /닫기|나중에|확인|취소|시작하기|dismiss|close|later|not now|got it|알겠/i.test(((x.getAttribute('aria-label')||'') + ' ' + (x.innerText||'')).trim()));
            if (b) { b.click(); closed++; }
        }
        const banners = [...document.querySelectorAll('[role="banner"], gem-banner, [class*="promo"], [class*="notice"], [class*="upsell"]')].filter(visible);
        for (const bn of banners) {
            const b = [...bn.querySelectorAll('button')].find(x => /닫기|close|dismiss/i.test((x.getAttribute('aria-label')||'') + ' ' + (x.innerText||'')));
            if (b) { b.click(); closed++; }
        }
        return closed;
    })()"#;
    let dismissed = cdp.eval(js_dismiss_popups).await.map(|v| v.as_i64().unwrap_or(0)).unwrap_or(0);
    if dismissed > 0 {
        println!("popups dismissed={dismissed}");
        tokio::time::sleep(Duration::from_millis(800)).await;
    }
    // 🚧 보이는 동의 다이얼로그가 떠 있으면 이후 클릭/전송이 삼켜진다 → 원인을 명확히 알린다.
    let blocked_by_dialog = cdp
        .eval(
            r#"(function(){
                const dlg=[...document.querySelectorAll('[role="dialog"], dialog, gem-dialog')]
                    .filter(d=>d.offsetParent||d.getClientRects().length);
                return dlg.some(d=>/(작업 맡기기|작업을 수행|동의)/.test((d.innerText||'')));
            })()"#,
        )
        .await?
        .as_bool()
        .unwrap_or(false);
    if blocked_by_dialog {
        anyhow::bail!("Gemini 동의 다이얼로그가 열려 있습니다. 크롬 창에서 [계속] 또는 [나중에]를 눌러 주세요.");
    }
    let model = crate::models::pick_second_with(cdp).await.unwrap_or(None);
    println!("model={model:?}");
    // 1) `/srt` + 작업 목적/규칙 먼저 주입 (유튜브 링크 작업이면 링크를 함께 전달하고 파일 업로드는 생략)
    let prompt_text = if is_yt {
        format!("/srt {}\n\n{}", job.path, srt_prompt().trim_start_matches("/srt").trim())
    } else {
        srt_prompt()
    };
    let st = inject_prompt(cdp, &prompt_text).await?;
    println!("inject: {st}");

    if !is_yt {
        // 2) 업로드 버튼을 눌러 신선한 file input 확보
        //    (페이지에 이미 떠 있는 숨은 input 은 다른 컴포저 것일 수 있어 첨부가 유실된다)
        //    최신 UI 는 버튼 클릭 → 메뉴 항목('파일 업로드')까지 눌러야 input 이 생기므로 단계별로 시도한다.
        // ⚠️ 우선순위: '업로드 및 도구'(file input 생성) > '파일 추가'(네이티브 피커, input 없음)
        let js_click_upload = r#"(function(){
            const bs=[...document.querySelectorAll('button')];
            const pick=re=>bs.find(x=>re.test((x.getAttribute('aria-label')||'')+' '+(x.innerText||'')));
            const b=pick(/업로드|upload/i)||pick(/파일|첨부|file/i);
            if(b){b.click(); return ((b.getAttribute('aria-label')||'')+'|'+(b.innerText||'')).trim();} return '';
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

        // 재시도 루프: 페이지 렌더링 타이밍에 따라 첫 클릭이 '파일 추가'(input 미생성)일 수 있다.
        let mut object_id = None;
        for attempt in 0..6 {
            let _ = cdp.eval(js_dismiss_popups).await;   // 팝업이 다시 뜨면 매 시도마다 정리
            let clicked = cdp.eval(js_click_upload).await.unwrap_or_default();
            tokio::time::sleep(Duration::from_millis(1500)).await;
            object_id = cdp.eval_object(js_file_input).await?;
            if object_id.is_some() {
                break;
            }
            let _ = cdp.eval(js_click_upload_menu).await;
            tokio::time::sleep(Duration::from_millis(1500)).await;
            object_id = cdp.eval_object(js_file_input).await?;
            if object_id.is_some() {
                break;
            }
            println!("upload attempt {}: clicked={:?}", attempt, clicked.as_str().unwrap_or(""));
            tokio::time::sleep(Duration::from_millis(800)).await;
        }
        if object_id.is_none() {
            // 마지막 폴백: 버튼/메뉴 없이 DOM 에 이미 존재하는 input 을 그대로 사용
            object_id = cdp.eval_object(js_file_input).await?;
        }
        let Some(obj) = object_id else {
            let _ = db.set_state(job_id, "retry_wait", "파일 입력을 찾지 못함");
            anyhow::bail!("Gemini 파일 입력을 찾지 못했습니다.");
        };

        // 3) 업로드 (가명 MP3, 파트 전부 한 번에)
        cdp.cmd("DOM.setFileInputFiles", json!({ "files": files, "objectId": obj }))
            .await?;

        // 3-1) 첨부 확인 (최대 120초): 업로드 토스트/첨부 칩(.mp3·가명)이 보이면 확정
        let mut attached = false;
        for _ in 0..60 {
            tokio::time::sleep(Duration::from_secs(2)).await;
            let v = cdp
                .eval(
                    r#"(function(){
                        const text = document.body ? document.body.innerText : '';
                        const toast = text.includes('파일 업로드됨') || text.includes('File uploaded');
                        const chip = /ns_[0-9a-f]{6}|\.mp3/i.test(text);
                        return JSON.stringify({ toast, chip });
                    })()"#,
                )
                .await?;
            let raw = v.as_str().unwrap_or("");
            if raw.contains("\"toast\":true") || raw.contains("\"chip\":true") {
                attached = true;
                break;
            }
        }
        if !attached {
            let _ = db.set_state(job_id, "retry_wait", "첨부 확인 실패 (업로드 유실)");
            anyhow::bail!("파일 첨부를 확인하지 못했습니다.");
        }
    }

    // 4) 전송 버튼이 활성화될 때까지 대기 (최대 180초)
    //    업로드 완료의 실신호 = 첨부 + 텍스트가 준비되어 전송 버튼이 enabled 되는 것.
    let mut ready = false;
    let mut calm = 0;
    for _ in 0..90 {
        tokio::time::sleep(Duration::from_secs(2)).await;
        let v = cdp
            .eval(
                r#"(function(){
                    const btns=[...document.querySelectorAll('button')];
                    const send=btns.find(b=>(b.getAttribute('aria-label')||'').trim()==='메시지 보내기')
                        || btns.find(b=>/보내기|전송|(^|\s)send($|\s)/i.test((b.getAttribute('aria-label')||'')));
                    return JSON.stringify({ hasSend: !!send, enabled: !!send && !send.disabled });
                })()"#,
            )
            .await?;
        let raw = v.as_str().unwrap_or("");
        if raw.contains("\"enabled\":true") {
            calm += 1;
            if calm >= 2 {
                ready = true;
                break;
            }
        } else {
            calm = 0;
        }
    }
    if !ready {
        let _ = db.set_state(job_id, "retry_wait", "업로드/전송 버튼 대기 타임아웃");
        anyhow::bail!("업로드 완료를 확인하지 못했습니다 (180초).");
    }

    // 4) 전송 직전 상태 캡처 (진단: 컴포저 텍스트/첨부 여부)
    let pre_state = cdp
        .eval(
            r#"(function(){
                const eds=[...document.querySelectorAll('div[contenteditable="true"]')].map(e=>({label:e.getAttribute('aria-label')||'', text:(e.innerText||'').slice(0,60)}));
                const files=[...document.querySelectorAll('*')].filter(e=>e.childElementCount===0 && /\.mp3|ns_[0-9a-f]/i.test(e.innerText||'')).map(e=>e.innerText.trim()).slice(0,5);
                return JSON.stringify({eds, files});
            })()"#,
        )
        .await?;
    println!("pre_send_state={pre_state}");
    if let Ok(v) = cdp
        .cmd("Page.captureScreenshot", json!({ "format": "png" }))
        .await
    {
        if let Some(b64) = v.get("data").and_then(|d| d.as_str()) {
            let _ = std::fs::write(paths.cache_dir.join("dispatch_before_send.png.b64"), b64);
        }
    }

    // 5) 발송: Enter 우선 → 입력창이 남아 있으면 전송 버튼 클릭 폴백
    cdp.press_enter().await?;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let mut sent = composer_empty(cdp).await?;
    if !sent {
        let clicked = click_send(cdp).await.unwrap_or(false);
        println!("Enter 미발신 → 전송 버튼 클릭 폴백: {clicked}");
        tokio::time::sleep(Duration::from_millis(1500)).await;
    }
    if let Ok(v) = cdp
        .cmd("Page.captureScreenshot", json!({ "format": "png" }))
        .await
    {
        if let Some(b64) = v.get("data").and_then(|d| d.as_str()) {
            let _ = std::fs::write(paths.cache_dir.join("dispatch_after_send.png.b64"), b64);
        }
    }

    // 5) 발송 확인: 입력창이 비워졌는지
    for _ in 0..10 {
        if sent {
            break;
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
        sent = composer_empty(cdp).await?;
    }

    if sent {
        // 발송 직후 한도/활동중지 신호가 보이면 sent 로 확정하지 않는다.
        if let Ok(v) = cdp
            .eval("(document.body ? document.body.innerText : '').slice(0, 4000)")
            .await
        {
            let text = v.as_str().unwrap_or("");
            let low = text.to_lowercase();
            // ⚠️ 느슨한 '사용량 한도' 매칭 금지 — 업그레이드 안내문("더 높은 사용량 한도")에 오탐됨.
            let blocked = low.contains("한도에 도달")
                || low.contains("한도 초과")
                || low.contains("사용량이 한도")
                || low.contains("할당량")
                || low.contains("quota exceeded")
                || (low.contains("활동 기록") && (low.contains("사용 중지") || low.contains("꺼져")));
            if blocked {
                let state = crate::quota::apply(db, job_id, account_id, text);
                anyhow::bail!("발송 직후 계정 상태 감지 → {state}");
            }
        }
        // 대화 URL 확보: 발송 직후에는 아직 /app 일 수 있으므로 /app/<id> 로 바뀔 때까지 폴링한다.
        let mut chat_href: Option<String> = None;
        for _ in 0..15 {
            if let Ok(v) = cdp.eval("location.href").await {
                if let Some(h) = v.as_str() {
                    if let Some(pos) = h.find("/app/") {
                        let rest = &h[pos + 5..];
                        let id = rest.split(['/', '?', '#']).next().unwrap_or("");
                        if id.len() >= 8 {
                            chat_href = Some(h.to_string());
                            break;
                        }
                    }
                }
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        if let Some(h) = chat_href {
            let _ = db.set_chat_url(job_id, &h);
        }
        db.mark_sent(job_id)?;
        Ok(DispatchResult {
            job_id,
            files: files.len(),
            sent: true,
            message: "전송 완료 — 자막 수신 대기".into(),
        })
    } else {
        let text = cdp
            .eval("(document.body ? document.body.innerText : '').slice(0, 4000)")
            .await?;
        let state = crate::quota::apply(db, job_id, account_id, text.as_str().unwrap_or(""));
        anyhow::bail!("발송 확인 실패 → {state}")
    }
}

/// Quill 에디터에 텍스트를 주입하고 input/change 이벤트를 디스패치한다.
pub(crate) async fn inject_prompt(cdp: &mut Cdp, text: &str) -> anyhow::Result<String> {
    let text_json = serde_json::to_string(text)?;
    let js = format!(
        r#"(function(){{
            const el=document.querySelector('div[contenteditable="true"][aria-label*="프롬프트"]')
                  || document.querySelector('div.ql-editor')
                  || document.querySelector('div[contenteditable="true"]')
                  || document.querySelector('textarea');
            if(!el) return 'no-editor';
            el.focus();
            document.execCommand('selectAll', false, null);
            document.execCommand('delete', false, null);
            document.execCommand('insertText', false, {text_json});
            try {{
                el.dispatchEvent(new InputEvent('input', {{ bubbles:true, cancelable:true, inputType:'insertText', data:{text_json} }}));
                el.dispatchEvent(new Event('change', {{ bubbles:true }}));
            }} catch(e) {{}}
            return 'ok';
        }})()"#
    );
    let v = cdp.eval(&js).await?;
    Ok(v.as_str().unwrap_or("").to_string())
}

/// 컴포저가 비어 있는지.
pub(crate) async fn composer_empty(cdp: &mut Cdp) -> anyhow::Result<bool> {
    let v = cdp
        .eval(
            r#"(function(){
                const el=document.querySelector('div[contenteditable="true"]')||document.querySelector('textarea');
                return el ? (el.innerText||el.value||'').trim().length===0 : true;
            })()"#,
        )
        .await?;
    Ok(v.as_bool().unwrap_or(false))
}

/// 전송 버튼 클릭 (aria-label '메시지 보내기' 우선, 일반 보내기/전송 폴백).
pub(crate) async fn click_send(cdp: &mut Cdp) -> anyhow::Result<bool> {
    let v = cdp
        .eval(
            r#"(function(){
                const btns=[...document.querySelectorAll('button')];
                let b=btns.find(x=>(x.getAttribute('aria-label')||'').trim()==='메시지 보내기');
                if(!b) b=btns.find(x=>/메시지 보내기|보내기|전송|제출|(^|\s)send($|\s)|submit/i.test((x.getAttribute('aria-label')||'')+' '+(x.innerText||'')));
                if(!b || b.disabled) return false;
                b.click(); return true;
            })()"#,
        )
        .await?;
    Ok(v.as_bool().unwrap_or(false))
}

/// `/srt` 스킬 호출 + 작업 목적/규칙 상기 (send_cart_to_spark.py 표준과 동일 취지).
fn srt_prompt() -> String {
    [
        "/srt",
        "",
        "[작업 목적] 첨부된 오디오 파일의 음성을 시간축에 맞춰 정확히 전사한 뒤, 표준 SRT 자막 파일로 변환합니다. 한국어로 번역하되 화자별로 구분합니다.",
        "",
        "[필수 규칙]",
        "1. 입력이 N개면 결과 SRT도 정확히 N개이며, 내용을 생략하거나 요약하지 않습니다.",
        "2. 각 자막은 시작음의 실제 밀리초에 맞춰 배치합니다.",
        "3. 한 자막의 노출 시간은 최대 3.5초이며, 길면 호흡 단위로 분리합니다.",
        "4. 화자 태그는 타임코드 라인에만 표기합니다 (man1, woman1 등).",
        "5. 이메일 등 외부 발송은 하지 않고, Drive 저장과 결과 안내만 합니다.",
    ]
    .join("\n")
}

const JS_IS_TASK_MODE: &str = r#"(function(){
    const segs=[...document.querySelectorAll('gem-segmented-button, .gem-segmented-button')];
    if(segs.length>=2){
        const sel=segs.findIndex(s=>{
            const c=(s.className||'').toLowerCase();
            const a=(s.getAttribute('aria-selected')||'').toLowerCase();
            return a==='true'||c.includes('selected')||c.includes('active');
        });
        if(sel>0) return true;
    }
    const phs=[...document.querySelectorAll('[data-placeholder], [placeholder], [aria-label]')]
        .map(e=>e.getAttribute('data-placeholder')||e.getAttribute('placeholder')||e.getAttribute('aria-label')||'');
    if(phs.some(p=>p.includes('작업을 설명하세요'))) return true;
    const nodes=[...document.querySelectorAll('p, span, div, h1, h2')].slice(0,50);
    if(nodes.some(e=>{
        const t=e.innerText||'';
        return t.includes('작업을 설명하세요')||t.includes('다음 작업을 알려주세요')||
               t.includes('시작할 준비가 됐어요')||t.includes('할 일을 정리해 보죠');
    })) return true;
    const btns=[...document.querySelectorAll('button, [role="button"], [role="tab"]')];
    const wb=btns.find(b=>['작업','태스크'].includes((b.innerText||'').trim()));
    if(wb){
        const c=(wb.className||'').toLowerCase();
        const a=(wb.getAttribute('aria-selected')||wb.getAttribute('aria-pressed')||'').toLowerCase();
        const p=wb.closest('gem-segmented-button, .gem-segmented-button');
        const pc=p?(p.className||'').toLowerCase():'';
        if(a==='true'||c.includes('active')||c.includes('selected')||pc.includes('selected')) return true;
    }
    return false;
})()"#;

/// 「작업/태스크」 버튼 클릭 (선택 안 된 세그먼트 우선 → 라벨 폴백).
const JS_CLICK_TASK: &str = r#"(function(){
    const segs=[...document.querySelectorAll('gem-segmented-button, .gem-segmented-button')];
    const target=segs.find(s=>{
        const c=(s.className||'').toLowerCase();
        return !(c.includes('selected')||(s.getAttribute('aria-selected')||'')==='true');
    });
    let b=target&&(target.querySelector('button')||target);
    if(!b) b=[...document.querySelectorAll('button, [role="button"], [role="tab"]')]
        .find(x=>['태스크','작업'].includes((x.innerText||'').trim()));
    if(b){ b.click(); return true; }
    return false;
})()"#;

async fn is_task_mode(cdp: &mut Cdp) -> anyhow::Result<bool> {
    Ok(cdp.eval(JS_IS_TASK_MODE).await?.as_bool() == Some(true))
}

/// 「태스크」 모드로 진입한다. 이미 진입했으면 즉시 true.
/// 버튼이 아직 렌더되지 않았을 수 있으므로 최대 ~20초 재시도한다.
async fn enter_task_mode(cdp: &mut Cdp) -> anyhow::Result<bool> {
    if is_task_mode(cdp).await.unwrap_or(false) {
        return Ok(true);
    }
    for _ in 0..20 {
        if cdp.eval(JS_CLICK_TASK).await?.as_bool() == Some(true) {
            for _ in 0..15 {
                tokio::time::sleep(Duration::from_millis(800)).await;
                if is_task_mode(cdp).await.unwrap_or(false) {
                    return Ok(true);
                }
            }
            break;
        }
        tokio::time::sleep(Duration::from_millis(800)).await;
    }
    Ok(is_task_mode(cdp).await.unwrap_or(false))
}
