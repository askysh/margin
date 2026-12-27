// Run with `bun test`.
import { describe, expect, test } from "bun:test";
import { withWord, wordFrom } from "./words";

describe("wordFrom", () => {
  test("takes a word or a name without the marks around it", () => {
    expect(wordFrom(" Okafor, ")).toBe("Okafor");
    expect(wordFrom("“Northwind.”")).toBe("Northwind");
    expect(wordFrom("Daniel  Okafor")).toBe("Daniel Okafor");
    expect(wordFrom("C++")).toBe("C++");
    expect(wordFrom("कुबेरनेटीस।")).toBe("कुबेरनेटीस");
  });

  test("refuses what is no name or word", () => {
    for (const no of ["", "   ", ". ,", "1234", "two\nlines", "one two three four five six", "a".repeat(61)]) {
      expect(wordFrom(no)).toBeNull();
    }
  });
});

describe("withWord", () => {
  const at = (r: { text: string; from: number; to: number }) => r.text.slice(r.from, r.to);

  test("adds the word at the end and selects it", () => {
    const r = withWord(["Priya Raman", "Kubernetes"], "Okafer");
    expect(r.text).toBe("Priya Raman\nKubernetes\nOkafer");
    expect(at(r)).toBe("Okafer");
    expect(withWord([], "Okafer")).toEqual({ text: "Okafer", from: 0, to: 6 });
  });

  test("selects a word that is there already", () => {
    const r = withWord(["Priya Raman", "Kubernetes"], "kubernetes");
    expect(r.text).toBe("Priya Raman\nKubernetes");
    expect(at(r)).toBe("Kubernetes");
  });

  test("with no word, puts the caret on a new line", () => {
    expect(withWord(["Kubernetes"], null)).toEqual({ text: "Kubernetes\n", from: 11, to: 11 });
    expect(withWord([], null)).toEqual({ text: "", from: 0, to: 0 });
  });
});
