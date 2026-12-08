import { describe, expect, it } from "vitest";
import { escape, highlightJson, markMatches } from "./highlight";

describe("highlightJson", () => {
  it("classifies keys, strings, numbers and literals", () => {
    const html = highlightJson('{"a": "x", "n": -1.5e3, "t": true, "z": null}');
    expect(html).toContain('<span class="tk-key">&quot;a&quot;</span>');
    expect(html).toContain('<span class="tk-str">&quot;x&quot;</span>');
    expect(html).toContain('<span class="tk-num">-1.5e3</span>');
    expect(html).toContain('<span class="tk-bool">true</span>');
    expect(html).toContain('<span class="tk-null">null</span>');
  });

  it("never lets file content become markup", () => {
    const html = highlightJson('{"<img src=x onerror=alert(1)>": "</span><script>"}');
    expect(html).not.toContain("<img");
    expect(html).not.toContain("<script>");
    expect(html).toContain("&lt;img");
  });

  it("handles escaped quotes and truncated input", () => {
    expect(highlightJson('"a\\"b": 1')).toContain('<span class="tk-key">&quot;a\\&quot;b&quot;</span>');
    expect(() => highlightJson('{"unterminated')).not.toThrow();
  });
});

describe("markMatches", () => {
  it("marks every match and escapes around them", () => {
    expect(markMatches("Ada <ada>", "ada", false, false)).toBe("<mark>Ada</mark> &lt;<mark>ada</mark>&gt;");
    expect(markMatches("Ada ada", "ada", true, false)).toBe("Ada <mark>ada</mark>");
    expect(markMatches("a.b", ".", false, false)).toBe("a<mark>.</mark>b");
    expect(markMatches("x", "(", false, true)).toBe(escape("x"));
  });
});
