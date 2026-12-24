use based_core::Secret;

use super::*;

impl ConnectionWizardPanel {
    pub fn editing_id(&self) -> Option<&ConnectionId> {
        self.session_id
            .as_ref()
            .filter(|id| can_edit_saved_connection(id))
    }

    pub(super) fn is_edit(&self) -> bool {
        self.editing_id().is_some()
    }

    pub(super) fn apply_config(
        &mut self,
        label: &str,
        config: &ConnectionConfig,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let engine = config.engine();
        self.engine.update(cx, |select, cx| {
            select.set_selected_value(&engine, window, cx);
        });
        set_field(&self.name, label, window, cx);
        match config {
            ConnectionConfig::Postgres(c) => {
                set_field(&self.host, &c.host, window, cx);
                set_field(&self.port, &c.port.to_string(), window, cx);
                set_field(&self.database, &c.database, window, cx);
                set_field(&self.username, &c.username, window, cx);
                set_field(&self.password, c.password.expose(), window, cx);
                self.ssl_enabled = ssl_toggle_enabled(c.ssl_mode);
                if self.ssl_enabled {
                    let mode = ssl_on_choice(c.ssl_mode);
                    self.ssl_mode.update(cx, |select, cx| {
                        select.set_selected_value(&mode, window, cx);
                    });
                }
                self.apply_ssh(c.ssh.as_ref(), window, cx);
            }
            ConnectionConfig::MongoDB(c) => {
                set_field(&self.mongo_uri, &c.uri, window, cx);
                set_field(
                    &self.mongo_database,
                    c.database.as_deref().unwrap_or(""),
                    window,
                    cx,
                );
            }
            ConnectionConfig::Redis(c) => {
                set_field(&self.redis_url, &c.url, window, cx);
            }
            ConnectionConfig::SQLite(c) => {
                set_field(&self.sqlite_path, &c.path.to_string_lossy(), window, cx);
                self.sqlite_read_only = c.read_only;
                self.sqlite_pragma = c.pragma;
            }
        }
    }

    pub(super) fn current_engine(&self, cx: &App) -> EngineKind {
        // The select always has a selection (it starts on the first choice).
        self.engine
            .read(cx)
            .selected_value()
            .copied()
            .unwrap_or(EngineKind::Postgres)
    }

    pub(super) fn apply_ssh(
        &mut self,
        ssh: Option<&SshTunnelConfig>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match ssh {
            Some(ssh) => {
                self.ssh_enabled = true;
                set_field(&self.ssh_host, &ssh.endpoint.host, window, cx);
                set_field(&self.ssh_port, &ssh.endpoint.port.to_string(), window, cx);
                set_field(&self.ssh_user, &ssh.endpoint.user, window, cx);
                set_field(
                    &self.ssh_key_path,
                    ssh.endpoint.key_path.as_deref().unwrap_or(""),
                    window,
                    cx,
                );
                set_field(
                    &self.ssh_key_passphrase,
                    ssh.key_passphrase.as_ref().map_or("", Secret::expose),
                    window,
                    cx,
                );
            }
            None => {
                self.ssh_enabled = false;
            }
        }
    }

    fn current_ssh(&self, checks: &mut FieldChecks, cx: &App) -> Option<SshTunnelConfig> {
        if !self.ssh_enabled {
            return None;
        }
        let key_path = self.ssh_key_path.read(cx).value().to_string();
        let key_passphrase = self.ssh_key_passphrase.read(cx).value().to_string();
        Some(SshTunnelConfig {
            endpoint: SshEndpoint {
                host: checks.required(
                    WizardField::SshHost,
                    &self.ssh_host.read(cx).value(),
                    "Enter the bastion host",
                ),
                port: checks.port(WizardField::SshPort, &self.ssh_port.read(cx).value(), 22),
                user: checks.required(
                    WizardField::SshUser,
                    &self.ssh_user.read(cx).value(),
                    "Enter the SSH user",
                ),
                key_path: nonempty_opt(&key_path),
            },
            key_passphrase: Some(Secret::new(key_passphrase)).filter(|p| !p.is_empty()),
        })
    }

    pub(super) fn current_ai(&self, cx: &App) -> ContextLevel {
        self.ai_select
            .read(cx)
            .selected_value()
            .copied()
            .unwrap_or_default()
    }

    pub(super) fn current_ssl_mode(&self, cx: &App) -> SslMode {
        let selected = self.ssl_mode.read(cx).selected_value().copied();
        ssl_mode_from_toggle(self.ssl_enabled, selected)
    }

    /// The engine fields as a config, or every field that stops it from being used.
    pub fn config(&self, cx: &App) -> Result<ConnectionConfig, Vec<FieldError>> {
        let mut checks = FieldChecks::default();
        let config = match self.current_engine(cx) {
            EngineKind::Postgres => ConnectionConfig::Postgres(PostgresConfig {
                host: checks.required(
                    WizardField::Host,
                    &self.host.read(cx).value(),
                    "Enter a host",
                ),
                port: checks.port(WizardField::Port, &self.port.read(cx).value(), 5432),
                database: self.database.read(cx).value().to_string(),
                username: self.username.read(cx).value().to_string(),
                password: Secret::new(self.password.read(cx).value().to_string()),
                ssl_mode: self.current_ssl_mode(cx),
                ssh: self.current_ssh(&mut checks, cx),
            }),
            EngineKind::MongoDB => {
                let database = self.mongo_database.read(cx).value().to_string();
                ConnectionConfig::MongoDB(MongoConfig {
                    uri: checks.required(
                        WizardField::MongoUri,
                        &self.mongo_uri.read(cx).value(),
                        "Enter a connection URI",
                    ),
                    database: nonempty_opt(&database),
                    auth_source: None,
                })
            }
            EngineKind::Redis => ConnectionConfig::Redis(RedisConfig {
                url: checks.required(
                    WizardField::RedisUrl,
                    &self.redis_url.read(cx).value(),
                    "Enter a connection URL",
                ),
            }),
            EngineKind::SQLite => ConnectionConfig::SQLite(SqliteConfig {
                path: PathBuf::from(checks.required(
                    WizardField::SqlitePath,
                    &self.sqlite_path.read(cx).value(),
                    "Choose a database file",
                )),
                read_only: self.sqlite_read_only,
                pragma: self.sqlite_pragma,
            }),
        };
        checks.finish(config)
    }

    /// The form as a connection: the Name field (or a name derived from the
    /// engine fields when it is blank), the config and the tags.
    ///
    /// `None` when a field is unusable; the status then says which.
    pub(super) fn checked_draft(&mut self, cx: &mut Context<Self>) -> Option<ConnectionDraft> {
        match self.config(cx) {
            Ok(config) => Some(ConnectionDraft {
                label: save_label_from_config(self.name.read(cx).value().as_ref(), &config),
                config,
                tags: self.tags.clone(),
            }),
            Err(errors) => {
                self.status = WizardStatus::Invalid(errors);
                cx.notify();
                None
            }
        }
    }

    /// After an edit, drop the errors it fixed.
    pub(super) fn recheck_fields(&mut self, cx: &mut Context<Self>) {
        if matches!(self.status, WizardStatus::Invalid(_)) {
            self.status = match self.config(cx) {
                Ok(_) => WizardStatus::Idle,
                Err(errors) => WizardStatus::Invalid(errors),
            };
            cx.notify();
        }
    }

    pub fn status(&self) -> &WizardStatus {
        &self.status
    }

    /// What is wrong with `field`, after an attempt it stopped.
    pub fn field_error(&self, field: WizardField) -> Option<&'static str> {
        match &self.status {
            WizardStatus::Invalid(errors) => {
                errors.iter().find(|e| e.field == field).map(|e| e.message)
            }
            _ => None,
        }
    }

    pub(super) fn apply_uri(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let uri = self.uri.read(cx).value().to_string();
        let Some(cfg) = parse_postgres_uri(&uri) else {
            self.status = WizardStatus::TestErr("Could not parse URI".into());
            return false;
        };
        set_field(&self.host, &cfg.host, window, cx);
        set_field(&self.port, &cfg.port.to_string(), window, cx);
        set_field(&self.database, &cfg.database, window, cx);
        set_field(&self.username, &cfg.username, window, cx);
        set_field(&self.password, cfg.password.expose(), window, cx);
        self.ssl_enabled = ssl_toggle_enabled(cfg.ssl_mode);
        if self.ssl_enabled {
            let mode = ssl_on_choice(cfg.ssl_mode);
            self.ssl_mode.update(cx, |select, cx| {
                select.set_selected_value(&mode, window, cx);
            });
        }
        self.status = WizardStatus::Idle;
        true
    }

    pub(super) fn open_import_url_dialog(&self, window: &mut Window, cx: &mut Context<Self>) {
        let uri = self.uri.clone();
        let panel = cx.entity().downgrade();
        let code_font = prefs::code_font_family(cx);
        window.open_dialog(cx, move |dialog, _, _| {
            let uri = uri.clone();
            let panel = panel.clone();
            dialog
                .title("Import from URL")
                .child(
                    Input::new(&uri)
                        .content_type(InputContentType::Url)
                        .cleanable(true)
                        .aria_label("Connection URI")
                        .font_family(code_font.clone())
                        .w_full(),
                )
                .footer(
                    DialogFooter::new()
                        .child(
                            DialogClose::new()
                                .child(Button::new("import-url-cancel").outline().label("Cancel")),
                        )
                        .child(
                            DialogAction::new()
                                .child(Button::new("import-url-apply").primary().label("Apply")),
                        ),
                )
                .on_ok(move |_, window, cx| {
                    let mut applied = false;
                    let _ = panel.update(cx, |panel, cx| {
                        applied = panel.apply_uri(window, cx);
                        cx.notify();
                    });
                    if !applied {
                        window.push_notification(
                            Notification::error("Could not parse URI").title("Import from URL"),
                            cx,
                        );
                    }
                    applied
                })
        });
    }

    pub(super) fn add_tag_from_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let raw = self.tag_input.read(cx).value().to_string();
        if add_wizard_tag(&mut self.tags, &raw) {
            set_field(&self.tag_input, "", window, cx);
        }
    }
}

pub(super) fn nonempty_opt(s: &str) -> Option<String> {
    let t = s.trim();
    if t.is_empty() {
        None
    } else {
        Some(t.to_string())
    }
}
