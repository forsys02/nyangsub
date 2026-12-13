//! 최소 Chrome DevTools Protocol 클라이언트 (WebSocket).
//! 외부 자동화 라이브러리 없이 실제 Chrome 과 직접 통신한다.

use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{connect_async, MaybeTlsStream, WebSocketStream};

pub struct Cdp {
    ws: WebSocketStream<MaybeTlsStream<TcpStream>>,
    next_id: i64,
}

impl Cdp {
    pub async fn connect(ws_url: &str) -> anyhow::Result<Self> {
        let (ws, _) = connect_async(ws_url).await?;
        Ok(Self { ws, next_id: 0 })
    }

    pub async fn cmd(&mut self, method: &str, params: Value) -> anyhow::Result<Value> {
        self.cmd_timeout(method, params, Duration::from_secs(60)).await
    }

    pub async fn cmd_timeout(
        &mut self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> anyhow::Result<Value> {
        self.next_id += 1;
        let id = self.next_id;
        let payload = json!({ "id": id, "method": method, "params": params });
        self.ws
            .send(Message::Text(payload.to_string().into()))
            .await?;

        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            let rem = deadline.saturating_duration_since(tokio::time::Instant::now());
            if rem.is_zero() {
                anyhow::bail!("CDP 응답 타임아웃: {method}");
            }
            let frame = tokio::time::timeout(rem, self.ws.next())
                .await
                .map_err(|_| anyhow::anyhow!("CDP 응답 타임아웃: {method}"))?;
            let Some(msg) = frame else {
                anyhow::bail!("CDP 연결 종료");
            };
            match msg? {
                Message::Text(text) => {
                    let v: Value = serde_json::from_str(text.as_str())?;
                    if v.get("id").and_then(|x| x.as_i64()) == Some(id) {
                        if let Some(err) = v.get("error") {
                            anyhow::bail!("CDP 오류 {method}: {err}");
                        }
                        return Ok(v.get("result").cloned().unwrap_or(Value::Null));
                    }
                    // 이벤트는 무시 (M5에서 필요 시 수집)
                }
                Message::Ping(p) => {
                    self.ws.send(Message::Pong(p)).await?;
                }
                Message::Close(_) => anyhow::bail!("CDP 연결 종료"),
                _ => {}
            }
        }
    }

    /// JS 식을 실행하고 값을 그대로 돌려받는다.
    pub async fn eval(&mut self, expression: &str) -> anyhow::Result<Value> {
        self.eval_timeout(expression, Duration::from_secs(60)).await
    }

    /// 지정 타임아웃 내에 JS 식을 실행하고 값을 돌려받는다.
    pub async fn eval_timeout(
        &mut self,
        expression: &str,
        timeout: Duration,
    ) -> anyhow::Result<Value> {
        let r = self
            .cmd_timeout(
                "Runtime.evaluate",
                json!({ "expression": expression, "returnByValue": true, "awaitPromise": true }),
                timeout,
            )
            .await?;
        if let Some(exc) = r.get("exceptionDetails") {
            anyhow::bail!("JS 예외: {exc}");
        }
        Ok(r.get("result").and_then(|x| x.get("value")).cloned().unwrap_or(Value::Null))
    }

    /// JS 식을 실행하고 원격 객체(objectId)를 돌려받는다.
    pub async fn eval_object(&mut self, expression: &str) -> anyhow::Result<Option<String>> {
        let r = self
            .cmd(
                "Runtime.evaluate",
                json!({ "expression": expression, "returnByValue": false }),
            )
            .await?;
        Ok(r.get("result")
            .and_then(|x| x.get("objectId"))
            .and_then(|x| x.as_str())
            .map(str::to_string))
    }

    pub async fn press_enter(&mut self) -> anyhow::Result<()> {
        self.press_key("Enter", "Enter", 13).await
    }

    pub async fn press_escape(&mut self) -> anyhow::Result<()> {
        self.press_key("Escape", "Escape", 27).await
    }

    async fn press_key(&mut self, key: &str, code: &str, vk: i64) -> anyhow::Result<()> {
        for kind in ["keyDown", "keyUp"] {
            self.cmd(
                "Input.dispatchKeyEvent",
                json!({
                    "type": kind,
                    "key": key,
                    "code": code,
                    "windowsVirtualKeyCode": vk,
                    "nativeVirtualKeyCode": vk
                }),
            )
            .await?;
        }
        Ok(())
    }

    pub async fn insert_text(&mut self, text: &str) -> anyhow::Result<()> {
        self.cmd("Input.insertText", json!({ "text": text })).await?;
        Ok(())
    }

    /// 사람처럼 한 글자씩 keyDown → char → keyUp 으로 입력한다.
    /// (자동완성·슬래시 메뉴처럼 key 이벤트에 반응하는 UI 용)
    #[allow(dead_code)]
    pub async fn type_text(&mut self, text: &str) -> anyhow::Result<()> {
        for ch in text.chars() {
            let (key, code, vk): (String, String, i64) = match ch {
                '/' => ("/".into(), "Slash".into(), 191),
                ' ' => (" ".into(), "Space".into(), 32),
                c if c.is_ascii_alphabetic() => (
                    c.to_string(),
                    format!("Key{}", c.to_ascii_uppercase()),
                    c.to_ascii_uppercase() as i64,
                ),
                c if c.is_ascii_digit() => (c.to_string(), format!("Digit{c}"), c as i64),
                c => (c.to_string(), String::new(), c as i64),
            };
            for kind in ["keyDown", "char", "keyUp"] {
                let mut params = json!({
                    "type": kind,
                    "key": key,
                    "code": code,
                    "windowsVirtualKeyCode": vk,
                    "nativeVirtualKeyCode": vk
                });
                if kind == "char" {
                    params["text"] = json!(key);
                }
                self.cmd("Input.dispatchKeyEvent", params).await?;
            }
        }
        Ok(())
    }

    /// 세션(플랫 모드의 서브 타겟)에 명령을 보낸다. sessionId 는 메시지 최상위 필드다.
    pub async fn cmd_in(
        &mut self,
        method: &str,
        params: Value,
        session_id: &str,
    ) -> anyhow::Result<Value> {
        self.cmd_in_timeout(method, params, session_id, Duration::from_secs(60))
            .await
    }

    /// 지정 타임아웃 내에 서브 타겟 세션 명령을 보낸다.
    pub async fn cmd_in_timeout(
        &mut self,
        method: &str,
        params: Value,
        session_id: &str,
        timeout: Duration,
    ) -> anyhow::Result<Value> {
        self.next_id += 1;
        let id = self.next_id;
        let payload = json!({ "id": id, "method": method, "params": params, "sessionId": session_id });
        self.ws
            .send(Message::Text(payload.to_string().into()))
            .await?;
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            let rem = deadline.saturating_duration_since(tokio::time::Instant::now());
            if rem.is_zero() {
                anyhow::bail!("CDP 응답 타임아웃: {method}");
            }
            let frame = tokio::time::timeout(rem, self.ws.next())
                .await
                .map_err(|_| anyhow::anyhow!("CDP 응답 타임아웃: {method}"))?;
            let Some(msg) = frame else {
                anyhow::bail!("CDP 연결 종료");
            };
            match msg? {
                Message::Text(text) => {
                    let v: Value = serde_json::from_str(text.as_str())?;
                    if v.get("id").and_then(|x| x.as_i64()) == Some(id) {
                        if let Some(err) = v.get("error") {
                            anyhow::bail!("CDP 오류 {method}: {err}");
                        }
                        return Ok(v.get("result").cloned().unwrap_or(Value::Null));
                    }
                }
                Message::Ping(p) => {
                    self.ws.send(Message::Pong(p)).await?;
                }
                Message::Close(_) => anyhow::bail!("CDP 연결 종료"),
                _ => {}
            }
        }
    }

    /// 세션(플랫 모드의 서브 타겟)에서 JS 식을 실행하고 값을 돌려받는다.
    pub async fn eval_in(&mut self, expression: &str, session_id: &str) -> anyhow::Result<Value> {
        self.eval_in_timeout(expression, session_id, Duration::from_secs(60))
            .await
    }

    /// 지정 타임아웃 내에 서브 타겟 세션에서 JS 식을 실행하고 값을 돌려받는다.
    pub async fn eval_in_timeout(
        &mut self,
        expression: &str,
        session_id: &str,
        timeout: Duration,
    ) -> anyhow::Result<Value> {
        let r = self
            .cmd_in_timeout(
                "Runtime.evaluate",
                json!({ "expression": expression, "returnByValue": true, "awaitPromise": true }),
                session_id,
                timeout,
            )
            .await?;
        if let Some(exc) = r.get("exceptionDetails") {
            anyhow::bail!("JS 예외: {exc}");
        }
        Ok(r.get("result")
            .and_then(|x| x.get("value"))
            .cloned()
            .unwrap_or(Value::Null))
    }

    /// 세션(서브 타겟)에서 JS 식을 실행하고 objectId 를 돌려받는다.
    pub async fn eval_object_in(
        &mut self,
        expression: &str,
        session_id: &str,
    ) -> anyhow::Result<Option<String>> {
        let r = self
            .cmd_in(
                "Runtime.evaluate",
                json!({ "expression": expression, "returnByValue": false }),
                session_id,
            )
            .await?;
        Ok(r.get("result")
            .and_then(|x| x.get("objectId"))
            .and_then(|x| x.as_str())
            .map(str::to_string))
    }

    pub async fn press_enter_in(&mut self, session_id: &str) -> anyhow::Result<()> {
        self.press_key_in("Enter", "Enter", 13, session_id).await
    }

    pub async fn press_escape_in(&mut self, session_id: &str) -> anyhow::Result<()> {
        self.press_key_in("Escape", "Escape", 27, session_id).await
    }

    async fn press_key_in(
        &mut self,
        key: &str,
        code: &str,
        vk: i64,
        session_id: &str,
    ) -> anyhow::Result<()> {
        for kind in ["keyDown", "keyUp"] {
            self.cmd_in(
                "Input.dispatchKeyEvent",
                json!({
                    "type": kind,
                    "key": key,
                    "code": code,
                    "windowsVirtualKeyCode": vk,
                    "nativeVirtualKeyCode": vk
                }),
                session_id,
            )
            .await?;
        }
        Ok(())
    }

    pub async fn insert_text_in(&mut self, text: &str, session_id: &str) -> anyhow::Result<()> {
        self.cmd_in("Input.insertText", json!({ "text": text }), session_id)
            .await?;
        Ok(())
    }

    /// 세션(서브 타겟)에서 한 글자씩 입력한다 (@멘션·슬래시 자동완성 트리거용).
    pub async fn type_text_in(&mut self, text: &str, session_id: &str) -> anyhow::Result<()> {
        for ch in text.chars() {
            let (key, code, vk): (String, String, i64) = match ch {
                '@' => ("@".into(), "Digit2".into(), 50),
                '/' => ("/".into(), "Slash".into(), 191),
                ' ' => (" ".into(), "Space".into(), 32),
                c if c.is_ascii_alphabetic() => (
                    c.to_string(),
                    format!("Key{}", c.to_ascii_uppercase()),
                    c.to_ascii_uppercase() as i64,
                ),
                c if c.is_ascii_digit() => (c.to_string(), format!("Digit{c}"), c as i64),
                c => (c.to_string(), String::new(), c as i64),
            };
            for kind in ["keyDown", "char", "keyUp"] {
                let mut params = json!({
                    "type": kind,
                    "key": key,
                    "code": code,
                    "windowsVirtualKeyCode": vk,
                    "nativeVirtualKeyCode": vk
                });
                if kind == "char" {
                    params["text"] = json!(key);
                }
                self.cmd_in("Input.dispatchKeyEvent", params, session_id)
                    .await?;
            }
        }
        Ok(())
    }

    /// 응답을 기다리지 않고 명령만 보낸다 (Browser.close 처럼 응답 없이 종료되는 명령용).
    pub async fn notify(&mut self, method: &str, params: Value) -> anyhow::Result<()> {
        self.next_id += 1;
        let payload = json!({ "id": self.next_id, "method": method, "params": params });
        self.ws
            .send(Message::Text(payload.to_string().into()))
            .await?;
        Ok(())
    }
}
