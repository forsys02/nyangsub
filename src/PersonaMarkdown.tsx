import React, { useState } from "react";

interface Props {
  content: string;
  role: "user" | "assistant" | string;
  onOpenUrl?: (url: string) => void;
  onCopy?: (text: string, label: string) => void;
}

interface Block {
  kind: "code" | "text";
  lang?: string;
  body: string;
}

function splitCodeBlocks(raw: string): Block[] {
  const out: Block[] = [];
  const re = /```([\w+-]*)\n?([\s\S]*?)```/g;
  let last = 0;
  let m: RegExpExecArray | null;
  while ((m = re.exec(raw)) !== null) {
    if (m.index > last) {
      out.push({ kind: "text", body: raw.slice(last, m.index) });
    }
    out.push({ kind: "code", lang: (m[1] || "").trim(), body: m[2].replace(/\n$/, "") });
    last = m.index + m[0].length;
  }
  if (last < raw.length) {
    const tail = raw.slice(last);
    // [fix] 닫히지 않은 코드 블록: 스트리밍 중에도 코드 블록으로 렌더링
    const openIdx = tail.indexOf("```");
    if (openIdx >= 0) {
      if (openIdx > 0) {
        out.push({ kind: "text", body: tail.slice(0, openIdx) });
      }
      const afterFence = tail.slice(openIdx + 3);
      const nlIdx = afterFence.indexOf("\n");
      const lang = nlIdx >= 0 ? afterFence.slice(0, nlIdx).trim() : afterFence.trim();
      const body = nlIdx >= 0 ? afterFence.slice(nlIdx + 1) : "";
      out.push({ kind: "code", lang, body: body.replace(/\n$/, "") });
    } else {
      out.push({ kind: "text", body: tail });
    }
  }
  return out;
}

function renderInline(
  line: string,
  isAssistant: boolean,
  onOpenUrl?: (url: string) => void
): React.ReactNode[] {
  // 순서: 인라인 코드 > 링크 [t](u) > 맨 URL > 굵게 ** ** > 기울임 * * > 롤플레이 지문 (...)
  const tokenRe =
    /(`[^`\n]+`)|(\[([^\]\n]+)\]\((https?:\/\/[^\s)]+)\))|(https?:\/\/[^\s<>()]+)|(\*\*[^*\n]+\*\*)|(\*[^*\n]+\*)|(\([가-힣][^()\n]{1,100}\))/g;
  const nodes: React.ReactNode[] = [];
  let last = 0;
  let key = 0;
  let m: RegExpExecArray | null;

  while ((m = tokenRe.exec(line)) !== null) {
    if (m.index > last) {
      nodes.push(line.slice(last, m.index));
    }
    if (m[1]) {
      nodes.push(
        <code key={key++} className="pm-inline-code">
          {m[1].slice(1, -1)}
        </code>
      );
    } else if (m[2]) {
      const label = m[3];
      const href = m[4].replace(/[.,;:!?]+$/, "");
      nodes.push(
        <a
          key={key++}
          href={href}
          className="pm-link"
          onClick={(e) => {
            e.preventDefault();
            onOpenUrl?.(href);
          }}
        >
          {label}
        </a>
      );
    } else if (m[5]) {
      // [fix] URL 끝의 마침표·쉼표 등은 링크에서 제외
      const href = m[5].replace(/[.,;:!?]+$/, "");
      const trail = m[5].slice(href.length);
      nodes.push(
        <a
          key={key++}
          href={href}
          className="pm-link"
          onClick={(e) => {
            e.preventDefault();
            onOpenUrl?.(href);
          }}
        >
          {href}
        </a>
      );
      if (trail) nodes.push(trail);
    } else if (m[6]) {
      nodes.push(<strong key={key++}>{m[6].slice(2, -2)}</strong>);
    } else if (m[7]) {
      nodes.push(
        <em key={key++} className={isAssistant ? "pm-action" : undefined}>
          {m[7].slice(1, -1)}
        </em>
      );
    } else if (
      m[8] &&
      isAssistant &&
      !/[0-9:/\\]/.test(m[8]) &&
      /(?:며|면서|웃|미소|한숨|속삭|끄덕|바라|고개|눈|손|작게|조용히|살짝|잠시|피식|씩|후후|흐음|중얼|기지개|고민|생각)/.test(m[8])
    ) {
      // 페르소나 지문/행동 묘사 "(살짝 미소 지으며)" 만 감성 이탤릭으로 구분 (일반 괄호 설명 보호)
      nodes.push(
        <span key={key++} className="pm-stage-dir">
          {m[8]}
        </span>
      );
    } else {
      nodes.push(m[0]);
    }
    last = m.index + m[0].length;
  }

  if (last < line.length) {
    nodes.push(line.slice(last));
  }
  return nodes;
}

function CodeBlock({
  lang,
  body,
  onCopy,
}: {
  lang?: string;
  body: string;
  onCopy?: (text: string, label: string) => void;
}) {
  const [copied, setCopied] = useState(false);
  return (
    <div className="pm-code-block">
      <div className="pm-code-head">
        <span>{lang || "code"}</span>
        <button
          type="button"
          className="pm-code-copy"
          onClick={() => {
            if (onCopy) {
              onCopy(body, "코드");
            } else {
              void navigator.clipboard.writeText(body).catch(() => {});
            }
            setCopied(true);
            window.setTimeout(() => setCopied(false), 1500);
          }}
        >
          {copied ? "✓ 복사됨" : "복사"}
        </button>
      </div>
      <pre className="pm-code-pre">
        <code>{body}</code>
      </pre>
    </div>
  );
}

function isTableSep(line: string): boolean {
  const t = line.trim();
  return /^\|?(\s*:?-{2,}:?\s*\|)+\s*:?-{2,}:?\s*\|?$/.test(t);
}

function splitTableRow(line: string): string[] {
  return line
    .trim()
    .replace(/^\|/, "")
    .replace(/\|$/, "")
    .split("|")
    .map((c) => c.trim());
}

export function PersonaMarkdown({ content, role, onOpenUrl, onCopy }: Props) {
  const isAssistant = role !== "user";
  const blocks = splitCodeBlocks(content);

  return (
    <div className="persona-msg-text pm-root">
      {blocks.map((blk, bi) => {
        if (blk.kind === "code") {
          return <CodeBlock key={bi} lang={blk.lang} body={blk.body} onCopy={onCopy} />;
        }
        const lines = blk.body.split("\n");
        const rendered: React.ReactNode[] = [];
        for (let li = 0; li < lines.length; li++) {
          const line = lines[li];
          const trimmed = line.trim();
          if (!trimmed) {
            rendered.push(<div key={li} className="pm-spacer" />);
            continue;
          }
          // 마크다운 표 (헤더 + 구분선 + 본문 행)
          if (trimmed.includes("|") && li + 1 < lines.length && isTableSep(lines[li + 1])) {
            const headers = splitTableRow(trimmed);
            const rows: string[][] = [];
            li += 2;
            while (li < lines.length && lines[li].trim().includes("|") && !isTableSep(lines[li])) {
              rows.push(splitTableRow(lines[li]));
              li++;
            }
            li -= 1;
            rendered.push(
              <div key={`tbl-${li}`} className="pm-table-wrap">
                <table className="pm-table">
                  <thead>
                    <tr>
                      {headers.map((h, hi) => (
                        <th key={hi}>{renderInline(h, isAssistant, onOpenUrl)}</th>
                      ))}
                    </tr>
                  </thead>
                  <tbody>
                    {rows.map((r, ri) => (
                      <tr key={ri}>
                        {headers.map((_, ci) => (
                          <td key={ci}>{renderInline(r[ci] ?? "", isAssistant, onOpenUrl)}</td>
                        ))}
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            );
            continue;
          }
          if (/^(-{3,}|\*{3,})$/.test(trimmed)) {
            rendered.push(<hr key={li} className="pm-hr" />);
            continue;
          }
          const hMatch = trimmed.match(/^(#{1,3})\s+(.+)$/);
          if (hMatch) {
            rendered.push(
              <div key={li} className={`pm-h pm-h${hMatch[1].length}`}>
                {renderInline(hMatch[2], isAssistant, onOpenUrl)}
              </div>
            );
            continue;
          }
          if (trimmed.startsWith("> ")) {
            rendered.push(
              <div key={li} className="pm-quote">
                {renderInline(trimmed.slice(2), isAssistant, onOpenUrl)}
              </div>
            );
            continue;
          }
          const olMatch = trimmed.match(/^(\d+)\.\s+(.+)$/);
          if (olMatch) {
            rendered.push(
              <div key={li} className="pm-li">
                <span className="pm-ol-num">{olMatch[1]}.</span>
                <span>{renderInline(olMatch[2], isAssistant, onOpenUrl)}</span>
              </div>
            );
            continue;
          }
          const liMatch = trimmed.match(/^[-*•]\s+(.+)$/);
          if (liMatch) {
            rendered.push(
              <div key={li} className="pm-li">
                <span className="pm-bullet">•</span>
                <span>{renderInline(liMatch[1], isAssistant, onOpenUrl)}</span>
              </div>
            );
            continue;
          }
          rendered.push(
            <div key={li} className="pm-line">
              {renderInline(line, isAssistant, onOpenUrl)}
            </div>
          );
        }
        return <React.Fragment key={bi}>{rendered}</React.Fragment>;
      })}
    </div>
  );
}
