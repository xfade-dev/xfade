use std::collections::HashMap;
use std::fmt::Write;
use std::str::FromStr;
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rand::Rng;
use sha2::{Digest, Sha256};

use crate::error::Result;
use crate::models::ToolKind;
use crate::store::Db;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ClientTokenEntry {
    pub tool: ToolKind,
    pub token: String,
    pub created_at_secs: u64,
    pub last_used_secs: Option<u64>,
}

/// Constant-time token comparison via SHA-256 digest to prevent timing side-channels.
pub(crate) fn token_matches(expected: &str, presented: &str) -> bool {
    let a = Sha256::digest(expected.as_bytes());
    let b = Sha256::digest(presented.as_bytes());
    a.iter()
        .zip(b.iter())
        .fold(0u8, |acc, (x, y)| acc | (x ^ y))
        == 0
}

fn generate_random_hex24() -> String {
    let bytes: [u8; 12] = rand::thread_rng().gen();
    let mut s = String::with_capacity(24);
    for b in bytes {
        let _ = write!(s, "{:02x}", b);
    }
    s
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

/// `last_used` is informational; persisting it at most this often per tool
/// keeps token validation off the database in the steady state.
const LAST_USED_WRITE_INTERVAL_SECS: u64 = 30;

/// How long the in-memory token table is trusted before it is re-read from
/// SQLite. Tokens are rotated/created by other processes (the CLI), so this
/// bounds how long a rotated-away token keeps working in a running daemon.
const CACHE_TTL: Duration = Duration::from_secs(5);

/// A credential that matches nothing triggers at most one table reload per
/// this interval, so a flood of bad tokens cannot hammer SQLite.
const MISS_RELOAD_MIN_INTERVAL: Duration = Duration::from_millis(250);

#[derive(Default)]
struct TokenCache {
    map: HashMap<String, (ToolKind, Option<String>)>,
    /// When `map` was last loaded from the database (`None`: never).
    loaded_at: Option<Instant>,
}

impl TokenCache {
    /// Constant-time lookup (compares against every entry).
    fn find(&self, presented: &str) -> Option<(ToolKind, Option<String>)> {
        let mut found = None;
        for (token, scope) in &self.map {
            if token_matches(token, presented) {
                found = Some(scope.clone());
            }
        }
        found
    }
}

pub struct TokenManager {
    db: Arc<Db>,
    cache: RwLock<TokenCache>,
    cache_ttl: Duration,
    last_touch: std::sync::Mutex<HashMap<ToolKind, u64>>,
}

impl TokenManager {
    pub fn new(db: Arc<Db>) -> Self {
        Self {
            db,
            cache: RwLock::new(TokenCache::default()),
            cache_ttl: CACHE_TTL,
            last_touch: std::sync::Mutex::new(HashMap::new()),
        }
    }

    /// Override how long the token table is trusted between database reloads.
    pub fn with_cache_ttl(mut self, ttl: Duration) -> Self {
        self.cache_ttl = ttl;
        self
    }

    /// Retrieve an existing loopback token for the given tool, or generate and persist a new one.
    pub fn get_or_create(&self, tool: ToolKind) -> Result<String> {
        if let Some((existing_token, _, _)) = self.db.get_client_token(tool.as_str())? {
            if let Ok(mut cache) = self.cache.write() {
                cache.map.insert(existing_token.clone(), (tool, None));
            }
            return Ok(existing_token);
        }

        let hex = generate_random_hex24();
        let token = format!("xfade-local-{}-{}", tool.as_str(), hex);
        let created_at = now_secs();

        self.db
            .upsert_client_token(tool.as_str(), &token, created_at)?;

        if let Ok(mut cache) = self.cache.write() {
            cache.map.insert(token.clone(), (tool, None));
        }

        Ok(token)
    }

    /// Retrieve an existing profile-scoped loopback token for `(tool, profile)`,
    /// or generate and persist a new one (`xfade-prof-<tool>-<hex24>`).
    pub fn create_profile_token(&self, tool: ToolKind, profile: &str) -> Result<String> {
        let trimmed = profile.trim();
        if let Ok(rows) = self.db.list_profile_tokens() {
            if let Some((existing, _, _)) = rows
                .into_iter()
                .find(|(_, t, p)| t == tool.as_str() && p == trimmed)
            {
                if let Ok(mut cache) = self.cache.write() {
                    cache
                        .map
                        .insert(existing.clone(), (tool, Some(trimmed.to_string())));
                }
                return Ok(existing);
            }
        }

        let hex = generate_random_hex24();
        let token = format!("xfade-prof-{}-{}", tool.as_str(), hex);
        let created_at = now_secs();

        self.db
            .upsert_profile_token(&token, tool.as_str(), trimmed, created_at)?;

        if let Ok(mut cache) = self.cache.write() {
            cache
                .map
                .insert(token.clone(), (tool, Some(trimmed.to_string())));
        }

        Ok(token)
    }

    /// Record that `tool`'s token was just used. This runs on every request, so
    /// it is throttled and written off the request path.
    fn touch_last_used(&self, tool: ToolKind) {
        let now = now_secs();
        if let Ok(mut last) = self.last_touch.lock() {
            match last.get(&tool) {
                Some(&prev) if now.saturating_sub(prev) < LAST_USED_WRITE_INTERVAL_SECS => return,
                _ => {
                    last.insert(tool, now);
                }
            }
        }
        self.db.write_behind(move |db| {
            let _ = db.update_client_token_last_used(tool.as_str(), now);
        });
    }

    /// Validate a token presented by a client.
    ///
    /// Served from memory while the table is fresh (`cache_ttl`). A stale table,
    /// or a miss on a table older than `MISS_RELOAD_MIN_INTERVAL` (e.g. a token
    /// just created by another process), reloads all tokens from SQLite.
    pub fn validate(&self, token: &str) -> Option<ToolKind> {
        self.validate_scoped(token).map(|(tool, _)| tool)
    }

    /// Validate a client or profile-scoped token, returning `(tool, profile_override)`.
    pub fn validate_scoped(&self, token: &str) -> Option<(ToolKind, Option<String>)> {
        let clean = token.trim();
        if clean.is_empty() {
            return None;
        }

        let age = {
            let cache = self.cache.read().ok()?;
            let age = cache.loaded_at.map(|t| t.elapsed());
            if age.is_some_and(|a| a < self.cache_ttl) {
                if let Some((tool, profile)) = cache.find(clean) {
                    drop(cache);
                    self.touch_last_used(tool);
                    return Some((tool, profile));
                }
            }
            age
        };

        // Fresh table, definite miss, reloaded moments ago: don't reload again.
        // (A table past its TTL is always reloaded, however recently.)
        if age.is_some_and(|a| a < self.cache_ttl && a < MISS_RELOAD_MIN_INTERVAL) {
            return None;
        }

        let rows = self.db.list_client_tokens().ok()?;
        let prof_rows = self.db.list_profile_tokens().unwrap_or_default();
        let mut fresh = TokenCache {
            map: HashMap::with_capacity(rows.len() + prof_rows.len()),
            loaded_at: Some(Instant::now()),
        };
        for (tool_str, tok, _, _) in rows {
            if let Ok(tool) = ToolKind::from_str(&tool_str) {
                fresh.map.insert(tok, (tool, None));
            }
        }
        for (tok, tool_str, profile) in prof_rows {
            if let Ok(tool) = ToolKind::from_str(&tool_str) {
                fresh.map.insert(tok, (tool, Some(profile)));
            }
        }
        let matched = fresh.find(clean);
        if let Ok(mut cache) = self.cache.write() {
            *cache = fresh;
        }
        if let Some((tool, _)) = &matched {
            self.touch_last_used(*tool);
        }
        matched
    }

    /// Rotate the token for a specific tool, invalidating the previous token.
    pub fn rotate(&self, tool: ToolKind) -> Result<String> {
        let hex = generate_random_hex24();
        let new_token = format!("xfade-local-{}-{}", tool.as_str(), hex);
        let created_at = now_secs();

        self.db
            .upsert_client_token(tool.as_str(), &new_token, created_at)?;

        if let Ok(mut cache) = self.cache.write() {
            cache
                .map
                .retain(|_, (v, profile)| !(*v == tool && profile.is_none()));
            cache.map.insert(new_token.clone(), (tool, None));
        }

        Ok(new_token)
    }

    /// List all persisted client tokens.
    pub fn list_tokens(&self) -> Result<Vec<ClientTokenEntry>> {
        let rows = self.db.list_client_tokens()?;
        let mut entries = Vec::with_capacity(rows.len());

        for (tool_str, token, created_at_secs, last_used_secs) in rows {
            if let Ok(tool) = ToolKind::from_str(&tool_str) {
                entries.push(ClientTokenEntry {
                    tool,
                    token,
                    created_at_secs,
                    last_used_secs,
                });
            }
        }

        Ok(entries)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn test_token_get_or_create_and_validate() {
        let dir = tempdir().unwrap();
        let db = Arc::new(Db::open_in_dir(dir.path()).unwrap());
        let tm = TokenManager::new(db.clone());

        let t1 = tm.get_or_create(ToolKind::ClaudeCode).unwrap();
        assert!(
            t1.starts_with("xfade-local-claude-"),
            "token should have prefix: {t1}"
        );
        assert_eq!(tm.validate(&t1), Some(ToolKind::ClaudeCode));
        assert_eq!(tm.validate("invalid-token"), None);

        // Repeated call returns same token
        let t2 = tm.get_or_create(ToolKind::ClaudeCode).unwrap();
        assert_eq!(t1, t2);
    }

    #[test]
    fn test_token_cross_process_cache_miss_reload() {
        let dir = tempdir().unwrap();
        let db = Arc::new(Db::open_in_dir(dir.path()).unwrap());
        let tm1 = TokenManager::new(db.clone());
        let tm2 = TokenManager::new(db.clone());

        // tm1 generates token
        let token = tm1.get_or_create(ToolKind::Codex).unwrap();

        // tm2's memory cache is empty, but validate should query DB on miss
        assert_eq!(tm2.validate(&token), Some(ToolKind::Codex));
    }

    #[test]
    fn test_token_rotation() {
        let dir = tempdir().unwrap();
        let db = Arc::new(Db::open_in_dir(dir.path()).unwrap());
        let tm = TokenManager::new(db);

        let t1 = tm.get_or_create(ToolKind::OpenCode).unwrap();
        let t2 = tm.rotate(ToolKind::OpenCode).unwrap();
        assert_ne!(t1, t2);
        assert_eq!(tm.validate(&t2), Some(ToolKind::OpenCode));
        assert_eq!(tm.validate(&t1), None);
    }

    #[test]
    fn rotation_by_another_process_revokes_the_old_token_after_ttl() {
        let dir = tempdir().unwrap();
        let db = Arc::new(Db::open_in_dir(dir.path()).unwrap());
        // A "daemon" with a long TTL, and a separate "CLI" manager on the same DB.
        let daemon = TokenManager::new(db.clone()).with_cache_ttl(Duration::from_millis(50));
        let cli = TokenManager::new(db.clone());

        let old = cli.get_or_create(ToolKind::Codex).unwrap();
        assert_eq!(daemon.validate(&old), Some(ToolKind::Codex));

        let new = cli.rotate(ToolKind::Codex).unwrap();
        std::thread::sleep(Duration::from_millis(120));

        assert_eq!(
            daemon.validate(&old),
            None,
            "revoked token must stop working"
        );
        assert_eq!(daemon.validate(&new), Some(ToolKind::Codex));
    }

    #[test]
    fn a_token_created_elsewhere_is_accepted_after_the_miss_interval() {
        let dir = tempdir().unwrap();
        let db = Arc::new(Db::open_in_dir(dir.path()).unwrap());
        let daemon = TokenManager::new(db.clone());
        let cli = TokenManager::new(db.clone());

        assert_eq!(daemon.validate("xfade-local-codex-nope"), None);
        let token = cli.get_or_create(ToolKind::Codex).unwrap();
        std::thread::sleep(MISS_RELOAD_MIN_INTERVAL + Duration::from_millis(50));
        assert_eq!(daemon.validate(&token), Some(ToolKind::Codex));
    }

    #[test]
    fn bad_tokens_do_not_evict_valid_cached_ones() {
        let dir = tempdir().unwrap();
        let db = Arc::new(Db::open_in_dir(dir.path()).unwrap());
        let tm = TokenManager::new(db);
        let good = tm.get_or_create(ToolKind::ClaudeCode).unwrap();
        assert_eq!(tm.validate(&good), Some(ToolKind::ClaudeCode));
        for i in 0..20 {
            assert_eq!(tm.validate(&format!("bad-{i}")), None);
        }
        assert_eq!(tm.validate(&good), Some(ToolKind::ClaudeCode));
    }

    #[test]
    fn test_token_list_tokens() {
        let dir = tempdir().unwrap();
        let db = Arc::new(Db::open_in_dir(dir.path()).unwrap());
        let tm = TokenManager::new(db);

        let t_claude = tm.get_or_create(ToolKind::ClaudeCode).unwrap();
        let t_codex = tm.get_or_create(ToolKind::Codex).unwrap();

        let list = tm.list_tokens().unwrap();
        assert_eq!(list.len(), 2);
        assert!(list
            .iter()
            .any(|e| e.tool == ToolKind::ClaudeCode && e.token == t_claude));
        assert!(list
            .iter()
            .any(|e| e.tool == ToolKind::Codex && e.token == t_codex));
    }

    #[test]
    fn profile_token_roundtrip_and_isolation() {
        let dir = tempdir().unwrap();
        let db = Arc::new(Db::open_in_dir(dir.path()).unwrap());
        let tm = TokenManager::new(db.clone()).with_cache_ttl(Duration::from_millis(20));

        let t_daily = tm.create_profile_token(ToolKind::Codex, "daily").unwrap();
        let t_heavy = tm.create_profile_token(ToolKind::Codex, "heavy").unwrap();
        assert!(t_daily.starts_with("xfade-prof-codex-"));
        assert!(t_heavy.starts_with("xfade-prof-codex-"));
        assert_ne!(t_daily, t_heavy);

        // Calling again for same (tool, profile) reuses the token.
        assert_eq!(
            tm.create_profile_token(ToolKind::Codex, "daily").unwrap(),
            t_daily
        );

        assert_eq!(
            tm.validate_scoped(&t_daily),
            Some((ToolKind::Codex, Some("daily".into())))
        );
        assert_eq!(
            tm.validate_scoped(&t_heavy),
            Some((ToolKind::Codex, Some("heavy".into())))
        );
        assert_eq!(tm.validate(&t_heavy), Some(ToolKind::Codex));

        // Deleting profile tokens invalidates them after cache TTL reload.
        assert_eq!(db.delete_profile_tokens_for_profile("heavy").unwrap(), 1);
        std::thread::sleep(Duration::from_millis(40));
        assert_eq!(tm.validate_scoped(&t_heavy), None);
        assert_eq!(
            tm.validate_scoped(&t_daily),
            Some((ToolKind::Codex, Some("daily".into())))
        );
    }
}
