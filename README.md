# 🐱 냥자막 (NyangSub)

Google Gemini 웹 세션 기반 한국어 자막(`.srt`) 제작 스튜디오 · 1:1 페르소나 채팅 · 내장 MCP 서버(`mcpsrt`)를 통합한 Windows 데스크톱 앱입니다. (Tauri v2 + Rust + React/TypeScript)

## 📸 스크린샷

### 작업 큐 (자막 스튜디오)
![냥자막 작업 큐](assets/screenshots/queue.png)

### 페르소나 채팅 (1:1 티키타카 · MCP PC 제어 · 장기 기억)
![냥자막 페르소나 채팅](assets/screenshots/persona.png)

## ✨ 주요 기능

- **자막 제작 및 병합**: 대용량 미디어 VAD 무음 구간 분할, 다중 파트 병합, 타임코드 보정, 화자 태그 유지 및 VAD 커버리지 검수
- **PotPlayer · YouTube 연동**: 재생 중인 미디어 자동 감지, 유튜브 링크 자막 생성 및 한글 자막 오버레이 HTML 생성
- **Google Drive / Gemini 웹 세션 연동**: rclone 웹 UI 계정 관리 및 전용 Chrome(잠수함 모드) 기반 자동 수확
- **페르소나 채팅**:
  - 별도 API 키·과금 없이 전용 Chrome(잠수함)의 Google Gemini 웹 세션을 직접 유지하며 실시간 스트리밍
  - 9종 기본 프리셋 + 커스텀 페르소나 영구 저장 · 대화 중 페르소나 갈아입히기 · 로컬 SQLite 장기 기억/압축
  - 4분할 마우스 리사이즈 · `+` 호버 도구 팔레트 · 작업 중에도 입력 가능한 예약 전송 대기열 · 4종 스킨(뮤즈·크림·이슈미터·어둡게)
- **내장 MCP 서버 (`mcpsrt` — 기본 31종 + 선택적 CUA GUI 브리지)**:
  - 파일·검색·Git·쉘, `web_fetch`, `pc_window_process`, `pc_file_ops`(휴지통 안전 삭제), `media_toolkit`(ffmpeg/ffprobe), `pc_make_report`(HTML/Excel CSV/Markdown), `pc_make_pptx`, `nyangsub_control` 등
  - Streamable HTTP (`/mcp`) 및 레거시 SSE (`/sse`, `/messages`), OAuth 2.1 + PKCE, Cloudflare Quick Tunnel / Tailscale Funnel / HTTPS / 로컬 HTTP 지원

## 🛠️ 개발 및 빌드

### 사전 요구사항
- Node.js 18+
- Rust (1.77+)
- Windows (Tauri v2 WebView2)

### 실행 및 빌드
```bash
npm install
npm run build
npm run tauri -- dev
```

릴리스 빌드:
```bash
npm run release
```
