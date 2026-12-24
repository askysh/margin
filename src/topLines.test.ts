import { expect, test } from "bun:test";
import { topLines } from "./topLines";

test("a finished meeting shows two lines, and the question is before what happened", () => {
  expect(topLines({})).toEqual({ shown: [], more: 0 });
  expect(topLines({ audio: true, origin: true })).toEqual({ shown: ["audio", "origin"], more: 0 });
  expect(topLines({ origin: true, audio: true, question: true })).toEqual({ shown: ["question", "audio"], more: 1 });
  expect(topLines({ origin: true, audio: true, question: true, "no-speech": true })).toEqual({ shown: ["no-speech", "question"], more: 2 });
});

test("a recording shows a lost side before the question", () => {
  expect(topLines({ question: true, alert: true, capture: true, rolling: true }, true)).toEqual({ shown: ["alert", "question"], more: 2 });
  expect(topLines({ question: true, rolling: true }, true).shown).toEqual(["question", "rolling"]);
});
