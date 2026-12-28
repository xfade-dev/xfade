import type { ModelCandidateDto, ModelTier, RoutePlan } from "./types";

function matchRank(candidate: string, query: string): number | null {
  const c = candidate.toLowerCase();
  const q = query.toLowerCase();
  if (c.startsWith(q)) return 0;
  if (c.includes(q)) return 1;
  let idx = 0;
  for (let i = 0; i < c.length && idx < q.length; i++) {
    if (c[i] === q[idx]) idx++;
  }
  return idx === q.length ? 2 : null;
}

export function filterModelCandidates(
  candidates: ModelCandidateDto[],
  query: string
): ModelCandidateDto[] {
  const q = query.trim();
  if (!q) return candidates;
  const ranked: { rank: number; order: number; item: ModelCandidateDto }[] = [];
  for (let i = 0; i < candidates.length; i++) {
    const item = candidates[i];
    const rank = matchRank(item.id, q);
    if (rank !== null) {
      ranked.push({ rank, order: i, item });
    }
  }
  ranked.sort((a, b) => a.rank - b.rank || a.order - b.order);
  return ranked.map((r) => r.item);
}

export function defaultExplainQuery(tool: string): string {
  const norm = tool.trim().toLowerCase();
  if (norm === "codex") return "gpt-5.2-codex";
  return "claude-sonnet-5-5[1m]";
}

function inferClaudeTier(s: string): ModelTier | null {
  if (s.includes("opus")) return "flagship";
  if (s.includes("sonnet")) return "balanced";
  if (s.includes("haiku")) return "fast";
  return null;
}

function inferOpenAiTier(s: string): ModelTier | null {
  const isOpenAi =
    s.startsWith("gpt") ||
    s.startsWith("o1") ||
    s.startsWith("o3") ||
    s.startsWith("o4") ||
    s.includes("codex") ||
    s.includes("chatgpt");
  if (!isOpenAi) return null;
  if (s.includes("-nano") || s.endsWith("nano")) return "aux";
  if (s.includes("-mini") || s.endsWith("mini")) return "fast";
  if (
    s.startsWith("o1") ||
    s.startsWith("o3") ||
    s.startsWith("o4") ||
    s.includes("-pro") ||
    s.includes("-max") ||
    s.includes("-heavy") ||
    s.includes("astra")
  ) {
    return "flagship";
  }
  if (s.includes("luna")) return "fast";
  if (
    s.startsWith("gpt") ||
    s.includes("codex") ||
    s.includes("sol") ||
    s.includes("terra")
  ) {
    return "balanced";
  }
  return null;
}

function inferGeminiTier(s: string): ModelTier | null {
  if (!s.includes("gemini")) return null;
  if (s.includes("flash-lite") || s.includes("carbon")) return "aux";
  if (s.includes("flash")) return "fast";
  if (s.includes("pro") || s.includes("neon") || s.includes("ultra")) return "flagship";
  if (s.includes("hydrogen")) return "balanced";
  return null;
}

function inferDeepSeekTier(s: string): ModelTier | null {
  if (!s.includes("deepseek")) return null;
  if (s.includes("reasoner") || s.includes("-r1") || s.includes("v4-pro")) return "flagship";
  if (s.includes("flash")) return "fast";
  if (s.includes("chat") || s.includes("v3") || s.includes("v4")) return "balanced";
  return null;
}

function inferQwenTier(s: string): ModelTier | null {
  if (!s.includes("qwen")) return null;
  if (s.includes("max")) return "flagship";
  if (s.includes("flash") || s.includes("turbo") || s.includes("mini")) return "fast";
  if (s.includes("plus") || s.includes("coder")) return "balanced";
  return null;
}

function inferGlmTier(s: string): ModelTier | null {
  if (!s.includes("glm")) return null;
  if (s.includes("flash-lite")) return "aux";
  if (s.includes("flash") || s.includes("-air")) return "fast";
  if (s.includes("max") || s.includes("ultra")) return "flagship";
  if (s.includes("plus") || s.includes("glm-5") || s.includes("glm-4")) return "balanced";
  return null;
}

function stripVendorPrefix(s: string): string {
  const slash = s.lastIndexOf("/");
  return slash >= 0 ? s.slice(slash + 1) : s;
}

export function inferUnmatchedTierHint(model: string, tool?: string): ModelTier | null {
  const bare = stripVendorPrefix(model.trim().toLowerCase());
  if (!bare) return null;
  const normTool = tool?.trim().toLowerCase() ?? "";
  if (normTool === "claude" || normTool === "claude-code") {
    return inferClaudeTier(bare);
  }
  if (normTool === "codex") {
    return inferOpenAiTier(bare);
  }
  if (normTool === "agy") {
    return (
      inferGeminiTier(bare) ??
      inferClaudeTier(bare) ??
      inferOpenAiTier(bare) ??
      inferDeepSeekTier(bare) ??
      inferQwenTier(bare) ??
      inferGlmTier(bare)
    );
  }
  return (
    inferClaudeTier(bare) ??
    inferOpenAiTier(bare) ??
    inferQwenTier(bare) ??
    inferDeepSeekTier(bare) ??
    inferGeminiTier(bare) ??
    inferGlmTier(bare)
  );
}

export function formatCandidateMeta(candidate: ModelCandidateDto): string {
  const sourceLabel =
    candidate.source === "catalog"
      ? "catalog"
      : candidate.source === "history"
        ? "2xx history"
        : "configured";
  if (candidate.context_window && candidate.context_window >= 1000) {
    return `${Math.floor(candidate.context_window / 1000)}k ctx · ${sourceLabel}`;
  }
  if (candidate.context_window) {
    return `${candidate.context_window} ctx · ${sourceLabel}`;
  }
  return sourceLabel;
}

export function buildUnmatchedFixPlan(input: {
  tool: string;
  clientModel: string;
  providerId: string;
  upstreamModel: string;
  asOverride: boolean;
  tier: ModelTier | null;
}): RoutePlan {
  const upstream = input.upstreamModel.trim();
  const useTier = !input.asOverride && input.tier !== null;
  return {
    plan_version: 1,
    tool: input.tool,
    scope: { kind: "partial_upsert" },
    origin: { kind: "manual" },
    cell_ops: useTier
      ? [
          {
            op: "upsert",
            tier: input.tier as ModelTier,
            provider_id: input.providerId,
            upstream_model: upstream,
            priority: null,
            weight: null,
          },
        ]
      : [],
    override_ops: useTier
      ? []
      : [
          {
            op: "upsert",
            client_model: input.clientModel,
            provider_id: input.providerId,
            upstream_model: upstream,
            priority: null,
          },
        ],
    rationale: [
      {
        target: input.clientModel,
        reason: "unmatched quick-fix",
        confidence: 1.0,
      },
    ],
  };
}
