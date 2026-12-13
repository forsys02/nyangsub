// 3D 방 시스템 메모 오염 방지 공용 필터.
// 과거 빌드에서 ephemeral 처리 전에 DB에 저장된 "[시스템 메모·대화 아님: ...]"
// 사용자 메시지와 그에 대한 응답, 메모로 오염된 세션 제목을 화면에서 숨긴다.
// (새 메모는 백엔드 ephemeral 경로로 DB·세션 Gemini 대화에 남지 않는다.)

export function isSystemMemo(content: string): boolean {
  return content.trimStart().startsWith("[시스템 메모");
}

/** 시스템 메모 사용자 메시지와 바로 뒤의 응답 메시지를 함께 제외한다. */
export function filterSystemMemoMessages<T extends { role: string; content: string }>(
  msgs: T[],
): T[] {
  const out: T[] = [];
  let skipNextAssistant = false;
  for (const m of msgs) {
    if (m.role === "user" && isSystemMemo(m.content)) {
      skipNextAssistant = true;
      continue;
    }
    if (skipNextAssistant && m.role === "assistant") {
      skipNextAssistant = false;
      continue;
    }
    skipNextAssistant = false;
    out.push(m);
  }
  return out;
}

/** 메모로 오염된 세션 제목은 페르소나 이름 기반 기본 제목으로 바꿔 보여준다. */
export function cleanSessionTitle(title: string, personaName: string): string {
  const t = (title ?? "").trim();
  if (!t || isSystemMemo(t)) return personaName ? `${personaName}와의 대화` : "새 대화";
  return t;
}
