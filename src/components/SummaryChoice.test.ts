// Run with `bun test`.
import { expect, test } from "bun:test";
import { isCloudModel } from "./SummaryChoice";

test("a cloud model of Ollama is known by its name", () => {
  for (const cloud of ["gpt-oss:120b-cloud", "glm-4.6:cloud", "X:CLOUD"]) expect(isCloudModel(cloud)).toBe(true);
  for (const local of ["llama3.2", "llama3.2:latest", "cloudy:7b", ""]) expect(isCloudModel(local)).toBe(false);
});
