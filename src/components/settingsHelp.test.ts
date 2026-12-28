import { expect, test } from "bun:test";
import { Glob } from "bun";
import { readFileSync } from "node:fs";
import ts from "typescript";
import { SPEAKER_MODEL_HELP, commandHelp, downloadSize, wikiHelp } from "./SettingsSections";

test("with folders, Settings says that the wiki and the command do not run", () => {
  for (const text of [wikiHelp(true, true), wikiHelp(false, true), commandHelp(true)]) expect(text).toStartWith("Off now, because you have folders");
  expect(wikiHelp(true, false)).not.toContain("Off now");
  expect(commandHelp(false)).toContain("It does not run while you have folders");
});

test("the speaker model row warns about saved voices and the 15-minute limit", () => {
  expect(SPEAKER_MODEL_HELP).toContain("the voices you saved are not recognized");
  expect(SPEAKER_MODEL_HELP).toContain("limit of 15 minutes");
});

test("the size of an Ollama model shows before its download", () => {
  for (const model of ["llama3.2", "llama3.2:latest"]) expect(downloadSize(model)).toBe("The download has about 2.0 GB.");
  expect(downloadSize("gemma3")).toContain("3.4 GB");
  expect(downloadSize("qwen3")).toContain("5.2 GB");
  for (const unknown of ["llama3.2:1b", "qwen3:4b", "mistral", "constructor"]) expect(downloadSize(unknown)).toBe("");
});

test("no text shows the name of a variable in place of its value", () => {
  const src = `${import.meta.dir}/..`;
  const wrong: string[] = [];
  for (const file of new Glob("**/*.{ts,tsx}").scanSync(src)) {
    const walk = (node: ts.Node) => {
      if ((ts.isStringLiteral(node) || ts.isNoSubstitutionTemplateLiteral(node) || ts.isJsxText(node)) && node.text.includes("${")) wrong.push(`${file}: ${node.text}`);
      ts.forEachChild(node, walk);
    };
    if (!file.endsWith(".test.ts")) walk(ts.createSourceFile(file, readFileSync(`${src}/${file}`, "utf8"), ts.ScriptTarget.Latest));
  }
  expect(wrong).toEqual([]);
});
