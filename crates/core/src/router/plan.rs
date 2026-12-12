use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

use crate::error::{CoreError, Result};
use crate::model_alias::{normalize_model, RouteSource, Tier};
use crate::model_map_templates::{find_template, resolve_template_with_provider};
use crate::models::Provider;
use crate::proxy::pricing::find_model_price;
use crate::router::resolver::{DbRouteResolver, RedundantOverride, RouteResolver};
use crate::store::db::{Database, TierRouteRow, UnmatchedModelSummary};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ApplyScope {
    PartialUpsert,
    ScopedReplace {
        tiers: Vec<Tier>,
        providers: Vec<String>,
    },
    ReplaceAllTool,
}

impl ApplyScope {
    /// Derive an [`ApplyScope`] uniformly from `--replace` / `--replace-all` flags
    /// and the target provider / preset tiers.
    pub fn from_flags(
        replace: bool,
        replace_all: bool,
        provider: &str,
        preset_tiers: &[Tier],
    ) -> Result<Self> {
        if replace && replace_all {
            return Err(CoreError::ConfigParse {
                path: "scope".into(),
                msg: "--replace and --replace-all are mutually exclusive".into(),
            });
        }
        if replace_all {
            Ok(Self::ReplaceAllTool)
        } else if replace {
            let providers = if provider.trim().is_empty() || provider == "*" {
                Vec::new()
            } else {
                vec![provider.to_string()]
            };
            Ok(Self::ScopedReplace {
                tiers: preset_tiers.to_vec(),
                providers,
            })
        } else {
            Ok(Self::PartialUpsert)
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PlanOrigin {
    Preset {
        preset_id: String,
    },
    Manual,
    Undo,
    AutoRule {
        strategy: String,
    },
    AiAssisted {
        model: String,
        prompt: Option<String>,
    },
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SuggestStrategy {
    QualityFirst,
    CostFirst,
    LocalFastCloudFlagship,
}

impl SuggestStrategy {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::QualityFirst => "quality_first",
            Self::CostFirst => "cost_first",
            Self::LocalFastCloudFlagship => "local_fast_cloud_flagship",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "quality_first" | "quality-first" | "quality" => Some(Self::QualityFirst),
            "cost_first" | "cost-first" | "cost" => Some(Self::CostFirst),
            "local_fast_cloud_flagship" | "local-fast-cloud-flagship" | "hybrid" => {
                Some(Self::LocalFastCloudFlagship)
            }
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum RouteCellOp {
    Upsert {
        tier: Tier,
        provider_id: String,
        upstream_model: String,
        priority: Option<i32>,
        weight: Option<u32>,
    },
    Remove {
        tier: Tier,
        provider_id: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum OverrideOp {
    Upsert {
        client_model: String,
        provider_id: String,
        upstream_model: String,
        priority: Option<i32>,
    },
    Remove {
        client_model: String,
        provider_id: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PlanRationale {
    pub target: String,
    pub reason: String,
    pub confidence: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RoutePlan {
    pub plan_version: u32,
    pub tool: String,
    pub scope: ApplyScope,
    pub origin: PlanOrigin,
    pub cell_ops: Vec<RouteCellOp>,
    pub override_ops: Vec<OverrideOp>,
    pub rationale: Vec<PlanRationale>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApplyOptions {
    pub force_overwrite_manual: bool,
    pub dry_run_days: u32,
}

impl Default for ApplyOptions {
    fn default() -> Self {
        Self {
            force_overwrite_manual: false,
            dry_run_days: 7,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum CellDiffAction {
    Add {
        after: String,
        priority: Option<i32>,
    },
    Update {
        before: String,
        after: String,
        before_priority: Option<i32>,
        after_priority: Option<i32>,
    },
    Remove {
        before: String,
    },
    KeptManual {
        current: String,
        skipped_proposed: String,
    },
    Unchanged {
        current: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CellDiffEntry {
    pub tier: Tier,
    pub provider_id: String,
    pub action: CellDiffAction,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum IssueSeverity {
    Error,
    Warning,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ValidationIssue {
    pub severity: IssueSeverity,
    pub code: String,
    pub target: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ImpactReport {
    pub window_days: u32,
    pub replayed_requests: u64,
    pub unmatched_before: u64,
    pub unmatched_after: u64,
    pub estimated_cost_usd_before: f64,
    pub estimated_cost_usd_after: f64,
    pub high_risk_changes: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PlanPreview {
    pub tool: String,
    pub cell_diffs: Vec<CellDiffEntry>,
    pub override_diffs_count: usize,
    pub issues: Vec<ValidationIssue>,
    pub impact: Option<ImpactReport>,
    pub can_commit: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CommitReceipt {
    pub undo_snapshot_id: String,
    pub applied_cells: usize,
    pub skipped_manual_cells: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MatrixCellView {
    pub tier: Tier,
    pub provider_id: String,
    pub upstream_model: String,
    pub priority: Option<i32>,
    pub source: RouteSource,
    pub in_catalog: bool,
    #[serde(default)]
    pub circuit_open: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RoutingMatrixView {
    pub tool: String,
    pub provider_order: Vec<String>,
    pub cells: Vec<MatrixCellView>,
    pub override_count: usize,
    pub redundant_overrides: Vec<RedundantOverride>,
    pub recent_unmatched: Vec<UnmatchedModelSummary>,
    pub catalog_fetched_at: Option<i64>,
    pub latest_undo_snapshot_id: Option<String>,
}

fn is_local_provider(p: &Provider) -> bool {
    let url = p.base_url.as_deref().unwrap_or("").to_ascii_lowercase();
    url.contains("127.0.0.1") || url.contains("localhost") || url.contains(":11434")
}

/// Merge tier routes the same way live resolution does: `*` → alias tool → tool (later wins).
fn merged_tier_routes(db: &Database, tool: &str) -> Result<Vec<TierRouteRow>> {
    let mut merged_rows: BTreeMap<(Tier, String), TierRouteRow> = BTreeMap::new();
    if tool != "*" {
        for r in db.list_tier_routes(Some("*"))? {
            merged_rows.insert((r.tier, r.provider_id.clone()), r);
        }
        if let Some(alt) = crate::router::resolver::alternate_tool_alias(tool) {
            for r in db.list_tier_routes(Some(alt))? {
                merged_rows.insert((r.tier, r.provider_id.clone()), r);
            }
        }
    }
    for r in db.list_tier_routes(Some(tool))? {
        merged_rows.insert((r.tier, r.provider_id.clone()), r);
    }
    let mut rows: Vec<TierRouteRow> = merged_rows.into_values().collect();
    rows.sort_by(|a, b| {
        a.tier
            .cmp(&b.tier)
            .then_with(|| {
                a.priority
                    .unwrap_or(i32::MAX)
                    .cmp(&b.priority.unwrap_or(i32::MAX))
            })
            .then_with(|| a.provider_id.cmp(&b.provider_id))
    });
    Ok(rows)
}

fn merged_model_override_keys(db: &Database, tool: &str) -> Result<HashSet<(String, String)>> {
    let mut override_keys: HashSet<(String, String)> = HashSet::new();
    if tool != "*" {
        for ov in db.list_model_overrides(Some("*"))? {
            override_keys.insert((ov.client_model, ov.provider_id));
        }
        if let Some(alt) = crate::router::resolver::alternate_tool_alias(tool) {
            for ov in db.list_model_overrides(Some(alt))? {
                override_keys.insert((ov.client_model, ov.provider_id));
            }
        }
    }
    for ov in db.list_model_overrides(Some(tool))? {
        override_keys.insert((ov.client_model, ov.provider_id));
    }
    Ok(override_keys)
}

fn latest_undo_snapshot_id(db: &Database, tool: &str) -> Result<Option<String>> {
    let mut snaps = db.list_route_snapshots(Some(tool), Some("undo"))?;
    if let Some(alt) = crate::router::resolver::alternate_tool_alias(tool) {
        snaps.extend(db.list_route_snapshots(Some(alt), Some("undo"))?);
    }
    snaps.sort_by(|a, b| {
        b.created_at
            .cmp(&a.created_at)
            .then_with(|| b.id.cmp(&a.id))
    });
    Ok(snaps.first().map(|s| s.id.clone()))
}

pub fn build_routing_matrix_view(
    db: &Arc<Database>,
    tool: &str,
    provider_order: Vec<String>,
    open_circuits: Option<&HashSet<String>>,
) -> Result<RoutingMatrixView> {
    let catalog_set: HashSet<(String, String)> = db
        .list_provider_catalog(None)?
        .into_iter()
        .map(|r| (r.provider_id, r.model_id))
        .collect();

    let rows = merged_tier_routes(db, tool)?;
    let cells = rows
        .into_iter()
        .map(|r| MatrixCellView {
            tier: r.tier,
            in_catalog: catalog_set.contains(&(r.provider_id.clone(), r.upstream_model.clone())),
            circuit_open: open_circuits.map(|s| s.contains(&r.provider_id)),
            provider_id: r.provider_id,
            upstream_model: r.upstream_model,
            priority: r.priority,
            source: r.source,
        })
        .collect();

    let override_count = merged_model_override_keys(db, tool)?.len();
    let resolver = DbRouteResolver::new_with_runtime(
        db.clone(),
        provider_order.clone(),
        open_circuits.cloned(),
    );
    let redundant_overrides = resolver.detect_redundant_overrides(tool)?;
    let recent_unmatched = db.list_recent_unmatched_models(7)?;
    let catalog_fetched_at = db.latest_catalog_fetched_at()?;
    let latest_undo_snapshot_id = latest_undo_snapshot_id(db, tool)?;

    Ok(RoutingMatrixView {
        tool: tool.to_string(),
        provider_order,
        cells,
        override_count,
        redundant_overrides,
        recent_unmatched,
        catalog_fetched_at,
        latest_undo_snapshot_id,
    })
}

pub fn build_preset_plan(
    db: &Database,
    providers: &[Provider],
    preset_id: &str,
    tool: &str,
    replace: bool,
    replace_all: bool,
    target_provider: Option<&str>,
) -> Result<RoutePlan> {
    let tpl = find_template(preset_id).ok_or_else(|| CoreError::ConfigParse {
        path: "preset".into(),
        msg: format!("unknown preset '{preset_id}'"),
    })?;
    let mut preset_tiers = Vec::new();
    for r in &tpl.rules {
        let t = r.tier;
        if !preset_tiers.contains(&t) {
            preset_tiers.push(t);
        }
    }
    let scope = ApplyScope::from_flags(
        replace,
        replace_all,
        target_provider.unwrap_or("*"),
        &preset_tiers,
    )?;

    let target_providers: Vec<&Provider> = match target_provider {
        Some(pid) if pid != "*" => providers.iter().filter(|p| p.id == pid).collect(),
        _ => providers.iter().collect(),
    };

    let mut cell_ops = Vec::new();
    let mut override_ops = Vec::new();
    let mut rationale = Vec::new();
    let mut seen: HashSet<(Tier, String)> = HashSet::new();

    let mut push_rules =
        |pid: &str, resolved: Vec<crate::model_map_templates::ResolvedTemplateRule>| {
            for r in resolved {
                if r.upstream_model.trim().is_empty() {
                    continue;
                }
                let tier = r.tier;
                if seen.insert((tier, pid.to_string())) {
                    rationale.push(PlanRationale {
                        target: format!("{}/{}", tier.as_str(), pid),
                        reason: format!("preset '{}' ({:?})", tpl.id, r.match_source),
                        confidence: 0.9,
                    });
                    cell_ops.push(RouteCellOp::Upsert {
                        tier,
                        provider_id: pid.to_string(),
                        upstream_model: r.upstream_model,
                        priority: None,
                        weight: None,
                    });
                } else {
                    rationale.push(PlanRationale {
                        target: format!("{}/{}", r.client_alias, pid),
                        reason: format!(
                            "preset '{}' extra same-tier alias ({:?})",
                            tpl.id, r.match_source
                        ),
                        confidence: 0.9,
                    });
                    override_ops.push(OverrideOp::Upsert {
                        client_model: r.client_alias,
                        provider_id: pid.to_string(),
                        upstream_model: r.upstream_model,
                        priority: None,
                    });
                }
            }
        };

    if target_providers.is_empty() && target_provider.is_some_and(|p| p != "*") {
        let pid = target_provider.unwrap();
        let resolved = resolve_template_with_provider(&tpl, None, pid, &[]);
        push_rules(pid, resolved);
    } else {
        for p in target_providers {
            let catalog_models: Vec<String> = db
                .list_provider_catalog(Some(&p.id))?
                .into_iter()
                .map(|r| r.model_id)
                .collect();
            let resolved = resolve_template_with_provider(&tpl, Some(p), &p.id, &catalog_models);
            push_rules(&p.id, resolved);
        }
    }

    Ok(RoutePlan {
        plan_version: 1,
        tool: tool.to_string(),
        scope,
        origin: PlanOrigin::Preset { preset_id: tpl.id },
        cell_ops,
        override_ops,
        rationale,
    })
}

struct TemplatePlanBody {
    cell_ops: Vec<RouteCellOp>,
    override_ops: Vec<OverrideOp>,
    rationale: Vec<PlanRationale>,
}

fn finalize_template_plan(
    canon_tool: &str,
    template_id: Option<&str>,
    manual_origin: bool,
    replace: bool,
    selected_provider: &str,
    preset_tiers: &[Tier],
    body: TemplatePlanBody,
) -> Option<RoutePlan> {
    let TemplatePlanBody {
        cell_ops,
        override_ops,
        rationale,
    } = body;
    if cell_ops.is_empty() && override_ops.is_empty() {
        return None;
    }
    let scope = if replace && !preset_tiers.is_empty() {
        ApplyScope::from_flags(true, false, selected_provider, preset_tiers)
            .unwrap_or(ApplyScope::PartialUpsert)
    } else {
        ApplyScope::PartialUpsert
    };
    let origin = match template_id.map(str::trim).filter(|s| !s.is_empty()) {
        Some(id) if !manual_origin => PlanOrigin::Preset {
            preset_id: id.to_string(),
        },
        _ => PlanOrigin::Manual,
    };
    Some(RoutePlan {
        plan_version: 1,
        tool: canon_tool.to_string(),
        scope,
        origin,
        cell_ops,
        override_ops,
        rationale,
    })
}

/// Convert resolved template rules (from TUI's preview or `resolve_template_*`)
/// into a v2 [`RoutePlan`]. First rule per `(tier, provider_id)` becomes a
/// `tier_routes` cell; additional aliases in the same `(tier, provider_id)`
/// become `model_overrides`.
pub fn build_plan_from_template_rules(
    tool: &str,
    template_id: &str,
    rules: &[crate::model_map_templates::ResolvedTemplateRule],
    preset_tiers_fallback: &[Tier],
    replace: bool,
    selected_provider: &str,
    manual_origin: bool,
) -> Option<RoutePlan> {
    let canon_tool = crate::models::ToolKind::canonical_str(tool);
    let mut preset_tiers: Vec<Tier> = Vec::new();
    let mut cell_ops = Vec::new();
    let mut override_ops = Vec::new();
    let mut rationale = Vec::new();
    let mut seen: HashSet<(Tier, String)> = HashSet::new();

    for r in rules {
        if r.upstream_model.trim().is_empty() || r.provider_id.trim().is_empty() {
            continue;
        }
        if !preset_tiers.contains(&r.tier) {
            preset_tiers.push(r.tier);
        }
        if seen.insert((r.tier, r.provider_id.clone())) {
            rationale.push(PlanRationale {
                target: format!("{}/{}", r.tier.as_str(), r.provider_id),
                reason: format!("template '{template_id}' ({:?})", r.match_source),
                confidence: 0.9,
            });
            cell_ops.push(RouteCellOp::Upsert {
                tier: r.tier,
                provider_id: r.provider_id.clone(),
                upstream_model: r.upstream_model.clone(),
                priority: None,
                weight: None,
            });
        } else {
            rationale.push(PlanRationale {
                target: format!("{}/{}", r.client_alias, r.provider_id),
                reason: format!("template '{template_id}' same-tier alias"),
                confidence: 0.9,
            });
            override_ops.push(OverrideOp::Upsert {
                client_model: r.client_alias.clone(),
                provider_id: r.provider_id.clone(),
                upstream_model: r.upstream_model.clone(),
                priority: None,
            });
        }
    }

    if preset_tiers.is_empty() {
        for &t in preset_tiers_fallback {
            if !preset_tiers.contains(&t) {
                preset_tiers.push(t);
            }
        }
    }
    finalize_template_plan(
        canon_tool,
        Some(template_id),
        manual_origin,
        replace,
        selected_provider,
        &preset_tiers,
        TemplatePlanBody {
            cell_ops,
            override_ops,
            rationale,
        },
    )
}

/// Convert raw `(alias, provider_id, upstream_model)` template entries (e.g. from
/// GUI `apply_model_map_template`) into a v2 [`RoutePlan`] aligned with
/// [`build_plan_from_template_rules`].
pub fn build_plan_from_template_entries(
    tool: &str,
    template_id: Option<&str>,
    entries: &[(String, String, String)],
    replace: bool,
) -> Option<RoutePlan> {
    let canon_tool = crate::models::ToolKind::canonical_str(tool);
    let tpl = template_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .and_then(find_template);
    let mut preset_tiers: Vec<Tier> = Vec::new();
    let mut cell_ops = Vec::new();
    let mut override_ops = Vec::new();
    let mut rationale = Vec::new();
    let mut seen: HashSet<(Tier, String)> = HashSet::new();
    let mut distinct_providers: HashSet<String> = HashSet::new();
    let label = template_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("template");

    for (raw_alias, raw_pid, raw_upstream) in entries {
        let alias = raw_alias.trim();
        let pid = raw_pid.trim();
        let upstream = raw_upstream.trim();
        if alias.is_empty() || pid.is_empty() || upstream.is_empty() {
            continue;
        }
        distinct_providers.insert(pid.to_string());

        let inferred_tier = tpl
            .as_ref()
            .and_then(|t| {
                t.rules
                    .iter()
                    .find(|r| r.client_alias.eq_ignore_ascii_case(alias))
                    .map(|r| r.tier)
            })
            .or_else(|| normalize_model(canon_tool, alias).inferred_tier)
            .or_else(
                || match crate::model_alias::classify_for_migration(canon_tool, alias) {
                    crate::model_alias::MigrationPlacement::MigrateToTier(t) => Some(t),
                    crate::model_alias::MigrationPlacement::KeepAsOverride => None,
                },
            );

        if let Some(tier) = inferred_tier {
            if !preset_tiers.contains(&tier) {
                preset_tiers.push(tier);
            }
            if seen.insert((tier, pid.to_string())) {
                rationale.push(PlanRationale {
                    target: format!("{}/{pid}", tier.as_str()),
                    reason: format!("template '{label}'"),
                    confidence: 0.9,
                });
                cell_ops.push(RouteCellOp::Upsert {
                    tier,
                    provider_id: pid.to_string(),
                    upstream_model: upstream.to_string(),
                    priority: None,
                    weight: None,
                });
                continue;
            }
        }

        rationale.push(PlanRationale {
            target: format!("{alias}/{pid}"),
            reason: format!("template '{label}' override"),
            confidence: 0.9,
        });
        override_ops.push(OverrideOp::Upsert {
            client_model: alias.to_string(),
            provider_id: pid.to_string(),
            upstream_model: upstream.to_string(),
            priority: None,
        });
    }

    let selected_provider = if distinct_providers.len() == 1 {
        distinct_providers
            .iter()
            .next()
            .map(String::as_str)
            .unwrap_or("*")
    } else {
        "*"
    };
    finalize_template_plan(
        canon_tool,
        template_id,
        false,
        replace,
        selected_provider,
        &preset_tiers,
        TemplatePlanBody {
            cell_ops,
            override_ops,
            rationale,
        },
    )
}

/// L1 deterministic local recommender using `provider_catalog`, pricing, and health.
pub fn suggest_route_plan(
    db: &Database,
    providers: &[Provider],
    tool: &str,
    strategy: SuggestStrategy,
) -> Result<RoutePlan> {
    let mut cell_ops = Vec::new();
    let mut rationale = Vec::new();

    for p in providers {
        let catalog: Vec<String> = db
            .list_provider_catalog(Some(&p.id))?
            .into_iter()
            .map(|r| r.model_id)
            .collect();
        let local = is_local_provider(p);

        for tier in [Tier::Flagship, Tier::Balanced, Tier::Fast] {
            let mut candidates: Vec<(String, i64)> = catalog
                .iter()
                .filter(|m| normalize_model(tool, m).inferred_tier == Some(tier))
                .map(|m| {
                    let price = find_model_price(m)
                        .map(|pr| pr.input_micros_per_m + pr.output_micros_per_m)
                        .unwrap_or(1_000_000);
                    (m.clone(), price)
                })
                .collect();

            if candidates.is_empty() {
                continue;
            }

            match strategy {
                SuggestStrategy::QualityFirst => {
                    candidates.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| b.0.cmp(&a.0)));
                }
                SuggestStrategy::CostFirst => {
                    candidates.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)));
                }
                SuggestStrategy::LocalFastCloudFlagship => {
                    if tier == Tier::Fast && local {
                        candidates.sort_by_key(|a| a.1);
                    } else if tier == Tier::Flagship && !local {
                        candidates.sort_by_key(|a| std::cmp::Reverse(a.1));
                    } else {
                        candidates.sort_by_key(|a| a.1);
                    }
                }
            }

            let chosen = candidates.remove(0);
            let priority = match strategy {
                SuggestStrategy::LocalFastCloudFlagship => {
                    if (tier == Tier::Fast && local) || (tier == Tier::Flagship && !local) {
                        Some(1)
                    } else {
                        Some(2)
                    }
                }
                _ => None,
            };
            rationale.push(PlanRationale {
                target: format!("{}/{}", tier.as_str(), p.id),
                reason: format!("L1 '{}' selected {}", strategy.as_str(), chosen.0),
                confidence: 0.85,
            });
            cell_ops.push(RouteCellOp::Upsert {
                tier,
                provider_id: p.id.clone(),
                upstream_model: chosen.0,
                priority,
                weight: None,
            });
        }
    }

    Ok(RoutePlan {
        plan_version: 1,
        tool: tool.to_string(),
        scope: ApplyScope::PartialUpsert,
        origin: PlanOrigin::AutoRule {
            strategy: strategy.as_str().to_string(),
        },
        cell_ops,
        override_ops: Vec::new(),
        rationale,
    })
}

pub fn preview_route_plan(
    db: &Database,
    providers: &[Provider],
    open_circuits: &HashSet<String>,
    plan: &RoutePlan,
    opts: &ApplyOptions,
) -> Result<PlanPreview> {
    let existing_rows = merged_tier_routes(db, &plan.tool)?;
    let existing_map: BTreeMap<(Tier, String), TierRouteRow> = existing_rows
        .into_iter()
        .map(|r| ((r.tier, r.provider_id.clone()), r))
        .collect();

    let registered_ids: HashSet<&str> = providers.iter().map(|p| p.id.as_str()).collect();
    let catalog_set: HashSet<(String, String)> = db
        .list_provider_catalog(None)?
        .into_iter()
        .map(|r| (r.provider_id, r.model_id))
        .collect();

    let mut issues = Vec::new();
    let mut cell_diffs = Vec::new();
    let mut declared_keys: HashSet<(Tier, String)> = HashSet::new();
    let mut high_risk_changes: u32 = 0;

    for op in &plan.cell_ops {
        match op {
            RouteCellOp::Upsert {
                tier,
                provider_id,
                upstream_model,
                priority,
                ..
            } => {
                declared_keys.insert((*tier, provider_id.clone()));
                if !registered_ids.contains(provider_id.as_str()) {
                    issues.push(ValidationIssue {
                        severity: IssueSeverity::Error,
                        code: "PROVIDER_NOT_FOUND".into(),
                        target: provider_id.clone(),
                        message: format!("provider '{provider_id}' is not registered"),
                    });
                }
                if !catalog_set.contains(&(provider_id.clone(), upstream_model.clone())) {
                    issues.push(ValidationIssue {
                        severity: IssueSeverity::Warning,
                        code: "UNPROBED_MODEL".into(),
                        target: format!("{provider_id}/{upstream_model}"),
                        message: format!(
                            "'{upstream_model}' not found in persisted catalog for '{provider_id}'"
                        ),
                    });
                }
                let cost_saver = matches!(
                    &plan.origin,
                    PlanOrigin::Preset { preset_id } if preset_id == "cost-saver"
                );
                let is_undo = matches!(&plan.origin, PlanOrigin::Undo);
                if !cost_saver && !is_undo {
                    if let Some(src) =
                        crate::model_alias::normalize_model(&plan.tool, upstream_model)
                            .inferred_tier
                    {
                        // Tier enum order: Flagship < Balanced < Fast < Aux
                        if src > *tier {
                            let is_manual = matches!(&plan.origin, PlanOrigin::Manual);
                            issues.push(ValidationIssue {
                                severity: if is_manual {
                                    IssueSeverity::Warning
                                } else {
                                    IssueSeverity::Error
                                },
                                code: "TIER_DOWNGRADE".into(),
                                target: format!("{}/{}", tier.as_str(), provider_id),
                                message: format!(
                                    "'{upstream_model}' has tier {} which is lower than target tier {}; {}",
                                    src.as_str(),
                                    tier.as_str(),
                                    if is_manual {
                                        "manual override allowed"
                                    } else {
                                        "downgrade is only allowed for cost-saver"
                                    }
                                ),
                            });
                        }
                    }
                }
                if open_circuits.contains(provider_id) && *priority == Some(1) {
                    issues.push(ValidationIssue {
                        severity: IssueSeverity::Warning,
                        code: "PRIMARY_CIRCUIT_OPEN".into(),
                        target: provider_id.clone(),
                        message: format!(
                            "primary provider '{provider_id}' circuit is currently open"
                        ),
                    });
                }

                if let Some(cur) = existing_map.get(&(*tier, provider_id.clone())) {
                    if cur.source == RouteSource::Manual
                        && !opts.force_overwrite_manual
                        && !matches!(plan.origin, PlanOrigin::Manual)
                    {
                        issues.push(ValidationIssue {
                            severity: IssueSeverity::Warning,
                            code: "MANUAL_OVERWRITE_REQUIRED".into(),
                            target: format!("{}/{}", tier.as_str(), provider_id),
                            message: "manual cell kept; pass --force to overwrite".into(),
                        });
                        cell_diffs.push(CellDiffEntry {
                            tier: *tier,
                            provider_id: provider_id.clone(),
                            action: CellDiffAction::KeptManual {
                                current: cur.upstream_model.clone(),
                                skipped_proposed: upstream_model.clone(),
                            },
                        });
                    } else if cur.upstream_model == *upstream_model && cur.priority == *priority {
                        cell_diffs.push(CellDiffEntry {
                            tier: *tier,
                            provider_id: provider_id.clone(),
                            action: CellDiffAction::Unchanged {
                                current: cur.upstream_model.clone(),
                            },
                        });
                    } else {
                        cell_diffs.push(CellDiffEntry {
                            tier: *tier,
                            provider_id: provider_id.clone(),
                            action: CellDiffAction::Update {
                                before: cur.upstream_model.clone(),
                                after: upstream_model.clone(),
                                before_priority: cur.priority,
                                after_priority: *priority,
                            },
                        });
                    }
                } else {
                    cell_diffs.push(CellDiffEntry {
                        tier: *tier,
                        provider_id: provider_id.clone(),
                        action: CellDiffAction::Add {
                            after: upstream_model.clone(),
                            priority: *priority,
                        },
                    });
                }
            }
            RouteCellOp::Remove { tier, provider_id } => {
                declared_keys.insert((*tier, provider_id.clone()));
                if let Some(cur) = existing_map.get(&(*tier, provider_id.clone())) {
                    if cur.source == RouteSource::Manual
                        && !opts.force_overwrite_manual
                        && !matches!(plan.origin, PlanOrigin::Manual)
                    {
                        cell_diffs.push(CellDiffEntry {
                            tier: *tier,
                            provider_id: provider_id.clone(),
                            action: CellDiffAction::KeptManual {
                                current: cur.upstream_model.clone(),
                                skipped_proposed: "(remove)".into(),
                            },
                        });
                    } else {
                        high_risk_changes += 1;
                        cell_diffs.push(CellDiffEntry {
                            tier: *tier,
                            provider_id: provider_id.clone(),
                            action: CellDiffAction::Remove {
                                before: cur.upstream_model.clone(),
                            },
                        });
                    }
                }
            }
        }
    }

    // ScopedReplace / ReplaceAllTool removals
    for ((tier, pid), cur) in &existing_map {
        if declared_keys.contains(&(*tier, pid.clone())) {
            continue;
        }
        let in_scope = match &plan.scope {
            ApplyScope::PartialUpsert => false,
            ApplyScope::ScopedReplace { tiers, providers } => {
                (tiers.is_empty() || tiers.contains(tier))
                    && (providers.is_empty() || providers.contains(pid))
            }
            ApplyScope::ReplaceAllTool => true,
        };
        if in_scope {
            if cur.source == RouteSource::Manual && !opts.force_overwrite_manual {
                cell_diffs.push(CellDiffEntry {
                    tier: *tier,
                    provider_id: pid.clone(),
                    action: CellDiffAction::KeptManual {
                        current: cur.upstream_model.clone(),
                        skipped_proposed: "(scoped remove)".into(),
                    },
                });
            } else {
                high_risk_changes += 1;
                cell_diffs.push(CellDiffEntry {
                    tier: *tier,
                    provider_id: pid.clone(),
                    action: CellDiffAction::Remove {
                        before: cur.upstream_model.clone(),
                    },
                });
            }
        }
    }

    if cell_diffs.is_empty() && plan.override_ops.is_empty() {
        issues.push(ValidationIssue {
            severity: IssueSeverity::Error,
            code: "EMPTY_MATRIX".into(),
            target: plan.tool.clone(),
            message: "plan produced 0 route changes".into(),
        });
    }

    // Offline Impact Simulation on recent_request_logs
    let logs = db.recent_request_logs(500).unwrap_or_default();
    let mut post_tiers: HashMap<Tier, String> = HashMap::new();
    for ((tier, _), cur) in &existing_map {
        post_tiers
            .entry(*tier)
            .or_insert_with(|| cur.upstream_model.clone());
    }
    for d in &cell_diffs {
        match &d.action {
            CellDiffAction::Add { after, .. } | CellDiffAction::Update { after, .. } => {
                post_tiers.insert(d.tier, after.clone());
            }
            CellDiffAction::Remove { .. } => {
                post_tiers.remove(&d.tier);
            }
            _ => {}
        }
    }
    let mut unmatched_before = 0u64;
    let mut unmatched_after = 0u64;
    let mut cost_before = 0.0f64;
    let mut cost_after = 0.0f64;
    for l in &logs {
        cost_before += l.cost_usd_micros as f64 / 1_000_000.0;
        let is_unmatched = l.route_match_status.as_deref() == Some("unmatched");
        if is_unmatched {
            unmatched_before += 1;
        }
        if let Some(m) = l.model.as_deref() {
            let norm = normalize_model(&plan.tool, m);
            let matched_after = norm.inferred_tier.and_then(|t| post_tiers.get(&t)).cloned();
            if matched_after.is_none() && is_unmatched {
                unmatched_after += 1;
            }
            if let Some(after_m) = matched_after {
                if let Some(pr) = find_model_price(&after_m) {
                    let in_cost = (l.prompt_tokens as f64 / 1_000_000.0)
                        * (pr.input_micros_per_m as f64 / 1_000_000.0);
                    let out_cost = (l.completion_tokens as f64 / 1_000_000.0)
                        * (pr.output_micros_per_m as f64 / 1_000_000.0);
                    cost_after += in_cost + out_cost;
                    continue;
                }
            }
        }
        cost_after += l.cost_usd_micros as f64 / 1_000_000.0;
    }

    let can_commit = !issues
        .iter()
        .any(|i| matches!(i.severity, IssueSeverity::Error));

    Ok(PlanPreview {
        tool: plan.tool.clone(),
        cell_diffs,
        override_diffs_count: plan.override_ops.len(),
        issues,
        impact: Some(ImpactReport {
            window_days: opts.dry_run_days,
            replayed_requests: logs.len() as u64,
            unmatched_before,
            unmatched_after,
            estimated_cost_usd_before: cost_before,
            estimated_cost_usd_after: cost_after,
            high_risk_changes,
        }),
        can_commit,
    })
}

pub fn commit_route_plan(
    db: &Database,
    providers: &[Provider],
    open_circuits: &HashSet<String>,
    plan: &RoutePlan,
    opts: &ApplyOptions,
) -> Result<CommitReceipt> {
    let preview = preview_route_plan(db, providers, open_circuits, plan, opts)?;
    if !preview.can_commit {
        let msgs: Vec<String> = preview
            .issues
            .iter()
            .filter(|i| matches!(i.severity, IssueSeverity::Error))
            .map(|i| format!("{}: {}", i.code, i.message))
            .collect();
        return Err(CoreError::ConfigParse {
            path: "route_plan".into(),
            msg: msgs.join("; "),
        });
    }

    // Save pre-apply undo snapshot of current tier_routes and model_overrides for plan.tool.
    let existing = merged_tier_routes(db, &plan.tool)?;
    let existing_overrides = db.list_model_overrides(Some(&plan.tool))?;
    let undo_plan = RoutePlan {
        plan_version: 1,
        tool: plan.tool.clone(),
        scope: ApplyScope::ReplaceAllTool,
        origin: PlanOrigin::Manual,
        cell_ops: existing
            .into_iter()
            .map(|r| RouteCellOp::Upsert {
                tier: r.tier,
                provider_id: r.provider_id,
                upstream_model: r.upstream_model,
                priority: r.priority,
                weight: r.weight,
            })
            .collect(),
        override_ops: existing_overrides
            .into_iter()
            .map(|o| OverrideOp::Upsert {
                client_model: o.client_model,
                provider_id: o.provider_id,
                upstream_model: o.upstream_model,
                priority: o.priority,
            })
            .collect(),
        rationale: Vec::new(),
    };
    let ts = OffsetDateTime::now_utc().unix_timestamp_nanos();
    let undo_snapshot_id = format!("pre-apply-{ts}");
    let undo_json = serde_json::to_string(&undo_plan)?;

    let source = match &plan.origin {
        PlanOrigin::Preset { .. } => RouteSource::Preset,
        PlanOrigin::Manual | PlanOrigin::Undo => RouteSource::Manual,
        PlanOrigin::AutoRule { .. } => RouteSource::Probe,
        PlanOrigin::AiAssisted { .. } => RouteSource::Ai,
    };

    let mut applied_cells = 0usize;
    let mut skipped_manual_cells = 0usize;
    let mut tier_ops = Vec::new();

    for diff in &preview.cell_diffs {
        match &diff.action {
            CellDiffAction::Add { after, priority }
            | CellDiffAction::Update {
                after,
                after_priority: priority,
                ..
            } => {
                tier_ops.push(crate::store::db::TxTierOp::Upsert {
                    tier: diff.tier,
                    provider_id: &diff.provider_id,
                    upstream_model: after,
                    priority: *priority,
                });
                applied_cells += 1;
            }
            CellDiffAction::Remove { .. } => {
                tier_ops.push(crate::store::db::TxTierOp::Delete {
                    tier: diff.tier,
                    provider_id: &diff.provider_id,
                });
                applied_cells += 1;
            }
            CellDiffAction::KeptManual { .. } => {
                skipped_manual_cells += 1;
            }
            CellDiffAction::Unchanged { .. } => {}
        }
    }

    let override_ops: Vec<crate::store::db::TxOverrideOp<'_>> = plan
        .override_ops
        .iter()
        .map(|ov| match ov {
            OverrideOp::Upsert {
                client_model,
                provider_id,
                upstream_model,
                priority,
            } => crate::store::db::TxOverrideOp::Upsert {
                client_model,
                provider_id,
                upstream_model,
                priority: *priority,
            },
            OverrideOp::Remove {
                client_model,
                provider_id,
            } => crate::store::db::TxOverrideOp::Delete {
                client_model,
                provider_id,
            },
        })
        .collect();

    db.commit_route_plan_tx(
        &plan.tool,
        &undo_snapshot_id,
        &undo_json,
        source,
        &tier_ops,
        matches!(plan.origin, PlanOrigin::Undo),
        &override_ops,
    )?;

    Ok(CommitReceipt {
        undo_snapshot_id,
        applied_cells,
        skipped_manual_cells,
    })
}

pub fn undo_route_change(
    db: &Database,
    providers: &[Provider],
    open_circuits: &HashSet<String>,
    tool: &str,
    snapshot_id: Option<&str>,
) -> Result<CommitReceipt> {
    let snap = match snapshot_id {
        Some(id) => db.get_route_snapshot(id)?,
        None => db
            .list_route_snapshots(Some(tool), Some("undo"))?
            .into_iter()
            .next(),
    }
    .ok_or_else(|| CoreError::ConfigParse {
        path: "route_snapshot".into(),
        msg: format!("no undo snapshot found for tool '{tool}'"),
    })?;

    let mut plan: RoutePlan = serde_json::from_str(&snap.plan_json)?;
    plan.scope = ApplyScope::ReplaceAllTool;
    plan.origin = PlanOrigin::Undo;
    let opts = ApplyOptions {
        force_overwrite_manual: true,
        dry_run_days: 7,
    };
    commit_route_plan(db, providers, open_circuits, &plan, &opts)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::ToolKind;

    #[test]
    fn scoped_replace_protects_manual_cells_and_other_providers_and_supports_undo() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("p.db")).unwrap();
        let providers = vec![
            Provider::new(
                "devops",
                ToolKind::ClaudeCode,
                Some("https://api.anthropic.com".into()),
            ),
            Provider::new(
                "openrouter",
                ToolKind::ClaudeCode,
                Some("https://openrouter.ai/api/v1".into()),
            ),
        ];

        // Seed manual cell on devops/Flagship and preset cell on openrouter/Balanced
        db.upsert_tier_route(
            "claude-code",
            Tier::Flagship,
            "devops",
            "custom-opus",
            Some(1),
            None,
            RouteSource::Manual,
        )
        .unwrap();
        db.upsert_tier_route(
            "claude-code",
            Tier::Balanced,
            "openrouter",
            "anthropic/claude-sonnet-5-5",
            None,
            None,
            RouteSource::Preset,
        )
        .unwrap();

        let plan = build_preset_plan(
            &db,
            &providers,
            "claude-code-standard",
            "claude-code",
            true,
            false,
            Some("devops"),
        )
        .unwrap();

        let receipt = commit_route_plan(
            &db,
            &providers,
            &HashSet::new(),
            &plan,
            &ApplyOptions::default(),
        )
        .unwrap();
        assert_eq!(receipt.skipped_manual_cells, 1);

        let rows = db.list_tier_routes(Some("claude-code")).unwrap();
        // Manual cell preserved
        assert_eq!(
            rows.iter()
                .find(|r| r.tier == Tier::Flagship && r.provider_id == "devops")
                .unwrap()
                .upstream_model,
            "custom-opus"
        );
        // Other provider column untouched
        assert!(rows
            .iter()
            .any(|r| r.tier == Tier::Balanced && r.provider_id == "openrouter"));
        // devops Balanced & Fast added
        assert!(rows
            .iter()
            .any(|r| r.tier == Tier::Balanced && r.provider_id == "devops"));

        // Undo restores pre-apply state
        undo_route_change(
            &db,
            &providers,
            &HashSet::new(),
            "claude-code",
            Some(&receipt.undo_snapshot_id),
        )
        .unwrap();
        let after_undo = db.list_tier_routes(Some("claude-code")).unwrap();
        assert_eq!(after_undo.len(), 2);
    }

    #[test]
    fn suggest_route_plan_generates_l1_recommendations() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("s.db")).unwrap();
        let providers = vec![Provider::new(
            "local",
            ToolKind::ClaudeCode,
            Some("http://127.0.0.1:11434/v1".into()),
        )];
        db.upsert_provider_catalog_batch(
            "local",
            &[
                "claude-haiku-5-5".into(),
                "claude-sonnet-5-5".into(),
                "claude-opus-5-5".into(),
            ],
        )
        .unwrap();

        let plan =
            suggest_route_plan(&db, &providers, "claude-code", SuggestStrategy::CostFirst).unwrap();
        assert_eq!(plan.cell_ops.len(), 3);
        assert!(!plan.rationale.is_empty());
    }

    #[test]
    fn build_routing_matrix_view_includes_global_wildcard_and_prefers_tool_specific() {
        let dir = tempfile::tempdir().unwrap();
        let db = Arc::new(Database::open(&dir.path().join("m.db")).unwrap());

        // 1. Only '*' rows (e.g. post-migration state) -> must appear in tool matrix view
        db.upsert_tier_route(
            "*",
            Tier::Balanced,
            "devops",
            "claude-sonnet-5",
            None,
            None,
            RouteSource::Manual,
        )
        .unwrap();
        db.upsert_tier_route(
            "*",
            Tier::Flagship,
            "devops",
            "claude-opus-5",
            None,
            None,
            RouteSource::Manual,
        )
        .unwrap();
        db.upsert_model_override(
            "*",
            "claude-sonnet-5-5[1m]",
            "devops",
            "claude-sonnet-5-5",
            None,
            RouteSource::Manual,
        )
        .unwrap();

        let view = build_routing_matrix_view(
            &db,
            "claude-code",
            vec!["devops".into()],
            Some(&HashSet::new()),
        )
        .unwrap();
        assert_eq!(view.cells.len(), 2);
        assert_eq!(view.override_count, 1);

        // 2. Tool-specific row overrides '*' for the same (tier, provider_id),
        //    while remaining '*' cells stay visible.
        db.upsert_tier_route(
            "claude-code",
            Tier::Balanced,
            "devops",
            "claude-sonnet-5-5",
            Some(1),
            None,
            RouteSource::Preset,
        )
        .unwrap();
        db.upsert_model_override(
            "claude-code",
            "claude-sonnet-5-5[1m]",
            "devops",
            "claude-sonnet-5-5",
            None,
            RouteSource::Manual,
        )
        .unwrap();

        let view2 = build_routing_matrix_view(
            &db,
            "claude-code",
            vec!["devops".into()],
            Some(&HashSet::new()),
        )
        .unwrap();
        assert_eq!(view2.cells.len(), 2);
        assert_eq!(
            view2
                .cells
                .iter()
                .find(|c| c.tier == Tier::Balanced && c.provider_id == "devops")
                .unwrap()
                .upstream_model,
            "claude-sonnet-5-5"
        );
        assert_eq!(
            view2
                .cells
                .iter()
                .find(|c| c.tier == Tier::Flagship && c.provider_id == "devops")
                .unwrap()
                .upstream_model,
            "claude-opus-5"
        );
        // Same (client_model, provider_id) override is deduplicated
        assert_eq!(view2.override_count, 1);
    }

    #[test]
    fn build_routing_matrix_view_merges_legacy_alias_tool_rows() {
        let dir = tempfile::tempdir().unwrap();
        let db = Arc::new(Database::open(&dir.path().join("alias.db")).unwrap());
        db.upsert_tier_route(
            "claude-code",
            Tier::Balanced,
            "devops",
            "from-alias-row",
            Some(1),
            None,
            RouteSource::Manual,
        )
        .unwrap();

        // Canonical tool id (`claude`) must still see rows stored under `claude-code`.
        let view =
            build_routing_matrix_view(&db, "claude", vec!["devops".into()], Some(&HashSet::new()))
                .unwrap();
        assert_eq!(view.cells.len(), 1);
        assert_eq!(view.cells[0].upstream_model, "from-alias-row");
    }

    #[test]
    fn build_preset_plan_preserves_extra_same_tier_aliases_as_overrides() {
        let dir = tempfile::tempdir().unwrap();
        let db = Arc::new(Database::open(&dir.path().join("p.db")).unwrap());
        let providers = vec![Provider::new(
            "openai",
            crate::models::ToolKind::Codex,
            Some("https://api.openai.com/v1".into()),
        )];
        let plan = build_preset_plan(
            &db,
            &providers,
            "codex-standard",
            "codex",
            false,
            false,
            Some("openai"),
        )
        .unwrap();
        // Tier-first `codex-standard` populates all 4 distinct Tiers (`Flagship`, `Balanced`, `Fast`, `Aux`).
        assert_eq!(plan.cell_ops.len(), 4);
        assert!(plan.override_ops.is_empty());
    }

    fn make_single_upsert_plan(
        origin: PlanOrigin,
        tier: Tier,
        provider_id: &str,
        upstream_model: &str,
    ) -> RoutePlan {
        RoutePlan {
            plan_version: 1,
            tool: "claude".into(),
            scope: ApplyScope::PartialUpsert,
            origin,
            cell_ops: vec![RouteCellOp::Upsert {
                tier,
                provider_id: provider_id.into(),
                upstream_model: upstream_model.into(),
                priority: None,
                weight: None,
            }],
            override_ops: Vec::new(),
            rationale: Vec::new(),
        }
    }

    #[test]
    fn manual_flagship_to_haiku_warns_but_commits() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("p.db")).unwrap();
        let providers = vec![Provider::new(
            "devops",
            ToolKind::ClaudeCode,
            Some("https://gw/v1".into()),
        )];
        let plan = make_single_upsert_plan(
            PlanOrigin::Manual,
            Tier::Flagship,
            "devops",
            "claude-haiku-5-5",
        );
        let preview = preview_route_plan(
            &db,
            &providers,
            &HashSet::new(),
            &plan,
            &ApplyOptions::default(),
        )
        .unwrap();
        assert!(preview.can_commit);
        assert!(preview
            .issues
            .iter()
            .any(|i| i.code == "TIER_DOWNGRADE" && i.severity == IssueSeverity::Warning));
        assert!(commit_route_plan(
            &db,
            &providers,
            &HashSet::new(),
            &plan,
            &ApplyOptions::default(),
        )
        .is_ok());
    }

    #[test]
    fn preset_flagship_to_haiku_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("p.db")).unwrap();
        let providers = vec![Provider::new(
            "devops",
            ToolKind::ClaudeCode,
            Some("https://gw/v1".into()),
        )];
        let plan = make_single_upsert_plan(
            PlanOrigin::Preset {
                preset_id: "quality-first".into(),
            },
            Tier::Flagship,
            "devops",
            "claude-haiku-5-5",
        );
        let preview = preview_route_plan(
            &db,
            &providers,
            &HashSet::new(),
            &plan,
            &ApplyOptions::default(),
        )
        .unwrap();
        assert!(!preview.can_commit);
        assert!(preview
            .issues
            .iter()
            .any(|i| i.code == "TIER_DOWNGRADE" && i.severity == IssueSeverity::Error));
        assert!(commit_route_plan(
            &db,
            &providers,
            &HashSet::new(),
            &plan,
            &ApplyOptions {
                force_overwrite_manual: true,
                ..Default::default()
            }
        )
        .is_err());
    }

    #[test]
    fn undo_allows_tier_downgrade_snapshot() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("p.db")).unwrap();
        let providers = vec![
            Provider::new(
                "office",
                ToolKind::ClaudeCode,
                Some("https://gw1/v1".into()),
            ),
            Provider::new(
                "devops",
                ToolKind::ClaudeCode,
                Some("https://gw2/v1".into()),
            ),
        ];
        // Pre-existing cost-oriented/legacy row: fast model in balanced tier
        db.upsert_tier_route(
            "claude",
            Tier::Balanced,
            "office",
            "claude-haiku-5-5",
            Some(1),
            None,
            RouteSource::Manual,
        )
        .unwrap();
        db.upsert_tier_route(
            "claude",
            Tier::Flagship,
            "devops",
            "claude-opus-5-5",
            Some(1),
            None,
            RouteSource::Manual,
        )
        .unwrap();

        // Remove Flagship/devops via a Manual plan -> saves pre-apply snapshot containing Balanced/office=haiku
        let remove_plan = RoutePlan {
            plan_version: 1,
            tool: "claude".into(),
            scope: ApplyScope::PartialUpsert,
            origin: PlanOrigin::Manual,
            cell_ops: vec![RouteCellOp::Remove {
                tier: Tier::Flagship,
                provider_id: "devops".into(),
            }],
            override_ops: Vec::new(),
            rationale: Vec::new(),
        };
        let receipt = commit_route_plan(
            &db,
            &providers,
            &HashSet::new(),
            &remove_plan,
            &ApplyOptions::default(),
        )
        .unwrap();
        assert_eq!(receipt.applied_cells, 1);

        // Undo must succeed even though the snapshot contains balanced/office -> claude-haiku-5-5
        let undo_receipt = undo_route_change(
            &db,
            &providers,
            &HashSet::new(),
            "claude",
            Some(&receipt.undo_snapshot_id),
        )
        .unwrap();
        assert!(undo_receipt.applied_cells >= 1);

        let restored = db.list_tier_routes(Some("claude")).unwrap();
        assert!(restored.iter().any(|r| r.tier == Tier::Balanced
            && r.provider_id == "office"
            && r.upstream_model == "claude-haiku-5-5"));
        assert!(restored.iter().any(|r| r.tier == Tier::Flagship
            && r.provider_id == "devops"
            && r.upstream_model == "claude-opus-5-5"));
    }

    #[test]
    fn cost_saver_downgrade_is_allowed() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("p.db")).unwrap();
        let providers = vec![Provider::new(
            "devops",
            ToolKind::ClaudeCode,
            Some("https://gw/v1".into()),
        )];
        let plan = make_single_upsert_plan(
            PlanOrigin::Preset {
                preset_id: "cost-saver".into(),
            },
            Tier::Flagship,
            "devops",
            "claude-haiku-5-5",
        );
        let preview = preview_route_plan(
            &db,
            &providers,
            &HashSet::new(),
            &plan,
            &ApplyOptions::default(),
        )
        .unwrap();
        assert!(preview.can_commit);
        assert!(!preview.issues.iter().any(|i| i.code == "TIER_DOWNGRADE"));
    }

    #[test]
    fn unknown_model_skips_tier_check() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("p.db")).unwrap();
        let providers = vec![Provider::new(
            "devops",
            ToolKind::ClaudeCode,
            Some("https://gw/v1".into()),
        )];
        let plan = make_single_upsert_plan(
            PlanOrigin::Manual,
            Tier::Flagship,
            "devops",
            "some-relay-custom-model",
        );
        let preview = preview_route_plan(
            &db,
            &providers,
            &HashSet::new(),
            &plan,
            &ApplyOptions::default(),
        )
        .unwrap();
        assert!(preview.can_commit);
        assert!(!preview.issues.iter().any(|i| i.code == "TIER_DOWNGRADE"));
    }

    #[test]
    fn upgrade_direction_is_not_error() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("p.db")).unwrap();
        let providers = vec![Provider::new(
            "devops",
            ToolKind::ClaudeCode,
            Some("https://gw/v1".into()),
        )];
        let plan =
            make_single_upsert_plan(PlanOrigin::Manual, Tier::Fast, "devops", "claude-opus-5-5");
        let preview = preview_route_plan(
            &db,
            &providers,
            &HashSet::new(),
            &plan,
            &ApplyOptions::default(),
        )
        .unwrap();
        assert!(preview.can_commit);
        assert!(!preview.issues.iter().any(|i| i.code == "TIER_DOWNGRADE"));
    }

    #[test]
    fn template_rules_and_entries_builders_match() {
        let tpl = find_template("claude-code-standard").unwrap();
        let resolved = resolve_template_with_provider(&tpl, None, "ant-a", &[]);
        let fallback_tiers: Vec<Tier> = tpl.rules.iter().map(|r| r.tier).collect();

        let from_rules = build_plan_from_template_rules(
            "claude-code",
            &tpl.id,
            &resolved,
            &fallback_tiers,
            true,
            "ant-a",
            false,
        )
        .expect("rules plan");

        let entries: Vec<(String, String, String)> = resolved
            .iter()
            .map(|r| {
                (
                    r.client_alias.clone(),
                    r.provider_id.clone(),
                    r.upstream_model.clone(),
                )
            })
            .collect();
        let from_entries =
            build_plan_from_template_entries("claude-code", Some(&tpl.id), &entries, true)
                .expect("entries plan");

        assert_eq!(from_rules.tool, "claude");
        assert_eq!(from_entries.tool, "claude");
        assert_eq!(from_rules.scope, from_entries.scope);
        assert_eq!(from_rules.origin, from_entries.origin);
        assert_eq!(from_rules.cell_ops, from_entries.cell_ops);
        assert_eq!(from_rules.override_ops, from_entries.override_ops);
    }
}
