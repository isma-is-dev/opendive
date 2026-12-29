import type { ExecutionSettings, ModelInfo, ProviderStatus } from "./types";

/** A catalog entry is a suggestion, not proof the user's provider serves it. */
export function suggestAutomaticModel(
  models: readonly ModelInfo[],
  providers: readonly ProviderStatus[],
  profile: ExecutionSettings["profile"],
): ModelInfo | undefined {
  const available = models.filter((model) => {
    const provider = providers.find((entry) => entry.id === model.reference.provider);
    if (!provider?.enabled || provider.reachable !== true || model.source === "builtin") return false;
    if (model.local) return true;
    if (profile === "offline") return false;
    return provider.remoteAuthorized === true || (profile === "free" && model.free === true);
  });
  return available.find((model) => model.free === true && model.reference.provider === "opencode")
    ?? available.find((model) => model.free === true && !model.local)
    ?? available.find((model) => model.local)
    ?? available[0];
}
