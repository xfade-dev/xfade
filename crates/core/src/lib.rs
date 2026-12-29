pub mod adapters;
pub mod analyzer;
pub mod backup;
pub mod daemon;
pub mod daemon_spawner;
pub mod error;
pub mod fsutil;
pub mod import_cc_switch;
pub mod launch;
pub mod model_alias;
pub mod model_capability;
pub mod model_map_templates;
pub mod models;
pub mod paths;
pub mod presets;
pub mod proxy;
pub mod router;
pub mod run;
pub mod security;
pub mod service;
pub mod sessions;
pub mod store;

pub use error::{CoreError, Result};
pub use models::{Provider, ProviderProtocol, ToolKind};
pub use service::{
    AddProviderInput, CatalogRefreshReport, Core, ExecDiffEntry, MatrixSwitchNotice,
    ProviderCatalogStatus, RuntimeSnapshot,
};
pub use store::config::{Config, SecretsBackend};
pub use store::secrets::{FileStore, KeyringStore, SecretStore};
