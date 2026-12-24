// Run with `bun test`.
import { describe, expect, test } from "bun:test";
import { markdownToHtml } from "./richCopy";

const body = (md: string) => markdownToHtml(md).replace('<meta charset="utf-8">', "");

describe("markdownToHtml", () => {
  test("keeps headings and paragraphs", () => {
    expect(body("# Weekly sync\n\n## Summary\n\nThe beta moves.")).toBe("<h1>Weekly sync</h1><h2>Summary</h2><p>The beta moves.</p>");
  });

  test("keeps the lines of a paragraph apart, as a transcript and typed notes have them", () => {
    expect(body("[Maya Chen 0:04] hello\n[Daniel Okafor 0:09] hi")).toBe("<p>[Maya Chen 0:04] hello<br>[Daniel Okafor 0:09] hi</p>");
  });

  test("makes lists, also lists inside lists", () => {
    expect(body("- one\n- two\n  - inside\n- three")).toBe("<ul><li>one</li><li>two<ul><li>inside</li></ul></li><li>three</li></ul>");
    expect(body("1. first\n2. second\n\ntext")).toBe("<ol><li>first</li><li>second</li></ol><p>text</p>");
  });

  test("shows a checkbox as a box that every program keeps", () => {
    expect(body("- [ ] send the deck\n- [x] book the room")).toBe("<ul><li>☐ send the deck</li><li>☑ book the room</li></ul>");
  });

  test("keeps links to the web and to mail, and only those", () => {
    expect(body("see [the plan](https://example.com/a?x=1&y=2)")).toBe('<p>see <a href="https://example.com/a?x=1&amp;y=2">the plan</a></p>');
    expect(body("[write](mailto:maya@example.com)")).toBe('<p><a href="mailto:maya@example.com">write</a></p>');
    expect(body("[no](javascript:alert(1))")).not.toContain("<a ");
    expect(body("[file](notes.md)")).toBe("<p>file</p>");
  });

  test("keeps bold, italic and code", () => {
    expect(body("**Beta** moves to _Thursday_ with `build_2`")).toBe("<p><strong>Beta</strong> moves to <em>Thursday</em> with <code>build_2</code></p>");
    expect(body("a_b_c and 2 * 3 * 4")).toBe("<p>a_b_c and 2 * 3 * 4</p>");
  });

  test("never lets text become HTML", () => {
    expect(body('<img src=x onerror="a">')).toBe("<p>&lt;img src=x onerror=&quot;a&quot;&gt;</p>");
    expect(body("`<b>`")).toBe("<p><code>&lt;b&gt;</code></p>");
  });

  test("keeps quotes and code blocks", () => {
    expect(body("> one\n> two")).toBe("<blockquote><p>one<br>two</p></blockquote>");
    expect(body("```\n- not a list <x>\n```")).toBe("<pre><code>- not a list &lt;x&gt;</code></pre>");
  });

  test("keeps Hindi text", () => {
    expect(body("- कल भेज देंगे")).toBe("<ul><li>कल भेज देंगे</li></ul>");
  });
});
