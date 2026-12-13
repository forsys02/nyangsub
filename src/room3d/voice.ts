// 릴리 목소리 재생 — 페르소나 채팅의 🎙️ 버튼과 같은 persona_muse_voice 백엔드 사용.
import { invoke } from "@tauri-apps/api/core";
import { claimVoice, museVoiceTimeoutMs, ownsVoice, releaseVoice, splitSpeechChunks } from "../voiceBus";

const VOICE_OWNER = "room3d";

export function cleanTextForSpeech(text: string): string {
  return text
    .replace(/```svg[\s\S]*?```/gi, " ")
    .replace(/<svg[\s\S]*?<\/svg>/gi, " ")
    .replace(/\s*\[장면:[^\]]*\]\s*/g, " ")
    .replace(/```[\s\S]*?```/g, " 코드 블록 ")
    .replace(/`([^`]+)`/g, "$1")
    .replace(/\[([^\]]+)\]\((https?:\/\/[^\s)]+)\)/g, "$1")
    .replace(/https?:\/\/\S+/g, "링크")
    .replace(/\s*\|\|\s*/g, " ")
    // 취소선(~~)만 풀고, 억양을 살리는 물결표(~)·느낌표(!/!!)·말줄임표(...)·물음표(?/?!)는 보존
    .replace(/~~([^~]+)~~/g, "$1")
    .replace(/[*_#>|]/g, "")
    .replace(/\(([가-힣][^()\n]{1,90}(?:며|면서|웃|미소|한숨|속삭|끄덕|바라|고개|눈|손|작게|조용히|살짝|잠시|피식|씩|후후|흐음)[^()\n]{0,20})\)/g, "")
    .replace(/\s+/g, " ")
    .trim();
}

interface MuseVoiceResult {
  status: string;
  data_url: string | null;
  engine: string;
  elapsed_ms: number;
  cached: boolean;
  message: string;
}

interface QueuedSpeech {
  cleaned: string;
  personaName: string;
  key: string;
  subtitle: boolean;
}

/**
 * 재생 큐 방식:
 * - 음성 출력(로딩/재생) 중에 새 채팅 응답이 와도 버리지 않고 큐에 넣어
 *   순서대로 재생한다. (기존에는 새 요청이 진행 중 재생을 끊고 reqId를
 *   올려서, 먼저 온 요청의 완료 콜백과 상태가 꼬여 다음 출력이 씹혔다.)
 * - 같은 문장 중복 호출(메아리)은 현재/큐에 있으면 무시한다.
 * - stop()은 큐를 비우고 현재 재생도 즉시 중단한다.
 */
export class LilyVoice {
  private audio: HTMLAudioElement | null = null;
  private reqId = 0;
  private queue: QueuedSpeech[] = [];
  private processing = false;
  private currentKey = "";
  private interruptPlayback: (() => void) | null = null;
  onStateChange: ((state: "idle" | "loading" | "playing" | "error", message?: string) => void) | null =
    null;
  // 자막 동시 표시: (전체 글자, 지금까지 드러낼 글자 수). shown=null이면 자막 종료(전부 표시).
  onSubtitle: ((text: string, shown: number | null) => void) | null = null;
  private subtitleTimer: number | null = null;

  private clearSubtitle(text?: string) {
    if (this.subtitleTimer !== null) {
      window.clearInterval(this.subtitleTimer);
      this.subtitleTimer = null;
    }
    if (text !== undefined) this.onSubtitle?.(text, null);
  }

  stop() {
    this.reqId++;
    this.queue = [];
    this.currentKey = "";
    releaseVoice(VOICE_OWNER);
    if (this.audio) {
      try {
        this.audio.pause();
        this.audio.src = "";
      } catch {
        // ignore
      }
      this.audio = null;
    }
    // 재생 대기 중인 Promise를 풀어줘야 큐 처리 루프가 멈추지 않는다.
    // (pause + src="" 만으로는 onended/onerror가 보장되지 않아 영원히 매달릴 수 있음)
    this.interruptPlayback?.();
    this.interruptPlayback = null;
    this.clearSubtitle("");
    this.onStateChange?.("idle");
  }

  /** 텍스트를 릴리 목소리로 재생. 재생 중이면 큐에 넣어 순서대로 재생한다. */
  async speak(text: string, personaName: string, subtitle = true): Promise<void> {
    const cleaned = cleanTextForSpeech(text);
    if (!cleaned) return;
    const key = `${personaName}\n${cleaned}`;
    if (this.currentKey === key || this.queue.some((q) => q.key === key)) return;
    // 다른 화면(페르소나 채팅)이 말하는 중이면 먼저 멈추게 한다 (동시 재생 방지)
    claimVoice(VOICE_OWNER);
    // 대기 큐 상한: 합성이 밀리면 오래된 대사는 버리고 최신 대사부터 읽는다.
    // (자율 행동 대사가 쌓여 정작 채팅 응답 음성이 한참 뒤에야 나오거나 씹히던 문제)
    while (this.queue.length >= 2) this.queue.shift();
    this.queue.push({ cleaned, personaName, key, subtitle });
    void this.processQueue();
  }

  private async processQueue(): Promise<void> {
    if (this.processing) return;
    this.processing = true;
    try {
      while (this.queue.length > 0) {
        const item = this.queue.shift()!;
        await this.speakOne(item);
      }
    } finally {
      this.processing = false;
      this.currentKey = "";
      if (this.queue.length === 0) {
        releaseVoice(VOICE_OWNER);
        this.onStateChange?.("idle");
      }
      // 처리 중 stop() 후 새 요청이 들어온 경우를 위해 한 번 더 확인
      if (this.queue.length > 0) void this.processQueue();
    }
  }

  private async speakOne(item: QueuedSpeech): Promise<void> {
    const { cleaned, personaName, key, subtitle } = item;
    // 다른 화면이 음성 소유권을 가져갔으면 백엔드 호출도 하지 않고 버린다.
    if (!ownsVoice(VOICE_OWNER)) return;
    this.currentKey = key;
    const reqId = ++this.reqId;
    this.onStateChange?.("loading");
    // 자막 모드: 음성이 준비되는 동안 글자를 숨겼다가 재생과 동시에 드러낸다.
    if (subtitle) this.onSubtitle?.(cleaned, 0);
    // 긴 대사는 문장 단위 조각으로 나눠 순서대로 요청·재생한다.
    // (통째로 요청하면 생성/폴링 타임아웃에 걸려 오류가 났다.)
    const chunks = splitSpeechChunks(cleaned);
    console.info("[room3d-voice] speak start", {
      chars: cleaned.length,
      chunks: chunks.length,
      personaName,
    });
    const callBackend = (chunkText: string) =>
      Promise.race([
        invoke<MuseVoiceResult>("persona_muse_voice", {
          text: chunkText,
          personaName,
        }),
        new Promise<never>((_, reject) =>
          setTimeout(() => reject(new Error("음성 요청 시간 초과 — 다음 조각으로 넘어갑니다")), museVoiceTimeoutMs(chunkText) + 10_000),
        ),
      ]);
    const fetchChunk = async (chunkText: string): Promise<MuseVoiceResult> => {
      let res = await callBackend(chunkText);
      // 전용 Chrome이 다른 작업(페르소나 전송 등) 중이면 잠시 뒤 재시도.
      for (let attempt = 0; attempt < 4; attempt++) {
        if (res.status === "ok" || !res.message.includes("다른 작업 중")) break;
        await new Promise((r) => setTimeout(r, 5000));
        if (this.reqId !== reqId) break;
        res = await callBackend(chunkText);
      }
      return res;
    };
    let playedAny = false;
    let lastError = "";
    try {
      // 다음 조각은 현재 조각 재생 중에 미리 받아 끊김을 줄인다.
      let nextFetch: Promise<MuseVoiceResult> | null =
        chunks.length > 0 ? fetchChunk(chunks[0].text) : null;
      nextFetch?.catch(() => {});
      for (let i = 0; i < chunks.length; i++) {
        const chunk = chunks[i];
        let res: MuseVoiceResult;
        try {
          res = await nextFetch!;
        } catch (e) {
          lastError = String(e);
          nextFetch = i + 1 < chunks.length ? fetchChunk(chunks[i + 1].text) : null;
        nextFetch?.catch(() => {});
          nextFetch?.catch(() => {});
          if (subtitle) this.onSubtitle?.(cleaned, chunk.end);
          continue;
        }
        nextFetch = i + 1 < chunks.length ? fetchChunk(chunks[i + 1].text) : null;
        if (this.reqId !== reqId) return;
        if (res.status !== "ok" || !res.data_url) {
          // 실패한 조각은 건너뛰고 다음 문장으로 넘어간다.
          lastError = res.message || "릴리 목소리를 받지 못했어요.";
          if (subtitle) this.onSubtitle?.(cleaned, chunk.end);
          continue;
        }
        // 합성되는 동안 다른 화면이 말을 시작했으면 재생하지 않고 양보한다.
        if (!ownsVoice(VOICE_OWNER)) return;
        playedAny = true;
        this.onStateChange?.("playing");
        await new Promise<void>((resolve) => {
          const audio = new Audio(res.data_url!);
          this.audio = audio;
          let done = false;
          const span = Math.max(1, chunk.end - chunk.start);
          const startedAt = performance.now();
          if (subtitle) {
            // 자막은 이 조각 구간 안에서 음성 진행에 맞춰 드러낸다.
            this.subtitleTimer = window.setInterval(() => {
              const dur = audio.duration;
              const ratio =
                Number.isFinite(dur) && dur > 0
                  ? audio.currentTime / dur
                  : (performance.now() - startedAt) / 1000 / Math.max(1, span * 0.18);
              this.onSubtitle?.(
                cleaned,
                Math.min(chunk.end, chunk.start + Math.max(1, Math.ceil(ratio * span))),
              );
            }, 50);
          }
          const finish = () => {
            if (done) return;
            done = true;
            if (this.subtitleTimer !== null) {
              window.clearInterval(this.subtitleTimer);
              this.subtitleTimer = null;
            }
            if (subtitle) this.onSubtitle?.(cleaned, chunk.end);
            if (this.audio === audio) this.audio = null;
            if (this.interruptPlayback === finish) this.interruptPlayback = null;
            resolve();
          };
          this.interruptPlayback = finish;
          audio.onended = finish;
          audio.onerror = finish;
          audio.play().catch(finish);
        });
        if (this.reqId !== reqId) return;
      }
      this.clearSubtitle(cleaned);
      if (!playedAny && chunks.length > 0) {
        this.onStateChange?.("error", lastError || "릴리 목소리를 받지 못했어요.");
      }
    } catch (e) {
      if (this.reqId !== reqId) return;
      this.clearSubtitle(cleaned);
      this.onStateChange?.("error", `릴리 목소리 실패: ${String(e)}`);
    } finally {
      if (this.currentKey === key) this.currentKey = "";
    }
  }
}
