use crate::store::db::{Database, ProviderModelMap};

/// Strip known non-semantic client suffixes (e.g. `[1m]`) and normalize casing/whitespace
/// for model mapping lookup.
pub fn normalize_client_model(model: &str) -> String {
    let s = model.trim().to_ascii_lowercase();
    let s = s.strip_suffix("[1m]").unwrap_or(&s).trim_end();
    s.to_string()
}

/// Identify the stable Claude family alias (`opus`, `sonnet`, `haiku`) from a
/// versioned client model name so newer client releases reuse family mappings.
pub fn client_model_family(model: &str) -> Option<&'static str> {
    let s = normalize_client_model(model);
    if s.contains("opus") {
        Some("opus")
    } else if s.contains("sonnet") {
        Some("sonnet")
    } else if s.contains("haiku") {
        Some("haiku")
    } else {
        None
    }
}

/// Resolve per-provider model mappings for `client_model` in priority order:
/// 1. Exact `client_model` match
/// 2. Normalized `client_model` match (e.g. stripping `[1m]`)
/// 3. Claude family alias fallback (`opus` / `sonnet` / `haiku`)
pub fn resolve_client_mappings(db: &Database, client_model: &str) -> Option<ProviderModelMap> {
    let trimmed = client_model.trim();
    if trimmed.is_empty() {
        return None;
    }

    if let Ok(map) = db.get_mappings_for_client_model(trimmed) {
        if !map.is_empty() {
            return Some(map);
        }
    }

    let normalized = normalize_client_model(trimmed);
    if !normalized.is_empty() && normalized != trimmed {
        if let Ok(map) = db.get_mappings_for_client_model(&normalized) {
            if !map.is_empty() {
                return Some(map);
            }
        }
    }

    if let Some(family) = client_model_family(&normalized) {
        if family != trimmed && family != normalized {
            if let Ok(map) = db.get_mappings_for_client_model(family) {
                if !map.is_empty() {
                    return Some(map);
                }
            }
        }
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::db::Database;

    #[test]
    fn normalize_client_model_strips_1m_and_normalizes_case() {
        assert_eq!(
            normalize_client_model("claude-sonnet-5-5[1m]"),
            "claude-sonnet-5-5"
        );
        assert_eq!(
            normalize_client_model("  CLAUDE-OPUS-5-5[1m]  "),
            "claude-opus-5-5"
        );
        assert_eq!(normalize_client_model("gpt-6.2-sol"), "gpt-6.2-sol");
        assert_eq!(
            normalize_client_model("custom-model[200k]"),
            "custom-model[200k]"
        );
    }

    #[test]
    fn client_model_family_identifies_claude_families_only() {
        assert_eq!(client_model_family("claude-opus-4"), Some("opus"));
        assert_eq!(client_model_family("claude-opus-5-5"), Some("opus"));
        assert_eq!(client_model_family("claude-sonnet-5-5[1m]"), Some("sonnet"));
        assert_eq!(client_model_family("claude-haiku-5-5"), Some("haiku"));
        assert_eq!(client_model_family("gpt-6.2"), None);
        assert_eq!(client_model_family("my-custom-model"), None);
    }

    #[test]
    fn resolve_client_mappings_follows_exact_normalized_family_precedence() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("test.db")).unwrap();

        db.set_model_mapping("sonnet", "devops", "family-sonnet")
            .unwrap();
        db.set_model_mapping("claude-sonnet-5-5", "devops", "normalized-sonnet")
            .unwrap();
        db.set_model_mapping("claude-sonnet-5-5[1m]", "devops", "exact-1m-sonnet")
            .unwrap();

        // 1. Exact wins over normalized & family
        let m_exact = resolve_client_mappings(&db, "claude-sonnet-5-5[1m]").unwrap();
        assert_eq!(m_exact.get("devops").unwrap(), "exact-1m-sonnet");

        // 2. Remove exact -> normalized wins over family
        db.remove_model_mapping("claude-sonnet-5-5[1m]", None)
            .unwrap();
        let m_norm = resolve_client_mappings(&db, "claude-sonnet-5-5[1m]").unwrap();
        assert_eq!(m_norm.get("devops").unwrap(), "normalized-sonnet");

        // 3. Remove normalized -> family wins
        db.remove_model_mapping("claude-sonnet-5-5", None).unwrap();
        let m_fam = resolve_client_mappings(&db, "claude-sonnet-5-5[1m]").unwrap();
        assert_eq!(m_fam.get("devops").unwrap(), "family-sonnet");

        // 4. Non-Claude model does not hit Claude family fallback
        assert!(resolve_client_mappings(&db, "gpt-6.2").is_none());
    }
}
