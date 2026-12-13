// 답장 대기 표시 — ✍️ 쓰는 중 + 통통 튀는 점 세 개.
// 페르소나 채팅과 3D 방 말풍선이 같은 표현을 쓴다.
export function TypingIndicator({
  label,
  accent,
}: {
  label?: string;
  accent?: string;
}) {
  const dotStyle = accent ? { background: accent } : undefined;
  return (
    <span
      className="typing-indicator"
      role="status"
      aria-label={label ?? "답장 쓰는 중"}
    >
      <span className="typing-pen" aria-hidden="true">
        ✍️
      </span>
      <span className="typing-dots" aria-hidden="true">
        <span className="her-typing-dot" style={dotStyle} />
        <span className="her-typing-dot" style={dotStyle} />
        <span className="her-typing-dot" style={dotStyle} />
      </span>
      {label && <span className="her-typing-label">{label}</span>}
    </span>
  );
}
