// Syntax highlighting for the inspector. Produces an HTML string rather
// than thousands of components: one innerHTML assignment renders 500 KB of
// JSON in a few milliseconds, where per-token elements would take hundreds.
// Every piece of text passes through `escape`, so file content can never
// become markup.

export function escape(s: string): string {
  return s.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, "&quot;");
}

function span(cls: string, text: string): string {
  return `<span class="${cls}">${escape(text)}</span>`;
}

/** Highlight pretty-printed (or any) JSON text. Tolerates truncated input. */
export function highlightJson(text: string): string {
  let out = "";
  let i = 0;
  const n = text.length;
  while (i < n) {
    const c = text[i];
    if (c === '"') {
      let j = i + 1;
      while (j < n && text[j] !== '"') j += text[j] === "\\" ? 2 : 1;
      j = Math.min(j + 1, n);
      // A string followed by ':' is a key.
      let k = j;
      while (k < n && (text[k] === " " || text[k] === "\t")) k++;
      out += span(text[k] === ":" ? "tk-key" : "tk-str", text.slice(i, j));
      i = j;
    } else if (c === "-" || (c >= "0" && c <= "9")) {
      let j = i + 1;
      while (j < n && /[0-9eE+\-.]/.test(text[j])) j++;
      out += span("tk-num", text.slice(i, j));
      i = j;
    } else if (text.startsWith("true", i) || text.startsWith("false", i)) {
      const len = text[i] === "t" ? 4 : 5;
      out += span("tk-bool", text.slice(i, i + len));
      i += len;
    } else if (text.startsWith("null", i)) {
      out += span("tk-null", "null");
      i += 4;
    } else if ("{}[],:".includes(c)) {
      let j = i + 1;
      while (j < n && "{}[],:".includes(text[j])) j++;
      out += span("tk-punct", text.slice(i, j));
      i = j;
    } else {
      let j = i + 1;
      while (j < n && !"\"{}[],:-0123456789tfn".includes(text[j])) j++;
      out += escape(text.slice(i, j));
      i = j;
    }
  }
  return out;
}

/** Wrap case-(in)sensitive matches of `query` in <mark>, escaping the rest. */
export function markMatches(text: string, query: string, caseSensitive: boolean, regex: boolean): string {
  if (!query) return escape(text);
  let re: RegExp;
  try {
    re = new RegExp(regex ? query : query.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"), caseSensitive ? "g" : "gi");
  } catch {
    return escape(text);
  }
  let out = "";
  let last = 0;
  for (const m of text.matchAll(re)) {
    if (m[0].length === 0) break;
    out += escape(text.slice(last, m.index)) + `<mark>${escape(m[0])}</mark>`;
    last = m.index! + m[0].length;
  }
  return out + escape(text.slice(last));
}
