//! Pure helpers for the unified New connection form.

use std::path::Path;

use based_core::ContextLevel;

use crate::connection::{ConnectionConfig, ConnectionId, ConnectionOrigin};
use crate::postgres::SslMode;

/// Where a blank Name field should take its save label from.
#[derive(Debug, Clone, Copy)]
pub enum SaveLabelSource<'a> {
    Postgres {
        host: &'a str,
        database: &'a str,
    },
    Mongo {
        uri: &'a str,
        database: Option<&'a str>,
    },
    Sqlite {
        path: &'a str,
    },
    Redis {
        url: &'a str,
    },
}

/// Name used when saving. Typed text wins; otherwise host / file stem, never an engine word.
pub fn wizard_save_label(name: &str, source: SaveLabelSource<'_>) -> String {
    let name = name.trim();
    if !name.is_empty() {
        return name.to_string();
    }
    match source {
        SaveLabelSource::Postgres { host, database } => first_nonempty(&[host, database]),
        SaveLabelSource::Mongo { uri, database } => {
            let host = mongo_host(uri);
            first_nonempty(&[host.as_deref().unwrap_or(""), database.unwrap_or("")])
        }
        SaveLabelSource::Sqlite { path } => sqlite_stem(path),
        SaveLabelSource::Redis { url } => {
            first_nonempty(&[mongo_host(url).as_deref().unwrap_or("")])
        }
    }
}

pub fn save_label_from_config(name: &str, config: &ConnectionConfig) -> String {
    match config {
        ConnectionConfig::Postgres(c) => wizard_save_label(
            name,
            SaveLabelSource::Postgres {
                host: &c.host,
                database: &c.database,
            },
        ),
        ConnectionConfig::MongoDB(c) => wizard_save_label(
            name,
            SaveLabelSource::Mongo {
                uri: &c.uri,
                database: c.database.as_deref(),
            },
        ),
        ConnectionConfig::Redis(c) => {
            wizard_save_label(name, SaveLabelSource::Redis { url: &c.url })
        }
        ConnectionConfig::SQLite(c) => wizard_save_label(
            name,
            SaveLabelSource::Sqlite {
                path: &c.path.to_string_lossy(),
            },
        ),
    }
}

/// SSL off → Disable. On with no/loose mode → Require; keep verify-ca / verify-full.
/// The SSL select's value for a mode with TLS on: verify modes as themselves,
/// everything else (`prefer`, `require`) as `require`.
/// A form field that can stop Test, Connect and Save.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WizardField {
    Host,
    Port,
    SshHost,
    SshPort,
    SshUser,
    MongoUri,
    RedisUrl,
    SqlitePath,
}

impl WizardField {
    pub const ALL: [Self; 8] = [
        Self::Host,
        Self::Port,
        Self::SshHost,
        Self::SshPort,
        Self::SshUser,
        Self::MongoUri,
        Self::RedisUrl,
        Self::SqlitePath,
    ];
}

/// Why a field can't be used, shown under it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FieldError {
    pub field: WizardField,
    pub message: &'static str,
}

/// Reads form fields and collects what is wrong with them, so one attempt shows
/// every problem.
#[derive(Default)]
pub struct FieldChecks(Vec<FieldError>);

impl FieldChecks {
    /// The text as typed; an error when it is blank.
    pub fn required(&mut self, field: WizardField, text: &str, message: &'static str) -> String {
        if text.trim().is_empty() {
            self.0.push(FieldError { field, message });
        }
        text.to_string()
    }

    /// A port number. Blank means `default`, which the field shows as its placeholder;
    /// anything else that isn't a port is an error, never the default.
    pub fn port(&mut self, field: WizardField, text: &str, default: u16) -> u16 {
        let text = text.trim();
        if text.is_empty() {
            return default;
        }
        match text.parse() {
            Ok(port) if port != 0 => port,
            _ => {
                self.0.push(FieldError {
                    field,
                    message: "Use 1–65535",
                });
                default
            }
        }
    }

    /// `value` when every check passed.
    pub fn finish<T>(self, value: T) -> Result<T, Vec<FieldError>> {
        if self.0.is_empty() {
            Ok(value)
        } else {
            Err(self.0)
        }
    }
}

pub fn ssl_on_choice(mode: SslMode) -> SslMode {
    match mode {
        SslMode::VerifyCa | SslMode::VerifyFull => mode,
        _ => SslMode::Require,
    }
}

pub fn ssl_mode_from_toggle(enabled: bool, selected: Option<SslMode>) -> SslMode {
    if !enabled {
        return SslMode::Disable;
    }
    match selected {
        Some(SslMode::VerifyCa) => SslMode::VerifyCa,
        Some(SslMode::VerifyFull) => SslMode::VerifyFull,
        _ => SslMode::Require,
    }
}

pub fn ssl_toggle_enabled(mode: SslMode) -> bool {
    !matches!(mode, SslMode::Disable)
}

pub const AI_CHOICES: &[(ContextLevel, &str)] = &[
    (ContextLevel::Off, "Off"),
    (ContextLevel::Schema, "Schema only"),
    (ContextLevel::SchemaRows, "Schema and sample rows"),
];

/// Reuse a saved id; otherwise mint an ephemeral live session id.
pub fn wizard_session_id(saved_id: Option<&ConnectionId>, unsaved_key: &str) -> ConnectionId {
    saved_id
        .cloned()
        .unwrap_or_else(|| ConnectionId::unsaved(unsaved_key))
}

pub fn saved_id_for_destination(origin: ConnectionOrigin, relative_id: &str) -> ConnectionId {
    match origin {
        ConnectionOrigin::Personal => ConnectionId::personal(relative_id),
        ConnectionOrigin::Project => ConnectionId::project(&relative_id.into()),
    }
}

/// File stem under `connections/` for a saved project or personal id.
pub fn relative_id_for_saved(id: &ConnectionId) -> Option<&str> {
    (!id.is_ephemeral()).then(|| id.key())
}

pub fn can_edit_saved_connection(id: &ConnectionId) -> bool {
    relative_id_for_saved(id).is_some()
}

/// Whether Save should close and reopen the live session.
pub fn should_reconnect_after_save(
    was_connected: bool,
    old: &ConnectionConfig,
    new: &ConnectionConfig,
) -> bool {
    was_connected && open_params_changed(old, new)
}

/// Open parameters only — label is display metadata.
pub fn open_params_changed(old: &ConnectionConfig, new: &ConnectionConfig) -> bool {
    match (old, new) {
        (ConnectionConfig::Postgres(a), ConnectionConfig::Postgres(b)) => {
            a.host != b.host
                || a.port != b.port
                || a.database != b.database
                || a.username != b.username
                || a.password != b.password
                || ssl_mode_key(a.ssl_mode) != ssl_mode_key(b.ssl_mode)
                || a.ssh != b.ssh
        }
        (ConnectionConfig::MongoDB(a), ConnectionConfig::MongoDB(b)) => {
            a.uri != b.uri || a.database != b.database || a.auth_source != b.auth_source
        }
        (ConnectionConfig::Redis(a), ConnectionConfig::Redis(b)) => a.url != b.url,
        (ConnectionConfig::SQLite(a), ConnectionConfig::SQLite(b)) => {
            a.path != b.path || a.read_only != b.read_only
        }
        _ => true,
    }
}

fn ssl_mode_key(mode: SslMode) -> u8 {
    match mode {
        SslMode::Disable => 0,
        SslMode::Prefer => 1,
        SslMode::Require => 2,
        SslMode::VerifyCa => 3,
        SslMode::VerifyFull => 4,
    }
}

/// Add a trimmed tag. Empty and duplicate names are ignored (case-sensitive).
pub fn add_wizard_tag(tags: &mut Vec<String>, raw: &str) -> bool {
    let tag = raw.trim();
    if tag.is_empty() || tags.iter().any(|existing| existing == tag) {
        return false;
    }
    tags.push(tag.to_string());
    true
}

pub fn remove_wizard_tag(tags: &mut Vec<String>, tag: &str) {
    tags.retain(|existing| existing != tag);
}

fn first_nonempty(parts: &[&str]) -> String {
    parts
        .iter()
        .map(|s| s.trim())
        .find(|s| !s.is_empty())
        .unwrap_or("connection")
        .to_string()
}

fn mongo_host(uri: &str) -> Option<String> {
    let rest = uri.split_once("://").map(|(_, r)| r).unwrap_or(uri).trim();
    if rest.is_empty() {
        return None;
    }
    let after_at = rest.split_once('@').map(|(_, h)| h).unwrap_or(rest);
    let host = after_at.split(['/', '?', ',']).next().unwrap_or(after_at);
    let host = host.rsplit_once(':').map(|(h, _)| h).unwrap_or(host).trim();
    if host.is_empty() {
        None
    } else {
        Some(host.to_string())
    }
}

fn sqlite_stem(path: &str) -> String {
    Path::new(path)
        .file_stem()
        .and_then(|s| s.to_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("connection")
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::postgres::PostgresConfig;
    use crate::sqlite::SqliteConfig;
    use based_core::SshEndpoint;
    use std::path::PathBuf;

    #[test]
    fn save_label_prefers_typed_name() {
        let label = wizard_save_label(
            "  Analytics  ",
            SaveLabelSource::Postgres {
                host: "db.example",
                database: "postgres",
            },
        );
        assert_eq!(label, "Analytics");
    }

    #[test]
    fn empty_name_uses_postgres_host_not_engine_word() {
        let label = wizard_save_label(
            "",
            SaveLabelSource::Postgres {
                host: "db.example",
                database: "postgres",
            },
        );
        assert_eq!(label, "db.example");
        assert_ne!(label, "PostgreSQL");
    }

    #[test]
    fn empty_name_and_host_uses_database() {
        let label = wizard_save_label(
            "   ",
            SaveLabelSource::Postgres {
                host: "",
                database: "analytics",
            },
        );
        assert_eq!(label, "analytics");
    }

    #[test]
    fn empty_postgres_fields_fall_back_to_connection() {
        let label = wizard_save_label(
            "",
            SaveLabelSource::Postgres {
                host: "",
                database: "",
            },
        );
        assert_eq!(label, "connection");
    }

    #[test]
    fn empty_name_uses_sqlite_file_stem() {
        let label = wizard_save_label(
            "",
            SaveLabelSource::Sqlite {
                path: "/tmp/northwind.db",
            },
        );
        assert_eq!(label, "northwind");
    }

    #[test]
    fn empty_name_uses_mongo_host_from_uri() {
        let label = wizard_save_label(
            "",
            SaveLabelSource::Mongo {
                uri: "mongodb://alice:s3cret@cluster.example:27017/app",
                database: Some("app"),
            },
        );
        assert_eq!(label, "cluster.example");
    }

    #[test]
    fn save_label_from_config_uses_sqlite_path() {
        let config = ConnectionConfig::SQLite(SqliteConfig {
            path: PathBuf::from("/data/shop.sqlite"),
            read_only: false,
            pragma: None,
        });
        assert_eq!(save_label_from_config("", &config), "shop");
    }

    #[test]
    fn ssl_select_shows_prefer_as_require() {
        assert_eq!(ssl_on_choice(SslMode::Prefer), SslMode::Require);
        assert_eq!(ssl_on_choice(SslMode::VerifyFull), SslMode::VerifyFull);
    }

    #[test]
    fn ssl_toggle_off_is_disable() {
        assert!(matches!(
            ssl_mode_from_toggle(false, Some(SslMode::Require)),
            SslMode::Disable
        ));
        assert!(!ssl_toggle_enabled(SslMode::Disable));
    }

    #[test]
    fn ssl_toggle_on_defaults_to_require() {
        assert!(matches!(ssl_mode_from_toggle(true, None), SslMode::Require));
        assert!(matches!(
            ssl_mode_from_toggle(true, Some(SslMode::Prefer)),
            SslMode::Require
        ));
        assert!(ssl_toggle_enabled(SslMode::Require));
        assert!(ssl_toggle_enabled(SslMode::Prefer));
    }

    #[test]
    fn ssl_toggle_on_keeps_verify_modes() {
        assert!(matches!(
            ssl_mode_from_toggle(true, Some(SslMode::VerifyCa)),
            SslMode::VerifyCa
        ));
        assert!(matches!(
            ssl_mode_from_toggle(true, Some(SslMode::VerifyFull)),
            SslMode::VerifyFull
        ));
    }

    #[test]
    fn session_id_reuses_saved_and_mints_unsaved() {
        let saved = ConnectionId::personal("analytics");
        assert_eq!(wizard_session_id(Some(&saved), "ignored"), saved);
        let unsaved = wizard_session_id(None, "aabbccdd");
        assert!(unsaved.is_unsaved());
        assert_eq!(unsaved.to_string(), "unsaved:aabbccdd");
    }

    #[test]
    fn saved_id_matches_destination_origin() {
        assert_eq!(
            saved_id_for_destination(ConnectionOrigin::Personal, "analytics").to_string(),
            "user:analytics"
        );
        assert_eq!(
            saved_id_for_destination(ConnectionOrigin::Project, "local/pg").to_string(),
            "local/pg"
        );
    }

    #[test]
    fn add_wizard_tag_trims_and_skips_empty_or_duplicate() {
        let mut tags = Vec::new();
        assert!(add_wizard_tag(&mut tags, "  local  "));
        assert_eq!(tags, vec!["local"]);
        assert!(!add_wizard_tag(&mut tags, "local"));
        assert!(!add_wizard_tag(&mut tags, "   "));
        assert!(add_wizard_tag(&mut tags, "dev"));
        assert_eq!(tags, vec!["local", "dev"]);
    }

    #[test]
    fn remove_wizard_tag_drops_matching_name() {
        let mut tags = vec!["local".into(), "dev".into()];
        remove_wizard_tag(&mut tags, "local");
        assert_eq!(tags, vec!["dev"]);
        remove_wizard_tag(&mut tags, "missing");
        assert_eq!(tags, vec!["dev"]);
    }

    fn pg(host: &str) -> ConnectionConfig {
        ConnectionConfig::Postgres(PostgresConfig {
            host: host.into(),
            port: 5432,
            database: "postgres".into(),
            username: "postgres".into(),
            password: "s3cret".into(),
            ssl_mode: SslMode::Disable,
            ssh: None,
        })
    }

    #[test]
    fn relative_id_strips_user_prefix_and_skips_ephemeral() {
        assert_eq!(
            relative_id_for_saved(&ConnectionId::parse("local/pg")),
            Some("local/pg")
        );
        assert_eq!(
            relative_id_for_saved(&ConnectionId::personal("analytics")),
            Some("analytics")
        );
        assert_eq!(relative_id_for_saved(&ConnectionId::unsaved("aabb")), None);
        assert!(!can_edit_saved_connection(&ConnectionId::unsaved("aabb")));
        assert!(can_edit_saved_connection(&ConnectionId::personal(
            "analytics"
        )));
        assert!(can_edit_saved_connection(&ConnectionId::parse("northwind")));
    }

    #[test]
    fn open_params_detect_host_change() {
        let old = pg("localhost");
        let new = pg("db.example");
        assert!(open_params_changed(&old, &new));
        assert!(should_reconnect_after_save(true, &old, &new));
        assert!(!should_reconnect_after_save(false, &old, &new));
    }

    #[test]
    fn open_params_detect_ssh_change() {
        let old = pg("mydb.internal");
        let mut new = pg("mydb.internal");
        if let ConnectionConfig::Postgres(c) = &mut new {
            c.ssh = Some(based_core::SshTunnelConfig {
                endpoint: SshEndpoint {
                    host: "bastion.example.com".into(),
                    port: 22,
                    user: "ec2-user".into(),
                    key_path: None,
                },
                key_passphrase: None,
            });
        }
        assert!(open_params_changed(&old, &new));
    }

    #[test]
    fn field_checks_collect_every_problem() {
        let mut checks = FieldChecks::default();
        assert_eq!(checks.port(WizardField::Port, " 6543 ", 5432), 6543);
        assert_eq!(checks.port(WizardField::SshPort, "", 22), 22);
        assert_eq!(checks.finish(()), Ok(()));

        let mut checks = FieldChecks::default();
        checks.required(WizardField::Host, "  ", "Enter a host");
        checks.port(WizardField::Port, "543x", 5432);
        checks.port(WizardField::SshPort, "70000", 22);
        let fields: Vec<_> = checks
            .finish(())
            .unwrap_err()
            .iter()
            .map(|e| e.field)
            .collect();
        assert_eq!(
            fields,
            [WizardField::Host, WizardField::Port, WizardField::SshPort]
        );
    }
}
