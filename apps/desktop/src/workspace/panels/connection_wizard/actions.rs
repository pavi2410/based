use super::*;

impl ConnectionWizardPanel {
    pub(super) fn test_connection(&mut self, cx: &mut Context<Self>) {
        let Some(ConnectionDraft { config, .. }) = self.checked_draft(cx) else {
            return;
        };
        let task = match &config {
            ConnectionConfig::Postgres(cfg) => PgConnection::test(cfg, cx),
            ConnectionConfig::MongoDB(cfg) => MongoConnection::test(cfg, cx),
            ConnectionConfig::SQLite(cfg) => SqliteConnection::test(cfg, cx),
            ConnectionConfig::Redis(cfg) => RedisConnection::test(cfg, cx),
        };
        // Owned by the status: any status change drops it and cancels the test.
        self.status = WizardStatus::Testing(cx.spawn(async move |this, cx| {
            let result = task.await;
            cx.update(|cx| apply_test_result(this, result, cx));
        }));
        cx.notify();
    }

    pub(super) fn connect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(draft) = self.checked_draft(cx) else {
            return;
        };
        self.status = WizardStatus::Connecting;
        let key = Uuid::new_v4().to_string();
        let session_id = wizard_session_id(self.session_id.as_ref(), &key);
        self.session_id = Some(session_id.clone());
        let task = open_connection(draft.config.clone(), cx);
        let panel_id = cx.entity_id();
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = cx.update(|_window, cx| match result {
                Ok(opened) => {
                    if let Some(ws) = Workspaces::for_panel(panel_id, cx) {
                        ws.update(cx, |workspace, cx| {
                            workspace.attach_wizard_session(draft, opened, session_id, true, cx);
                        });
                        let _ = this.update(cx, |panel, cx| {
                            panel.status = WizardStatus::ConnectOk;
                            cx.notify();
                        });
                    } else {
                        drop_opened(opened);
                        let _ = this.update(cx, |panel, cx| {
                            panel.status = WizardStatus::ConnectErr("Workspace is not open".into());
                            cx.notify();
                        });
                    }
                }
                Err(e) => {
                    let _ = this.update(cx, |panel, cx| {
                        panel.status = WizardStatus::ConnectErr(e.display_message());
                        cx.notify();
                    });
                }
            });
        })
        .detach();
    }

    pub(super) fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(draft) = self.checked_draft(cx) else {
            return;
        };
        let destination = match resolve_wizard_destination(
            Workspaces::project_for_panel(cx.entity_id(), cx).is_some_and(|p| p.is_open()),
            self.destination,
        ) {
            Ok(dest) => dest,
            Err(msg) => {
                self.status = WizardStatus::SaveErr(msg);
                cx.notify();
                return;
            }
        };
        let Some(ws) = Workspaces::for_panel(cx.entity_id(), cx) else {
            self.status = WizardStatus::SaveErr("Workspace is not open".into());
            cx.notify();
            return;
        };
        self.status = WizardStatus::Saving;
        let label = draft.label.clone();
        let session_id = self.session_id.clone();
        let result = ws.update(cx, |workspace, cx| {
            workspace.save_wizard_connection(
                draft.clone(),
                destination,
                session_id,
                self.current_ai(cx),
                cx,
            )
        });
        match result {
            Ok((id, reconnect)) => {
                self.session_id = Some(id);
                self.tab_label = label.into();
                if reconnect {
                    self.reconnect_saved(draft, window, cx);
                } else {
                    self.status = WizardStatus::Saved;
                }
            }
            Err(msg) => self.status = WizardStatus::SaveErr(msg),
        }
        cx.notify();
    }

    fn reconnect_saved(
        &mut self,
        draft: ConnectionDraft,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(session_id) = self.session_id.clone() else {
            self.status = WizardStatus::Saved;
            return;
        };
        self.status = WizardStatus::Connecting;
        let task = open_connection(draft.config.clone(), cx);
        let panel_id = cx.entity_id();
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = cx.update(|_window, cx| match result {
                Ok(opened) => {
                    if let Some(ws) = Workspaces::for_panel(panel_id, cx) {
                        ws.update(cx, |workspace, cx| {
                            workspace.attach_wizard_session(draft, opened, session_id, false, cx);
                        });
                        let _ = this.update(cx, |panel, cx| {
                            panel.status = WizardStatus::Saved;
                            cx.notify();
                        });
                    } else {
                        drop_opened(opened);
                        let _ = this.update(cx, |panel, cx| {
                            panel.status = WizardStatus::SaveErr("Workspace is not open".into());
                            cx.notify();
                        });
                    }
                }
                Err(e) => {
                    let msg = e.display_message();
                    if let Some(ws) = Workspaces::for_panel(panel_id, cx) {
                        ws.update(cx, |workspace, cx| {
                            workspace.fail_reconnect(&session_id, e, cx);
                        });
                    }
                    let _ = this.update(cx, |panel, cx| {
                        panel.status =
                            WizardStatus::SaveErr(format!("Saved, but reconnect failed: {msg}"));
                        cx.notify();
                    });
                }
            });
        })
        .detach();
    }

    pub(super) fn browse_sqlite(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let path_field = self.sqlite_path.clone();
        cx.spawn_in(window, async move |this, cx| {
            let picked = db::run_infallible(cx, async {
                spawn_blocking(|| {
                    rfd::FileDialog::new()
                        .set_title("Choose SQLite database")
                        .add_filter("SQLite", &["db", "db3", "sqlite", "sqlite3"])
                        .pick_file()
                })
                .await
                .ok()
                .flatten()
            })
            .await
            .ok()
            .flatten();

            let Some(path) = picked else {
                return;
            };
            let _ = cx.update(|window, cx| {
                this.update(cx, |panel, cx| {
                    set_field(&path_field, &path.display().to_string(), window, cx);
                    panel.status = WizardStatus::Idle;
                    cx.notify();
                })
            });
        })
        .detach();
    }

    pub(super) fn browse_ssh_key(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let path_field = self.ssh_key_path.clone();
        cx.spawn_in(window, async move |this, cx| {
            let picked = db::run_infallible(cx, async {
                spawn_blocking(|| {
                    rfd::FileDialog::new()
                        .set_title("Choose SSH private key")
                        .pick_file()
                })
                .await
                .ok()
                .flatten()
            })
            .await
            .ok()
            .flatten();

            let Some(path) = picked else {
                return;
            };
            let _ = cx.update(|window, cx| {
                this.update(cx, |panel, cx| {
                    set_field(&path_field, &path.display().to_string(), window, cx);
                    panel.status = WizardStatus::Idle;
                    cx.notify();
                })
            });
        })
        .detach();
    }

    pub(super) fn busy(&self) -> bool {
        matches!(
            self.status,
            WizardStatus::Testing(_) | WizardStatus::Connecting | WizardStatus::Saving
        )
    }
}

pub(super) fn apply_test_result(
    this: gpui_kit::WeakEntity<ConnectionWizardPanel>,
    result: Result<TestReport, ConnectError>,
    cx: &mut App,
) {
    let _ = this.update(cx, |panel, cx| {
        panel.status = match result {
            Ok(report) => WizardStatus::TestOk {
                latency_ms: report.latency_ms,
                detail: report.server_version.or(report.message).unwrap_or_default(),
            },
            Err(e) => WizardStatus::TestErr(e.display_message()),
        };
        cx.notify();
    });
}

pub(super) fn drop_opened(opened: OpenedConnection) {
    match opened {
        OpenedConnection::Postgres(conn) => db::close_pg_pool(conn.pool),
        OpenedConnection::Sqlite(conn) => db::close_sqlite_pool(conn.pool),
        OpenedConnection::MongoDB(_) | OpenedConnection::Redis(_) => {}
    }
}
