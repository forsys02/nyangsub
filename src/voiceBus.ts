// 화면 간 음성 중재 버스 — 한 번에 한 소유자(페르소나 채팅 / 3D 방)만 재생한다.
// 각 화면은 자기 정지 함수를 등록해 두고, 새로 말하기 시작하는 쪽이 claim 하면
// 이전 소유자의 음성은 즉시 멈춘다. (두 화면이 동시에 들리던 문제 방지)
type StopFn = () => void;

const owners = new Map<string, StopFn>();
let currentOwner: string | null = null;

export function registerVoiceOwner(owner: string, stop: StopFn): void {
  owners.set(owner, stop);
}

export function unregisterVoiceOwner(owner: string): void {
  owners.delete(owner);
  if (currentOwner === owner) currentOwner = null;
}

/** owner 가 말을 시작할 때 호출. 다른 소유자가 재생 중이면 먼저 멈춘다. */
export function claimVoice(owner: string): void {
  const prev = currentOwner;
  currentOwner = owner;
  if (prev && prev !== owner) owners.get(prev)?.();
}

/** 재생을 끝내거나 양보할 때 호출. 현재 소유자일 때만 해제된다. */
export function releaseVoice(owner: string): void {
  if (currentOwner === owner) currentOwner = null;
}

/** owner 가 아직 음성 소유권을 갖고 있는지 (느린 합성 중 다른 화면이 가져갔으면 포기). */
export function ownsVoice(owner: string): boolean {
  return currentOwner === owner;
}

/** 음성 요청 타임아웃(프론트): 백엔드 전체(락+탭 준비+생성 중 대기 45초+생성 75초)를 덮는다.
 *  짧게 잡으면 메인 채팅이 바쁠 때 프론트가 먼저 포기해 뒤 턴까지 막힌다. */
export function museVoiceTimeoutMs(_text: string): number {
  return 200_000;
}

export interface SpeechChunk {
  text: string;
  start: number; // 원본 텍스트에서 이 조각이 시작하는 위치 (자막 오프셋)
  end: number;
}

/**
 * 긴 답장을 문장 단위로 나눈다. 한 번에 통째로 음성 요청하면
 * 생성/폴링 타임아웃(백엔드 90초)에 걸려 실패하므로, 조각별로
 * 순서대로 요청·재생한다. 짧은 문장은 합치고(최대 약 140자),
 * 너무 긴 문장은 쉼표/공백에서 끊는다.
 */
export function splitSpeechChunks(text: string, maxLen = 140): SpeechChunk[] {
  const sentences: SpeechChunk[] = [];
  const re = /[^.!?…\n]+(?:[.!?…]+["'”’)]*)?|\n+/g;
  let m: RegExpExecArray | null;
  while ((m = re.exec(text)) !== null) {
    const raw = m[0];
    if (!raw.trim()) continue;
    sentences.push({ text: raw, start: m.index, end: m.index + raw.length });
  }
  if (sentences.length === 0 && text.trim()) {
    sentences.push({ text, start: 0, end: text.length });
  }
  const chunks: SpeechChunk[] = [];
  for (const sent of sentences) {
    // 너무 긴 문장은 쉼표/공백 기준으로 쪼갠다.
    let pieces: SpeechChunk[] = [sent];
    while (pieces.some((p) => p.text.length > maxLen)) {
      const next: SpeechChunk[] = [];
      for (const p of pieces) {
        if (p.text.length <= maxLen) { next.push(p); continue; }
        let cut = -1;
        for (let i = Math.min(maxLen, p.text.length - 1); i > maxLen * 0.4; i--) {
          if (",，、 ".includes(p.text[i])) { cut = i + 1; break; }
        }
        if (cut < 0) cut = maxLen;
        next.push({ text: p.text.slice(0, cut), start: p.start, end: p.start + cut });
        next.push({ text: p.text.slice(cut), start: p.start + cut, end: p.end });
      }
      pieces = next;
    }
    for (const p of pieces) {
      const last = chunks[chunks.length - 1];
      if (last && last.end - last.start + (p.end - p.start) <= maxLen) {
        last.text = text.slice(last.start, p.end);
        last.end = p.end;
      } else {
        chunks.push({ ...p });
      }
    }
  }
  return chunks.filter((c) => c.text.trim().length > 0);
}
