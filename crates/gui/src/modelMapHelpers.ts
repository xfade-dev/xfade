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

export function inferUnmatchedTierHint(model: string): ModelTier | null {
  const lower = model.trim().toLowerCase();
  if (lower.includes("opus")) return "flagship";
  if (lower.includes("sonnet")) return "balanced";
  if (lower.includes("haiku")) return "fast";
  return null;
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
