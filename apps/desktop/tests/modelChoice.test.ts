import assert from "node:assert/strict";
import test from "node:test";
import { suggestAutomaticModel } from "../src/modelChoice.ts";
import type { ModelInfo, ProviderStatus } from "../src/types.ts";

function model(id: string, local = false, extra: Partial<ModelInfo> = {}): ModelInfo {
  return {
    reference: { provider: id, model: "fixture" },
    name: id,
    capabilities: { text: true, streaming: true },
    local,
    free: true,
    source: "discovered",
    ...extra,
  } as ModelInfo;
}

function provider(id: string, extra: Partial<ProviderStatus> = {}): ProviderStatus {
  return { id, kind: id, name: id, enabled: true, local: true, reachable: true, modelsCount: 1, ...extra };
}

test("a built-in suggestion is not a discovered model, even if its provider responds", () => {
  assert.equal(suggestAutomaticModel([model("ollama", true, { source: "builtin" })], [provider("ollama")], "offline"), undefined);
});

test("disabled, unknown and unreachable hosts are not suggested", () => {
  for (const candidate of [
    provider("ollama", { enabled: false }),
    provider("ollama", { reachable: null }),
    provider("ollama", { reachable: false }),
    provider("other"),
  ]) {
    assert.equal(suggestAutomaticModel([model("ollama", true)], [candidate], "offline"), undefined);
  }
});

test("an OpenCode service on loopback does not make its remote model local", () => {
  const remote = model("opencode");
  const local = model("ollama", true);
  const known = [provider("opencode", { remoteAuthorized: true }), provider("ollama")];
  assert.equal(suggestAutomaticModel([remote, local], known, "offline"), local);
  assert.equal(suggestAutomaticModel([remote, local], known, "free"), remote);
});

test("a remote paid model still requires authorization", () => {
  const paid = model("compatible", false, { free: false });
  assert.equal(suggestAutomaticModel([paid], [provider("compatible")], "free"), undefined);
  assert.equal(suggestAutomaticModel([paid], [provider("compatible", { remoteAuthorized: true })], "hybrid"), paid);
});
