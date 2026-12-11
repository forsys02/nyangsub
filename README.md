<div align="center">

# 🐱 냥자막 (NyangSub)

**API 과금 없이, Google Gemini 웹 세션 하나로**  
**한국어 자막 제작 · 팔 달린 페르소나 채팅 · 내장 MCP PC 제어까지 한 번에.**

[![Release](https://img.shields.io/github/v/release/forsys02/nyangsub?style=flat-square&color=ff5722)](https://github.com/forsys02/nyangsub/releases/latest)
[![Platform](https://img.shields.io/badge/Windows-Tauri%20v2%20%2B%20Rust-1f1f1f?style=flat-square)](https://github.com/forsys02/nyangsub/releases/latest)
[![MCP](https://img.shields.io/badge/Built--in%20MCP-31%20Tools%20%2B%20CUA-1f8f52?style=flat-square)](#-팔-달린-채팅--내장-mcp-서버-mcpsrt)

[**⬇️ 최신 Windows 실행파일 다운로드**](https://github.com/forsys02/nyangsub/releases/latest)

</div>

---

## ✨ 왜 냥자막인가요?

| 💸 **API 과금 없는 Gemini 웹 세션** | 🦾 **말만 하는 챗봇이 아닌 "팔 달린 AI"** | 🎬 **드래그 한 번으로 끝나는 자막 스튜디오** |
| :--- | :--- | :--- |
| 별도 API 키 없이 전용 Chrome(잠수함 모드)의 Google Gemini 웹 세션을 그대로 이어 실시간 스트리밍합니다. | 내장 MCP 서버(`mcpsrt`)로 파일 정리·웹 읽기·창/프로세스 제어·ffmpeg 편집·보고서 생성·자막 큐 제어까지 대화 중 직접 처리합니다. | 영상·폴더·유튜브 링크를 던져두면 무음 구간 분할(VAD) → 추출 → 전송 → 병합 → 싱크 커버리지 검수까지 자동으로 굴러갑니다. |

---

## 📸 한눈에 보기

### 🎬 작업 큐 — 끌어다 놓기만 하면 자막 완성
> 대용량 영상 자동 파트 분할 · 화자 태그 보존 병합 · 팟플레이어 실시간 추적 · 유튜브 한글 자막 오버레이 HTML 생성

![냥자막 작업 큐](assets/screenshots/queue.png)

### 💬 페르소나 채팅 — 화면을 보고, 기억하고, PC를 직접 만지는 파트너
> 4분할 마우스 리사이즈 · `+` 호버 도구 팔레트 · 작업 중에도 끊기지 않는 예약 전송 큐 · 장기 기억/압축 · 4종 스킨(뮤즈·크림·이슈미터·어둡게)

![냥자막 페르소나 채팅](assets/screenshots/persona.png)

---

## 🦾 팔 달린 채팅 — 내장 MCP 서버 (`mcpsrt`)

냥자막은 앱 안에 **Streamable HTTP(`/mcp`) · SSE(`/sse`) MCP 서버**를 내장하고 있어, 페르소나 채팅은 물론 외부 AI 클라이언트에서도 내 PC를 안전하게 제어할 수 있습니다.

- **기본 도구 31종**: 파일/검색/Git/쉘 · 공개 웹 본문 읽기(`web_fetch`) · 창/프로세스 제어(`pc_window_process`) · 휴지통 안전 파일 정리(`pc_file_ops`) · 내장 ffmpeg 미디어 추출/자르기/GIF(`media_toolkit`) · 0의존 HTML/Excel CSV 보고서(`pc_make_report`) · PPTX 생성 · 자막 큐/수신/VAD 검수(`nyangsub_control`)
- **선택적 CUA GUI 브리지**: `cua-driver` 연동 시 백그라운드 GUI 클릭·입력까지 확장 가능 (ON/OFF 원클릭)
- **원격 연결**: 로컬 HTTP · 고정 HTTPS · Cloudflare Quick Tunnel · Tailscale Funnel · OAuth 2.1 + PKCE 지원

---

## ⚡ 30초 시작하기

1. [**Releases**](https://github.com/forsys02/nyangsub/releases/latest)에서 `nyangsub.exe`를 내려받아 실행합니다.
2. 좌측 하단 **Chrome 엔진 → 로그인 열기**에서 Google 계정에 한 번만 로그인합니다. *(로그인 후엔 잠수함 모드로 조용히 동작)*
3. 자막을 만들려면 **작업 큐**에 영상을 끌어다 놓고, PC 파트너와 대화하려면 **페르소나 채팅(`9`)**을 여세요.

---

<details>
<summary>🛠️ 직접 빌드하기 (개발자용)</summary>

**사전 요구사항**: Windows · Node.js 18+ · Rust 1.77+ · WebView2

```bash
npm install
npm run build
npm run tauri -- dev
```

릴리스 빌드:
```bash
npm run release
```

</details>
