// Run with `bun test`.
import { expect, test } from "bun:test";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { RemovedList } from "./RemovedLines";

const html = (lines: string[], open: boolean) => renderToStaticMarkup(createElement(RemovedList, { lines, open, busy: false, onToggle: () => {}, onPutBack: () => {} }));

test("removed lines show after a click, each with its own way back", () => {
  const lines = ["[A 0:05] Thanks for watching!", "[A 0:09] (music)"];
  expect(html(lines, false)).toContain("took 2 lines out");
  expect(html(lines, false)).not.toContain("Thanks for watching");
  expect(html(lines, true).match(/>Put back</g)).toHaveLength(2);
  expect(html(lines, true)).toContain("Put all back");
  expect(html(lines.slice(1), true)).not.toContain("Put all back");
});
