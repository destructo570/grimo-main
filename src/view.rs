//! View built from `rune-kit` design-system components on the OpenCode theme.
//! Under `rune dev`, edits to function bodies in this file patch live without restarting.

use std::borrow::Cow;
use std::collections::BTreeMap;

use rune::{Align, Cx, El, Icon, KeyEvent, Side, TextStyle, Tx, col, el, icon, row, text};
use rune_kit::shell::{TabItem, TabOrientation};
use rune_kit::{
    Button, ButtonVariant, Cell, CodeEditor, ControlSize, Dialog, Divider, Field, GraphNode,
    IconButton, IconButtonVariant, NodeGraph, NodeRenderCtx, Select, Sidebar, SidebarRow,
    Spinner, Switch, Table, TableColumn, TableStyle, TabStrip, TextField, TextInput, Tree,
    TreeItem, TreeStyle,
};
use rune_theme_opencode::icons;

use crate::export::ExportFormat;
use crate::import;
use crate::model::{
    BrowsePage, BrowseState, CatalogState, ColumnEntry, ConnectionConfig, ConnectionState,
    EditAction, QueryResult, QueryState, SqlValue, Tunnel,
};
use crate::{
    CompletionState, ExportSource, ExportStatus, ImportMenu, ImportStatus, SchemaNode,
    SchemaNodeKind, State,
};

pub fn view(s: &State, cx: &mut Cx<State>) -> El {
    let k = rune_theme_opencode::kit(cx.system_dark());
    let mut layer: Vec<El> = Vec::new();

    let connection_state_dot = |conn: &ConnectionState| -> El {
        match conn {
            ConnectionState::Connecting => el()
                .size(14.0, 14.0)
                .center()
                .a11y_hidden()
                .child(Spinner::new().essential(true).build(k)),
            _ => {
                let color = match conn {
                    ConnectionState::Connected(_) => k.c.success.fg,
                    ConnectionState::Failed(_) => k.c.danger.fg,
                    ConnectionState::Connecting => k.c.text_muted,
                    ConnectionState::Disconnected => k.c.text_muted,
                };
                el()
                    .size(8.0, 8.0)
                    .radius(4.0)
                    .fill(color)
                    .a11y_hidden()
            }
        }
    };

    let active_config = || -> Option<&ConnectionConfig> {
        match &s.conn {
            ConnectionState::Connected(info) => Some(&info.config),
            _ => s
                .selected
                .and_then(|id| s.conns.iter().find(|config| config.id == id)),
        }
    };

    let connection_hue = |id: u64| match id % 5 {
        0 => k.c.info.fg,
        1 => k.c.success.fg,
        2 => k.c.warning.fg,
        3 => k.c.danger.fg,
        _ => k.c.bg_accent,
    };

    let filter_query = s.sidebar_filter.text.trim().to_lowercase();
    let matches_filter = |config: &ConnectionConfig| -> bool {
        if filter_query.is_empty() {
            return true;
        }
        config.name.to_lowercase().contains(&filter_query)
            || config.host.to_lowercase().contains(&filter_query)
            || config.port.to_string().contains(&filter_query)
            || config.database.to_lowercase().contains(&filter_query)
            || config
                .group
                .as_deref()
                .is_some_and(|group| group.to_lowercase().contains(&filter_query))
    };

    let conn_row = |config: &ConnectionConfig| {
        let id = config.id;
        let selected = s.selected == Some(id);
        let subtitle = match &config.tunnel {
            Some(Tunnel::Ssh { host, .. }) => {
                format!(
                    "{}:{}/{} via {}",
                    config.host, config.port, config.database, host
                )
            }
            None => format!("{}:{}/{}", config.host, config.port, config.database),
        };
        SidebarRow::new(config.name.clone())
            .avatar(
                el()
                    .size(3.0, 26.0)
                    .offset(-5.0, 0.0)
                    .radius(1.5)
                    .fill(connection_hue(id.0))
                    .a11y_hidden(),
            )
            .subtitle(subtitle)
            .badge("postgresql")
            .selected(selected)
            .height(40.0)
            .subtitle_color(if selected {
                k.c.text_muted
            } else {
                k.c.text_faint
            })
            .on_select(move |s: &mut State, _: &mut Tx| s.selected = Some(id))
            .build(k)
            .key(format!("conn-{}", id.0))
    };

    let mut connection_actions = row()
        .key("connections-toolbar")
        .gap(0.0)
        .center_y()
        .child(
            IconButton::new(&icons::ENTER)
                .variant(IconButtonVariant::GhostMuted)
                .control_size(ControlSize::Regular)
                .label("Connect")
                .disabled(!crate::can_connect(s))
                .on_press(|s: &mut State| crate::request_connect_selected(s))
                .build(k)
                .key("connect"),
        );
    if matches!(s.conn, ConnectionState::Connected(_)) {
        connection_actions = connection_actions.child(
            IconButton::new(&icons::CIRCLE_BAN_SIGN)
                .variant(IconButtonVariant::GhostMuted)
                .control_size(ControlSize::Regular)
                .label("Disconnect")
                .on_press(|s: &mut State| crate::request_disconnect(s))
                .build(k)
                .key("disconnect"),
        );
    }
    if crate::can_connect(s) {
        connection_actions = connection_actions
            .child(
                IconButton::new(&icons::PENCIL_LINE)
                    .variant(IconButtonVariant::GhostMuted)
                    .control_size(ControlSize::Regular)
                    .label("Edit")
                    .on_press(|s: &mut State| crate::open_edit_dialog(s))
                    .build(k)
                    .key("edit-connection"),
            )
            .child(
                IconButton::new(&icons::TRASH)
                    .variant(IconButtonVariant::GhostDanger)
                    .control_size(ControlSize::Regular)
                    .label("Delete")
                    .on_press(|s: &mut State| crate::delete_selected(s))
                    .build(k)
                    .key("delete-connection"),
            );
    }

    let section_header =
        |title: &str, label: &str, count: usize, actions: Option<El>| -> El {
            let mut head = row()
                .key("section-header")
                .w_full()
                .h(30.0)
                .px(12.0)
                .gap(6.0)
                .center_y()
                .child(
                    text(title.to_uppercase())
                        .font(TextStyle {
                            weight: 620.0,
                            ..k.ty.text_xsmall_medium
                        })
                        .color(k.c.text_base)
                        .a11y_hidden(),
                )
                .child(
                    row()
                        .key("count")
                        .h(18.0)
                        .px(6.0)
                        .radius(9.0)
                        .fill(k.c.layer_02)
                        .center()
                        .a11y_hidden()
                        .child(
                            text(count.to_string())
                                .font(k.ty.small_medium)
                                .color(k.c.text_muted),
                        ),
                )
                .child(el().grow(1.0).a11y_hidden());
            if let Some(actions) = actions {
                head = head.child(actions);
            }
            head.role("heading")
                .label(label.to_owned())
                .description(format!("{count} items"))
        };

    let ungrouped: Vec<&ConnectionConfig> = s
        .conns
        .iter()
        .filter(|config| config.group.is_none() && matches_filter(config))
        .collect();
    let mut groups: BTreeMap<&str, Vec<&ConnectionConfig>> = BTreeMap::new();
    for config in &s.conns {
        if let Some(group) = config.group.as_deref() {
            groups.entry(group).or_default().push(config);
        }
    }
    let mut saved = col()
        .key("saved-connections")
        .role("group")
        .label("Saved connections")
        .w_full()
        .child(section_header(
            "Saved",
            "Saved connections",
            ungrouped.len(),
            Some(connection_actions),
        ));
    for config in &ungrouped {
        saved = saved.child(conn_row(config));
    }
    let mut conn_sections = vec![saved];
    for (index, (group, conns)) in groups.iter().enumerate() {
        let visible: Vec<&ConnectionConfig> = conns
            .iter()
            .copied()
            .filter(|config| matches_filter(config))
            .collect();
        let mut section = col()
            .key(format!("saved-connections-group-{index}"))
            .role("group")
            .label((*group).to_owned())
            .w_full()
            .child(section_header(group, group, visible.len(), None));
        for config in visible {
            section = section.child(conn_row(config));
        }
        conn_sections.push(section);
    }

    let catalog_ready = matches!(s.conn, ConnectionState::Connected(_))
        && matches!(s.catalog, CatalogState::Loaded(_));

    let app_bar = col()
        .key("app-bar")
        .w_full()
        .h(44.0)
        .fill(k.c.layer_01)
        .border_sides([0.0, 0.0, 1.0, 0.0], k.c.border_muted)
        .child(
            row()
                .w_full()
                .h_full()
                .px(12.0)
                .gap(10.0)
                .center_y()
                .child(
                    row()
                        .key("appbar-connection")
                        .h(28.0)
                        .px(8.0)
                        .gap(6.0)
                        .center_y()
                        .radius(k.radius.md)
                        .fill(k.c.layer_02)
                        .border(1.0, k.c.border_muted)
                        .child(connection_state_dot(&s.conn))
                        .child(
                            text(
                                active_config()
                                    .map(|config| config.name.clone())
                                    .unwrap_or_else(|| "No connection".into()),
                            )
                            .font(k.ty.ui_medium)
                            .color(k.c.text_base)
                            .nowrap(),
                        )
                        .children(active_config().map(|config| {
                            text(format!("{}:{}", config.host, config.port))
                                .font(k.ty.mono)
                                .color(k.c.text_muted)
                                .truncate()
                                .shrink()
                                .min_w(0.0)
                        })),
                )
                .child(el().grow(1.0))
                .child(
                    Button::new("ERD")
                        .variant(ButtonVariant::Ghost)
                        .control_size(ControlSize::Regular)
                        .icon(&icons::OUTLINE_WORKTREE)
                        .disabled(!catalog_ready)
                        .pressed(s.erd_open)
                        .on_press(|s: &mut State| crate::open_erd(s))
                        .build(k)
                        .key("open-erd"),
                ),
        );

    let schema_body = if matches!(s.conn, ConnectionState::Connected(_)) {
        let object_count = match &s.catalog {
            CatalogState::Loaded(snapshot) => snapshot
                .catalog
                .iter()
                .map(|schema| schema.tables.len())
                .sum(),
            _ => 0,
        };
        let mut schema = col()
            .key("schema-section")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .child(
                section_header("Schema", "Schema", object_count, None).key("schema-header"),
            );
        match &s.catalog {
            CatalogState::Loaded(_) => {
                let mut style = TreeStyle::from_kit(&k);
                style.row_height = 32.0;
                style.indent = 16.0;
                style.padding = 12.0;
                style.guides = true;
                style.guide = k.c.border_muted;
                style.selected = k.c.pressed;
                let tree = Tree::new(
                    |s: &State| &s.schema_tree,
                    |s: &mut State| &mut s.schema_tree,
                    |node: &SchemaNode| node.label.as_str(),
                )
                .name("Schema")
                .style(style)
                .row(|node, _| {
                    let icon = match node.kind {
                        SchemaNodeKind::Schema => &icons::FOLDER,
                        SchemaNodeKind::Table => &icons::UNIFIED,
                        SchemaNodeKind::View => &icons::FILE_DOCUMENT,
                    };
                    TreeItem::new(node.label.clone()).icon(icon)
                })
                .on_select(|s: &mut State, id: &str, _: &mut Tx| {
                    let target = {
                        let CatalogState::Loaded(snapshot) = &s.catalog else {
                            return;
                        };
                        let catalog = &snapshot.catalog;
                        catalog
                            .iter()
                            .flat_map(|schema| {
                                schema.tables.iter().map(move |table| (schema, table))
                            })
                            .find(|(schema, table)| {
                                format!("object:{}:{}", schema.name, table.name) == id
                            })
                            .map(|(schema, table)| crate::model::BrowseTarget {
                                schema: schema.name.clone(),
                                name: table.name.clone(),
                            })
                    };
                    if let Some(target) = target {
                        crate::open_browse(s, target, 0);
                    }
                })
                .build(s, &k)
                .grow(1.0)
                .min_h(0.0);
                schema = schema.child(tree);
            }
            CatalogState::Loading => {
                schema = schema.child(
                    row()
                        .key("schema-loading")
                        .w_full()
                        .px(12.0)
                        .py(6.0)
                        .gap(8.0)
                        .center_y()
                        .child(Spinner::new().essential(true).build(k))
                        .child(
                            text("Loading schema…")
                                .font(k.ty.body)
                                .color(k.c.text_muted),
                        ),
                );
            }
            CatalogState::Failed(message) => {
                schema = schema.child(
                    text(message.clone())
                        .key("schema-error")
                        .px(12.0)
                        .py(6.0)
                        .font(k.ty.body)
                        .color(k.c.danger.fg)
                        .wrap(),
                );
            }
            CatalogState::NotLoaded => {}
        }
        Some(schema)
    } else {
        None
    };

    let mut saved_col = col()
        .key("saved-queries")
        .role("group")
        .label("Saved queries")
        .w_full()
        .pt(8.0)
        .child(section_header(
            "Saved queries",
            "Saved queries",
            s.saved.len(),
            None,
        ));
    if s.saved.is_empty() {
        saved_col = saved_col.child(
            text("No saved queries")
                .key("saved-empty")
                .px(12.0)
                .font(k.ty.small)
                .color(k.c.text_muted),
        );
    }
    for query in &s.saved {
        let id = query.id;
        saved_col = saved_col.child(
            row()
                .key(format!("saved-query-row-{id}"))
                .w_full()
                .px(12.0)
                .gap(2.0)
                .center_y()
                .child(
                    SidebarRow::new(query.name.clone())
                        .subtitle(query.sql.clone())
                        .height(40.0)
                        .title_style(k.ty.ui_compact)
                        .subtitle_style(k.ty.small)
                        .on_select(move |s: &mut State, _: &mut Tx| {
                            crate::load_saved_query(s, id)
                        })
                        .build(k)
                        .key(format!("saved-{id}"))
                        .grow(1.0),
                )
                .child(
                    IconButton::new(&icons::TRASH)
                        .variant(IconButtonVariant::GhostDanger)
                        .control_size(ControlSize::Regular)
                        .label("Delete")
                        .on_press(move |s: &mut State| crate::delete_saved_query(s, id))
                        .build(k)
                        .key(format!("saved-delete-{id}")),
                ),
        );
    }
    let divider = || {
        row()
            .w_full()
            .px(12.0)
            .py(10.0)
            .child(Divider::horizontal().build(k))
    };
    let mut sidebar_body = col()
        .key("sidebar-body")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .py(12.0)
        .gap(0.0)
        .child(
            row().w_full().px(12.0).child(
                Button::new("New Connection")
                    .variant(ButtonVariant::Neutral)
                    .icon(&icons::PLUS)
                    .control_size(ControlSize::Regular)
                    .on_press(|s: &mut State| crate::open_new_dialog(s))
                    .build(k)
                    .w_full()
                    .key("new-connection"),
            ),
        )
        .child(
            row().w_full().px(12.0).pt(10.0).child(
                TextInput::new(&s.sidebar_filter)
                    .label("Filter")
                    .placeholder("Filter")
                    .width(None)
                    .on_edit(|s: &mut State| &mut s.sidebar_filter)
                    .build(k)
                    .key("sidebar-filter"),
            ),
        );
    for section in conn_sections {
        sidebar_body = sidebar_body.child(section);
    }
    if let Some(schema_body) = schema_body {
        sidebar_body = sidebar_body.child(divider()).child(schema_body);
    } else {
        sidebar_body = sidebar_body.child(el().grow(1.0));
        sidebar_body = sidebar_body.child(divider());
    }
    sidebar_body = sidebar_body.child(saved_col);

    let sidebar = Sidebar::new()
        .label("Saved connections")
        .inset(0.0)
        .row_height(40.0)
        .body(sidebar_body)
        .build(k);

    let status = match &s.conn {
        ConnectionState::Disconnected => text("Not connected")
            .font(k.ty.body)
            .color(k.c.text_muted)
            .key("conn-status")
            .wrap(),
        ConnectionState::Connecting => {
            let name = s
                .selected
                .and_then(|id| s.conns.iter().find(|config| config.id == id))
                .map(|config| config.name.clone())
                .unwrap_or_else(|| "connection".into());
            row()
                .key("conn-status")
                .gap(8.0)
                .center_y()
                .child(Spinner::new().essential(true).build(k))
                .child(
                    text(format!("Connecting to {name}"))
                        .font(k.ty.body)
                        .color(k.c.text_base),
                )
        }
        ConnectionState::Connected(info) => col()
            .key("conn-status")
            .gap(4.0)
            .child(
                text(format!("Connected to {}", info.config.name))
                    .font(k.ty.ui_medium)
                    .color(k.c.text_base),
            )
            .child(
                text(info.server_version.clone())
                    .font(k.ty.mono)
                    .color(k.c.text_muted),
            ),
        ConnectionState::Failed(message) => col()
            .key("conn-status")
            .gap(4.0)
            .child(
                text("Connection failed")
                    .font(k.ty.ui_medium)
                    .color(k.c.danger.fg),
            )
            .child(
                text(message.clone())
                    .font(k.ty.body)
                    .color(k.c.danger.fg)
                    .wrap(),
            ),
    };

    let status_pane = col()
        .key("status-pane")
        .grow(1.0)
        .h_full()
        .min_w(0.0)
        .fill(k.c.bg_base)
        .center()
        .child(
            col()
                .w_full()
                .max_w(420.0)
                .px(24.0)
                .py(24.0)
                .gap(10.0)
                .fill(k.c.layer_02)
                .border(1.0, k.c.border_muted)
                .radius(k.radius.lg)
                .child(
                    text("Grimo")
                        .font(TextStyle {
                            size: 20.0,
                            weight: 600.0,
                            line_height: 28.0,
                            ..k.ty.ui_medium
                        })
                        .color(k.c.text_base),
                )
                .child(
                    text("Connect to a PostgreSQL database to browse tables and run queries.")
                        .font(k.ty.text_xsmall)
                        .color(k.c.text_muted)
                        .wrap(),
                )
                .child(status)
                .child(
                    row()
                        .w_full()
                        .justify_start()
                        .child(
                            Button::new("Connect")
                                .variant(ButtonVariant::Submit)
                                .disabled(!crate::can_connect(s))
                                .on_press(|s: &mut State| crate::request_connect_selected(s))
                                .build(k)
                                .key("hero-connect"),
                        ),
                ),
        );

    let main_pane = if matches!(s.conn, ConnectionState::Connected(_)) {
        if s.erd_open {
            erd_pane(s, cx, k)
        } else {
            query_pane(s, k, &mut layer)
        }
    } else {
        status_pane
    };

    let status_bar_text = match &s.conn {
        ConnectionState::Connected(info) => {
            format!("Connected to {} · {}", info.config.name, info.server_version)
        }
        ConnectionState::Connecting => "Connecting…".into(),
        ConnectionState::Failed(_) => "Connection failed".into(),
        ConnectionState::Disconnected => "Not connected".into(),
    };
    let status_bar = col()
        .key("status-bar")
        .w_full()
        .h(24.0)
        .fill(k.c.layer_01)
        .border_sides([1.0, 0.0, 0.0, 0.0], k.c.border_muted)
        .child(
            row()
                .w_full()
                .h_full()
                .px(12.0)
                .center_y()
                .child(
                    text(status_bar_text)
                        .key("status-bar-text")
                        .font(k.ty.text_xsmall)
                        .color(k.c.text_muted)
                        .truncate(),
                ),
        );

    let body = col()
        .w_full()
        .h_full()
        .fill(k.c.layer_01)
        .child(app_bar)
        .child(
            row()
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .child(
                    col()
                        .key("connections-pane")
                        .w(280.0)
                        .h_full()
                        .fill(k.c.layer_01)
                        .child(sidebar),
                )
                .child(main_pane),
        )
        .child(status_bar);

    if let Some(draft) = s.dialog.as_ref() {
        let title = if draft.editing.is_some() {
            "Edit connection"
        } else {
            "New connection"
        };
        let valid = draft.is_valid();
        let port_invalid = draft.port_value().is_none();

        let mut port = TextInput::new(&draft.port)
            .label("Port")
            .placeholder("5432")
            .width(None)
            .invalid(port_invalid)
            .on_edit(|s: &mut State| &mut s.dialog.as_mut().expect("dialog open").port);
        if port_invalid {
            port = port.description("Port must be a number");
        }

        let host_field = TextField::new("Host", &draft.host)
            .placeholder("localhost")
            .on_edit(|s: &mut State| &mut s.dialog.as_mut().expect("dialog open").host)
            .build(k)
            .key("draft-host");
        let port_field = Field::new()
            .label("Port")
            .control(port.build(k).key("draft-port"))
            .build(k);
        let user_field = TextField::new("User", &draft.user)
            .placeholder("postgres")
            .on_edit(|s: &mut State| &mut s.dialog.as_mut().expect("dialog open").user)
            .build(k)
            .key("draft-user");
        let password_field = Field::new()
            .label("Password")
            .control(
                TextInput::new(&draft.password)
                    .label("Password")
                    .placeholder("Password")
                    .width(None)
                    .secure()
                    .on_edit(|s: &mut State| {
                        &mut s.dialog.as_mut().expect("dialog open").password
                    })
                    .build(k)
                    .key("draft-password"),
            )
            .build(k);

        let mut form = col()
            .w_full()
            .gap(10.0)
            .child(
                TextField::new("Name", &draft.name)
                    .placeholder("Local dev")
                    .on_edit(|s: &mut State| &mut s.dialog.as_mut().expect("dialog open").name)
                    .build(k)
                    .key("draft-name"),
            )
            .child(
                row()
                    .w_full()
                    .gap(8.0)
                    .center_y()
                    .child(
                        text("Connect via SSH")
                            .font(k.ty.text_xsmall_medium)
                            .color(k.c.text_muted)
                            .grow(1.0),
                    )
                    .child(
                        Switch::new(draft.tunnel.is_some())
                            .label("Connect via SSH")
                            .hide_label()
                            .on_toggle(|s: &mut State| crate::toggle_dialog_tunnel(s))
                            .build(k)
                            .h(24.0)
                            .key("use-tunnel"),
                    ),
            );

        if let Some(tunnel) = draft.tunnel.as_ref() {
            let tunnel_port_invalid = tunnel.port_value().is_none();
            let mut tunnel_port = TextInput::new(&tunnel.port)
                .label("SSH port")
                .placeholder("22")
                .width(None)
                .invalid(tunnel_port_invalid)
                .on_edit(|s: &mut State| {
                    &mut s.dialog
                        .as_mut()
                        .expect("dialog open")
                        .tunnel
                        .as_mut()
                        .expect("tunnel enabled")
                        .port
                });
            if tunnel_port_invalid {
                tunnel_port = tunnel_port.description("SSH port must be a number");
            }
            let tunnel_host = TextField::new("SSH host", &tunnel.host)
                .placeholder("bastion.example.com")
                .on_edit(|s: &mut State| {
                    &mut s.dialog
                        .as_mut()
                        .expect("dialog open")
                        .tunnel
                        .as_mut()
                        .expect("tunnel enabled")
                        .host
                })
                .build(k)
                .key("draft-tunnel-host");
            let tunnel_port_field = Field::new()
                .label("SSH port")
                .control(tunnel_port.build(k).key("draft-tunnel-port"))
                .build(k);
            let tunnel_user = TextField::new("SSH user", &tunnel.user)
                .placeholder("ssh user")
                .on_edit(|s: &mut State| {
                    &mut s.dialog
                        .as_mut()
                        .expect("dialog open")
                        .tunnel
                        .as_mut()
                        .expect("tunnel enabled")
                        .user
                })
                .build(k)
                .key("draft-tunnel-user");
            let tunnel_key = TextField::new("Key path", &tunnel.key_path)
                .placeholder("~/.ssh/id_ed25519")
                .on_edit(|s: &mut State| {
                    &mut s.dialog
                        .as_mut()
                        .expect("dialog open")
                        .tunnel
                        .as_mut()
                        .expect("tunnel enabled")
                        .key_path
                })
                .build(k)
                .key("draft-tunnel-key");
            form = form.child(
                col()
                    .key("ssh-tunnel-fields")
                    .w_full()
                    .gap(10.0)
                    .px(12.0)
                    .py(10.0)
                    .fill(k.c.layer_02)
                    .border(1.0, k.c.border_muted)
                    .radius(k.radius.md)
                    .child(
                        text("SSH tunnel")
                            .font(k.ty.text_xsmall_medium)
                            .color(k.c.text_muted),
                    )
                    .child(
                        row()
                            .w_full()
                            .gap(10.0)
                            .items_start()
                            .child(col().grow(1.0).min_w(0.0).child(tunnel_host))
                            .child(col().w(110.0).child(tunnel_port_field)),
                    )
                    .child(tunnel_user)
                    .child(tunnel_key),
            );
        }

        form = form
            .child(
                TextField::new("Group", &draft.group)
                    .placeholder("Optional")
                    .on_edit(|s: &mut State| &mut s.dialog.as_mut().expect("dialog open").group)
                    .build(k)
                    .key("draft-group"),
            )
            .child(
                row()
                    .w_full()
                    .gap(10.0)
                    .items_start()
                    .child(col().grow(1.0).min_w(0.0).child(host_field))
                    .child(col().w(110.0).child(port_field)),
            )
            .child(
                row()
                    .w_full()
                    .gap(10.0)
                    .items_start()
                    .child(col().grow(1.0).min_w(0.0).child(user_field))
                    .child(col().grow(1.0).min_w(0.0).child(password_field)),
            )
            .child(
                TextField::new("Database", &draft.database)
                    .placeholder("postgres")
                    .on_edit(|s: &mut State| &mut s.dialog.as_mut().expect("dialog open").database)
                    .build(k)
                    .key("draft-database"),
            )
            .child(
                Select::new(
                    "draft-ssl",
                    &["disable", "prefer", "require", "verify-full"],
                )
                .current(Some(draft.ssl.as_str()))
                .open(draft.ssl_open)
                .label("SSL mode")
                .on_toggle(|s: &mut State| crate::toggle_dialog_ssl(s))
                .on_close(|s: &mut State| crate::close_ssl_menu(s))
                .on_choose(|s: &mut State, value: &str, _: &mut Tx| {
                    crate::choose_dialog_ssl(s, value)
                })
                .build(k, &mut layer),
            );

        let buttons = row()
            .gap(6.0)
            .justify_end()
            .child(
                Button::new("Cancel")
                    .variant(ButtonVariant::Ghost)
                    .control_size(ControlSize::Regular)
                    .on_press(|s: &mut State| crate::close_dialog(s))
                    .build(k)
                    .key("dialog-cancel"),
            )
            .child(
                Button::new("Save")
                    .variant(ButtonVariant::Submit)
                    .control_size(ControlSize::Regular)
                    .disabled(!valid)
                    .on_press(|s: &mut State| crate::save_dialog(s))
                    .build(k)
                    .key("dialog-save"),
            )
            .child(
                Button::new("Connect")
                    .variant(ButtonVariant::Neutral)
                    .control_size(ControlSize::Regular)
                    .disabled(!valid)
                    .on_press(|s: &mut State| crate::connect_from_dialog(s))
                    .build(k)
                    .key("dialog-connect"),
            );

        Dialog::new("conn-dialog", title)
            .open(true)
            .close_button(false)
            .width(440.0)
            .fit()
            .body_padded(true)
            .child(form)
            .footer(buttons)
            .on_close(|s: &mut State| crate::close_dialog(s))
            .build(k, &mut layer);
    }

    if let Some(dialog) = s.export_dialog.as_ref() {
        let format = dialog.format;
        let source = dialog.source;
        let path_empty = dialog.path.text.trim().is_empty();
        let table_empty = dialog.table_name.text.trim().is_empty();
        let needs_table = format == ExportFormat::Sql;
        let status = dialog.status.clone();
        let options = ["csv", "json", "sql", "xlsx"];
        let mut form = col()
            .w_full()
            .gap(10.0)
            .child(
                Select::new("export-format", &options)
                    .current(Some(format.extension()))
                    .open(dialog.format_open)
                    .label("Format")
                    .on_toggle(|s: &mut State| crate::toggle_export_format_menu(s))
                    .on_close(|s: &mut State| crate::close_export_format_menu(s))
                    .on_choose(|s: &mut State, value: &str, _: &mut Tx| {
                        crate::choose_export_format(s, value)
                    })
                    .build(k, &mut layer),
            )
            .child(
                TextField::new("Path", &dialog.path)
                    .placeholder("~/Downloads/grimo-export.csv")
                    .on_edit(|s: &mut State| {
                        &mut s.export_dialog.as_mut().expect("export dialog open").path
                    })
                    .build(k)
                    .key("export-path"),
            );
        if source == ExportSource::Browse {
            form = form.child(
                TextField::new("Table", &dialog.table_name)
                    .placeholder("table_name")
                    .on_edit(|s: &mut State| {
                        &mut s.export_dialog
                            .as_mut()
                            .expect("export dialog open")
                            .table_name
                    })
                    .build(k)
                    .key("export-table"),
            );
        }
        if let Some(status) = status {
            let (message, color) = match status {
                ExportStatus::Success(message) => (message, k.c.text_muted),
                ExportStatus::Error(message) => (message, k.c.danger.fg),
            };
            form = form.child(
                text(message)
                    .key("export-status")
                    .font(k.ty.small)
                    .color(color)
                    .wrap(),
            );
        }
        let buttons = row()
            .gap(6.0)
            .justify_end()
            .child(
                Button::new("Close")
                    .variant(ButtonVariant::Ghost)
                    .control_size(ControlSize::Regular)
                    .on_press(|s: &mut State| crate::close_export_dialog(s))
                    .build(k)
                    .key("export-close"),
            )
            .child(
                Button::new("Export")
                    .variant(ButtonVariant::Submit)
                    .control_size(ControlSize::Regular)
                    .disabled(path_empty || (needs_table && table_empty))
                    .on_press(|s: &mut State| crate::export_now(s))
                    .build(k)
                    .key("export-run"),
            );
        Dialog::new("export-dialog", "Export data")
            .open(true)
            .close_button(false)
            .width(440.0)
            .fit()
            .body_padded(true)
            .child(form)
            .footer(buttons)
            .on_close(|s: &mut State| crate::close_export_dialog(s))
            .build(k, &mut layer);
    }

    if let Some(dialog) = s.import_dialog.as_ref() {
        let path_empty = dialog.path.text.trim().is_empty();
        let delimiter = match dialog.delimiter {
            Some(b';') => "semicolon",
            Some(b'\t') => "tab",
            _ => "comma",
        };
        let target_label = dialog
            .target
            .as_ref()
            .map(|target| format!("{}.{}", target.schema, target.name));
        let catalog_tables: Vec<String> = match &s.catalog {
            CatalogState::Loaded(snapshot) => snapshot
                .catalog
                .iter()
                .flat_map(|schema| {
                    schema
                        .tables
                        .iter()
                        .filter(|table| table.kind == crate::model::TableKind::Table)
                        .map(move |table| format!("{}.{}", schema.name, table.name))
                })
                .collect(),
            _ => Vec::new(),
        };
        let table_options: Vec<&str> = catalog_tables.iter().map(String::as_str).collect();
        let target_columns: Vec<String> = match (&s.catalog, &dialog.target) {
            (CatalogState::Loaded(snapshot), Some(target)) => snapshot
                .catalog
                .iter()
                .find(|schema| schema.name == target.schema)
                .and_then(|schema| {
                    schema
                        .tables
                        .iter()
                        .find(|table| table.name == target.name)
                })
                .map(|table| {
                    table
                        .columns
                        .iter()
                        .map(|column| column.name.clone())
                        .collect()
                })
                .unwrap_or_default(),
            _ => Vec::new(),
        };
        let mapping = dialog
            .preview
            .as_ref()
            .map(|preview| import::map_columns(&preview.columns, &target_columns));
        let has_mapping = mapping
            .as_ref()
            .is_some_and(|mapping| mapping.iter().any(|entry| entry.target_column.is_some()));
        let mut form = col()
            .w_full()
            .gap(10.0)
            .child(
                TextField::new("CSV file", &dialog.path)
                    .placeholder("/path/to/file.csv")
                    .on_edit(|s: &mut State| {
                        &mut s.import_dialog.as_mut().expect("import dialog open").path
                    })
                    .build(k)
                    .key("import-path"),
            )
            .child(
                Select::new("import-delimiter", &["comma", "semicolon", "tab"])
                    .current(Some(delimiter))
                    .open(dialog.open_menu == Some(ImportMenu::Delimiter))
                    .label("Delimiter")
                    .on_toggle(|s: &mut State| crate::toggle_import_delimiter_menu(s))
                    .on_close(|s: &mut State| crate::close_import_menus(s))
                    .on_choose(|s: &mut State, value: &str, _: &mut Tx| {
                        crate::set_import_delimiter(s, value)
                    })
                    .build(k, &mut layer),
            )
            .child(
                Select::new("import-target", &table_options)
                    .current(target_label.as_deref())
                    .open(dialog.open_menu == Some(ImportMenu::Target))
                    .label("Target table")
                    .on_toggle(|s: &mut State| crate::toggle_import_target_menu(s))
                    .on_close(|s: &mut State| crate::close_import_menus(s))
                    .on_choose(|s: &mut State, value: &str, _: &mut Tx| {
                        crate::set_import_target(s, value)
                    })
                    .build(k, &mut layer),
            );
        if let (Some(preview), Some(mapping)) = (dialog.preview.as_ref(), mapping.as_ref()) {
            let summary = format!(
                "{} data rows, showing first {}",
                preview.total_data_rows,
                preview.rows.len()
            );
            let mut table = Table::new(
                |s: &State| {
                    &s.import_dialog
                        .as_ref()
                        .expect("import dialog open")
                        .table
                },
                |s: &mut State| {
                    &mut s
                        .import_dialog
                        .as_mut()
                        .expect("import dialog open")
                        .table
                },
                |s: &State| {
                    s.import_dialog
                        .as_ref()
                        .and_then(|dialog| dialog.preview.as_ref())
                        .map_or(0, |preview| preview.rows.len())
                },
                |_s: &State, row_idx| Cow::Owned(format!("import-row-{row_idx}")),
            )
            .key("import-preview-table");
            for (index, entry) in mapping.iter().enumerate() {
                let title = match &entry.target_column {
                    Some(target) => format!("{} -> {}", entry.csv_column, target),
                    None => format!("{} -> (skipped)", entry.csv_column),
                };
                table = table.column(
                    TableColumn::new(format!("import-col-{index}"), title.clone()).label(title),
                );
            }
            let skipped_flags: Vec<bool> = mapping
                .iter()
                .map(|entry| entry.target_column.is_none())
                .collect();
            let table = table
                .cell(move |s: &State, row_idx, column_id| {
                    let Some(dialog) = s.import_dialog.as_ref() else {
                        return Cell::text("");
                    };
                    let Some(preview) = dialog.preview.as_ref() else {
                        return Cell::text("");
                    };
                    let Some(col_idx) = column_id
                        .strip_prefix("import-col-")
                        .and_then(|value| value.parse::<usize>().ok())
                    else {
                        return Cell::text("");
                    };
                    let Some(row) = preview.rows.get(row_idx) else {
                        return Cell::text("");
                    };
                    let value = row.get(col_idx).and_then(|field| field.as_deref()).unwrap_or("");
                    let skipped = skipped_flags.get(col_idx).copied().unwrap_or(false);
                    if skipped || value.is_empty() {
                        Cell::text(value.to_string()).muted()
                    } else {
                        Cell::text(value.to_string())
                    }
                })
                .build(s, k)
                .grow(1.0)
                .min_h(0.0);
            form = form.child(
                col()
                    .key("import-preview")
                    .w_full()
                    .h(220.0)
                    .gap(6.0)
                    .child(
                        text(summary)
                            .key("import-preview-summary")
                            .font(k.ty.small)
                            .color(k.c.text_muted),
                    )
                    .child(table),
            );
        }
        if let Some(status) = dialog.status.as_ref() {
            let (message, color) = match status {
                ImportStatus::Success(message) => (message.clone(), k.c.text_muted),
                ImportStatus::Error(message) => (message.clone(), k.c.danger.fg),
            };
            form = form.child(
                text(message)
                    .key("import-status")
                    .font(k.ty.small)
                    .color(color)
                    .wrap(),
            );
        }
        let can_run = !path_empty && dialog.target.is_some() && has_mapping;
        let buttons = row()
            .gap(6.0)
            .justify_end()
            .child(
                Button::new("Close")
                    .variant(ButtonVariant::Ghost)
                    .control_size(ControlSize::Regular)
                    .on_press(|s: &mut State| crate::close_import_dialog(s))
                    .build(k)
                    .key("import-close"),
            )
            .child(
                Button::new("Import")
                    .variant(ButtonVariant::Submit)
                    .control_size(ControlSize::Regular)
                    .disabled(!can_run)
                    .on_press(|s: &mut State| crate::run_import(s))
                    .build(k)
                    .key("import-run"),
            );
        Dialog::new("import-dialog", "Import CSV")
            .open(true)
            .close_button(false)
            .width(480.0)
            .fit()
            .body_padded(true)
            .child(form)
            .footer(buttons)
            .on_close(|s: &mut State| crate::close_import_dialog(s))
            .build(k, &mut layer);
    }

    if s.history_open {
        let content = if s.history.is_empty() {
            text("No queries yet")
                .key("history-empty")
                .font(k.ty.body)
                .color(k.c.text_muted)
        } else {
            let cell_k = k.clone();
            let table = Table::new(
                |s: &State| &s.history_table,
                |s: &mut State| &mut s.history_table,
                |s: &State| s.history.len(),
                |_s: &State, row_idx| Cow::Owned(format!("history-row-{row_idx}")),
            )
            .key("history-table")
            .column(TableColumn::new("when", "When").label("When").width(190.0))
            .column(
                TableColumn::new("connection", "Connection")
                    .label("Connection")
                    .width(150.0),
            )
            .column(
                TableColumn::new("duration", "Duration")
                    .label("Duration")
                    .width(90.0),
            )
            .column(TableColumn::new("sql", "SQL").label("SQL"))
            .cell(move |s: &State, row_idx, column_id| {
                let Some(entry) = s.history.get(row_idx) else {
                    return Cell::text("");
                };
                match column_id {
                    "when" => Cell::text(entry.executed_at.clone()).mono().muted(),
                    "connection" => Cell::text(entry.connection.clone()),
                    "duration" => {
                        Cell::text(format!("{:.3} ms", entry.duration_us as f64 / 1000.0)).mono()
                    }
                    "sql" => {
                        let sql = entry.sql.clone();
                        let label = format!("Load query {}", entry.sql);
                        let target = el()
                            .key(format!("history-load-{row_idx}"))
                            .w_full()
                            .min_w(0.0)
                            .min_h(24.0)
                            .on_press(move |s: &mut State, _: &mut Tx| {
                                crate::load_history_entry(s, row_idx)
                            })
                            .child(
                                text(sql)
                                    .font(cell_k.ty.mono)
                                    .color(cell_k.c.text_base)
                                    .truncate()
                                    .shrink()
                                    .min_w(0.0),
                            );
                        Cell::el(target).label(label)
                    }
                    _ => Cell::text(""),
                }
            })
            .on_open(|s: &mut State, id: &str, _: &mut Tx| {
                if let Some(index) = id
                    .strip_prefix("history-row-")
                    .and_then(|index| index.parse::<usize>().ok())
                {
                    crate::load_history_entry(s, index);
                }
            })
            .build(s, k)
            .grow(1.0)
            .min_h(0.0);
            col()
                .key("history-table-wrap")
                .w(760.0)
                .h(360.0)
                .child(table)
        };
        let buttons = row()
            .gap(6.0)
            .justify_end()
            .child(
                Button::new("Close")
                    .variant(ButtonVariant::Ghost)
                    .control_size(ControlSize::Regular)
                    .on_press(|s: &mut State| crate::close_history_dialog(s))
                    .build(k)
                    .key("history-close"),
            );
        Dialog::new("history-dialog", "Query history")
            .open(true)
            .close_button(false)
            .width(820.0)
            .height(520.0)
            .body_padded(true)
            .child(content)
            .footer(buttons)
            .on_close(|s: &mut State| crate::close_history_dialog(s))
            .build(k, &mut layer);
    }

    if let Some(draft) = s.save_query_dialog.as_ref() {
        let name_empty = draft.name.text.trim().is_empty();
        let form = col().w_full().gap(10.0).child(
            TextField::new("Name", &draft.name)
                .placeholder("Active users")
                .on_edit(|s: &mut State| {
                    &mut s
                        .save_query_dialog
                        .as_mut()
                        .expect("save query dialog open")
                        .name
                })
                .build(k)
                .key("saved-query-name"),
        );
        let buttons = row()
            .gap(8.0)
            .justify_end()
            .child(
                Button::new("Cancel")
                    .variant(ButtonVariant::Ghost)
                    .on_press(|s: &mut State| crate::cancel_save_query(s))
                    .build(k)
                    .key("save-query-cancel"),
            )
            .child(
                Button::new("Save")
                    .variant(ButtonVariant::Submit)
                    .control_size(ControlSize::Regular)
                    .disabled(name_empty)
                    .on_press(|s: &mut State| crate::confirm_save_query(s))
                    .build(k)
                    .key("save-query-confirm"),
            );
        Dialog::new("save-query-dialog", "Save query")
            .open(true)
            .close_button(false)
            .width(440.0)
            .fit()
            .body_padded(true)
            .child(form)
            .footer(buttons)
            .on_close(|s: &mut State| crate::cancel_save_query(s))
            .build(k, &mut layer);
    }

    rune_kit::root(body, layer)
}

fn query_pane(s: &State, k: &rune_kit::Kit, layer: &mut Vec<El>) -> El {
    let tab = s.current_tab().expect("state has an active tab");
    let running = matches!(tab.query, QueryState::Running(_));
    let active_id = tab.id.to_string();
    let strip = TabStrip::<State>::new("query-tabs", TabOrientation::Horizontal)
        .tabs(s.tabs.iter().map(|tab| {
            let mut item = TabItem::new(tab.id.to_string(), tab.title.clone()).closable(false);
            if s.active_tab == Some(tab.id) {
                let accent = k.c.text_accent;
                item = item.decorate(move |slot, _| {
                    slot.child(
                        el()
                            .absolute(0.0, 30.0)
                            .w_full()
                            .h(2.0)
                            .fill(accent)
                            .a11y_hidden(),
                    )
                });
            }
            item
        }))
        .active(Some(active_id.as_str()))
        .on_select(|s: &mut State, id: &str, _: &mut Tx| {
            if let Ok(id) = id.parse() {
                crate::select_tab(s, id);
            }
        })
        .trailing_action(
            Button::new("+")
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Regular)
                .on_press(|s: &mut State| crate::new_query_tab(s))
                .build(k)
                .key("new-tab")
                .help("New query tab"),
        )
        .trailing_width(32.0)
        .row_height(32.0)
        .tab_max_width(200.0)
        .intrinsic_widths(true)
        .tab_radius(k.radius.sm)
        .fill(k.c.layer_01)
        .build(k);
    let editor = CodeEditor::new(&tab.edit)
        .key("query-editor")
        .label("SQL query")
        .language("sql")
        .placeholder("SELECT 1")
        .on_edit(|s: &mut State| {
            &mut s.current_tab_mut().expect("state has an active tab").edit
        })
        .on_change(|s: &mut State, _: &mut Tx| crate::refresh_completion(s))
        .on_key(|s: &mut State, ev: &KeyEvent, _: &mut Tx| {
            crate::completion_key(s, ev) || crate::format_key(s, ev)
        })
        .on_submit(|s: &mut State, _: &mut Tx| crate::run_query(s))
        .height(190.0)
        .build(k);

    if let CompletionState::Open {
        items,
        selected,
        ..
    } = &tab.completion
    {
        let mut popup = col()
            .key("autocomplete-popup")
            .role("listbox")
            .label("Suggestions")
            .w(320.0)
            .px(4.0)
            .py(4.0)
            .gap(2.0)
            .fill(k.c.surface_raised)
            .border(1.0, k.c.border_muted)
            .radius(k.radius.md)
            .anchored("query-editor", Side::Bottom, Align::Start, 4.0);
        for (index, item) in items.iter().enumerate() {
            let value = item.clone();
            let variant = if index == *selected {
                ButtonVariant::Submit
            } else {
                ButtonVariant::Neutral
            };
            popup = popup.child(
                Button::new(item.clone())
                    .variant(variant)
                    .control_size(ControlSize::Regular)
                    .on_press(move |s: &mut State| crate::accept_completion(s, &value))
                    .build(k)
                    .key(format!("autocomplete-option-{item}"))
                    .w_full(),
            );
        }
        layer.push(popup);
    }

    let mut toolbar = row()
        .key("query-toolbar")
        .w_full()
        .h(36.0)
        .px(12.0)
        .gap(4.0)
        .center_y()
        .fill(k.c.bg_base)
        .border_sides([0.0, 0.0, 1.0, 0.0], k.c.border_muted)
        .child(
            Button::new("Run")
                .variant(ButtonVariant::Submit)
                .control_size(ControlSize::Regular)
                .disabled(running)
                .on_press(|s: &mut State| crate::run_query(s))
                .build(k)
                .key("run-query"),
        )
        .child(
            Button::new("Format")
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Regular)
                .disabled(running)
                .on_press(|s: &mut State| crate::format_query(s))
                .build(k)
                .key("format-query"),
        )
        .child(
            Button::new("Close tab")
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Regular)
                .disabled(s.tabs.len() <= 1)
                .on_press(|s: &mut State| {
                    if let Some(id) = s.active_tab {
                        crate::close_query_tab(s, id);
                    }
                })
                .build(k)
                .key("close-tab"),
        )
        .child(
            Button::new("History")
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Regular)
                .on_press(|s: &mut State| crate::open_history_dialog(s))
                .build(k)
                .key("open-history"),
        )
        .child(
            Button::new("Save query")
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Regular)
                .on_press(|s: &mut State| crate::save_current_query(s))
                .build(k)
                .key("save-query"),
        );
    if running {
        toolbar = toolbar.child(
            Button::new("Cancel")
                .variant(ButtonVariant::Neutral)
                .control_size(ControlSize::Regular)
                .on_press(|s: &mut State| crate::cancel_query(s))
                .build(k)
                .key("cancel-query"),
        );
    }
    toolbar = toolbar.child(el().grow(1.0));
    if let QueryState::Results(result) = &tab.query {
        toolbar = toolbar.child(
            text(format!("{:.1} ms", result.execution_ms))
                .key("query-time")
                .font(k.ty.mono)
                .color(k.c.text_muted),
        );
    } else if running {
        toolbar = toolbar.child(
            text("Running…")
                .key("query-status")
                .font(k.ty.mono)
                .color(k.c.text_muted),
        );
    }

    let editor_block = col()
        .w_full()
        .gap(0.0)
        .child(strip)
        .child(toolbar)
        .child(col().w_full().px(12.0).pt(8.0).pb(8.0).child(editor));

    let editor_area = col()
        .key("query-editor-area")
        .w_full()
        .gap(0.0)
        .child(editor_block);

    let is_browse_loaded = matches!(s.browse, BrowseState::Loaded(_, _, _));
    let has_results = matches!(tab.query, QueryState::Results(_));
    let mut results_area = col()
        .key("query-results")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .gap(0.0);

    if !(matches!(tab.query, QueryState::Idle) && is_browse_loaded) {
        let count_label = match &tab.query {
            QueryState::Results(result) if !result.columns.is_empty() => {
                let n = result.rows.len();
                format!("{n} {}", if n == 1 { "row" } else { "rows" })
            }
            QueryState::Results(result) if result.rows_affected > 0 => {
                format!("{} rows affected", result.rows_affected)
            }
            QueryState::Results(_) => "Statement executed".into(),
            QueryState::Running(_) => "Running…".into(),
            QueryState::Error(_) => "Error".into(),
            QueryState::Idle => String::new(),
        };
        let mut mini = row()
            .key("results-toolbar")
            .w_full()
            .h(32.0)
            .px(12.0)
            .gap(6.0)
            .center_y()
            .border_sides([0.0, 0.0, 1.0, 0.0], k.c.border_muted);
        if !count_label.is_empty() {
            mini = mini.child(
                text(count_label)
                    .key("query-row-count")
                    .font(k.ty.mono)
                    .color(k.c.text_muted),
            );
        }
        mini = mini
            .child(el().grow(1.0))
            .child(
                Button::new("Export")
                    .variant(ButtonVariant::Ghost)
                    .control_size(ControlSize::Regular)
                    .disabled(!has_results)
                    .on_press(|s: &mut State| crate::open_export_dialog(s, ExportSource::Query))
                    .build(k)
                    .key("export"),
            );
        results_area = results_area.child(mini);
    }

    let results_body = match &tab.query {
        QueryState::Running(_) => col().w_full().px(12.0).py(12.0).child(
            row()
                .key("query-loading")
                .gap(8.0)
                .center_y()
                .child(Spinner::new().essential(true).build(k))
                .child(text("Running query…").font(k.ty.body).color(k.c.text_muted)),
        ),
        QueryState::Error(message) => col().w_full().px(12.0).py(12.0).child(
            text(message.clone())
                .key("query-error")
                .font(k.ty.body)
                .color(k.c.danger.fg)
                .wrap(),
        ),
        QueryState::Results(result) => {
            if result.columns.is_empty() {
                let message = if result.rows_affected > 0 {
                    format!("{} rows affected", result.rows_affected)
                } else {
                    "Statement executed".to_string()
                };
                col().w_full().px(12.0).py(12.0).child(
                    text(message)
                        .key("query-rows-affected")
                        .font(k.ty.body)
                        .color(k.c.text_muted),
                )
            } else {
                results_grid(s, result, k)
            }
        }
        QueryState::Idle => {
            if matches!(s.browse, BrowseState::Hidden) {
                col().w_full().px(12.0).py(12.0).child(
                    text("Run a query to see results")
                        .key("query-idle")
                        .font(k.ty.body)
                        .color(k.c.text_muted),
                )
            } else {
                browse_pane(s, k)
            }
        }
    };

    results_area = results_area.child(results_body);

    col()
        .key("query-pane")
        .grow(1.0)
        .h_full()
        .min_w(0.0)
        .fill(k.c.bg_base)
        .gap(0.0)
        .child(editor_area)
        .child(
            el()
                .w_full()
                .h(1.0)
                .fill(k.c.border_muted)
                .a11y_hidden(),
        )
        .child(results_area)
}

fn grid_style(k: &rune_kit::Kit) -> TableStyle {
    let mut style = TableStyle::from_kit(k);
    style.row_height = 26.0;
    style.header_height = 28.0;
    style.cell_pad = 10.0;
    style.font = k.ty.text_xsmall;
    style.header_font = k.ty.text_xsmall_medium;
    style.rule = k.c.border_muted;
    style.stripe = k.c.layer_01;
    style
}

fn null_text(k: &rune_kit::Kit) -> El {
    text("NULL")
        .font(TextStyle {
            italic: true,
            ..k.ty.mono
        })
        .color(k.c.text_muted)
        .nowrap()
}

static KEY_GLYPH: Icon = Icon {
    name: "key",
    view: 16.0,
    body: r#"<circle cx="4.5" cy="8" r="2.5" stroke="currentColor"/><path d="M7 8H14M11.5 8V10.5M14 8V10" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

fn key_glyph(k: &rune_kit::Kit) -> El {
    el()
        .size(12.0, 12.0)
        .center()
        .a11y_hidden()
        .child(icon(&KEY_GLYPH, k.text_size(10.0)).color(k.c.icon_accent))
}

fn grid_value_el(
    display: &str,
    is_null: bool,
    color: rune::Color,
    pk: bool,
    k: &rune_kit::Kit,
) -> El {
    let font = if is_null {
        TextStyle {
            italic: true,
            ..k.ty.mono
        }
    } else {
        k.ty.mono
    };
    let content = text(display.to_string())
        .font(font)
        .color(color)
        .truncate()
        .shrink()
        .min_w(0.0);
    if pk {
        row()
            .w_full()
            .min_w(0.0)
            .gap(4.0)
            .center_y()
            .child(key_glyph(k))
            .child(content)
    } else {
        content
    }
}

fn results_grid(s: &State, result: &QueryResult, k: &rune_kit::Kit) -> El {
    let cell_k = k.clone();
    let mut table = Table::new(
        |s: &State| &s.current_tab().expect("state has an active tab").results_table,
        |s: &mut State| &mut s.current_tab_mut().expect("state has an active tab").results_table,
        |s: &State| match &s.current_tab().expect("state has an active tab").query {
            QueryState::Results(result) => result.rows.len(),
            _ => 0,
        },
        |_s: &State, row_idx| Cow::Owned(format!("row-{row_idx}")),
    );
    for (idx, column) in result.columns.iter().enumerate() {
        table = table.column(
            TableColumn::new(format!("col-{idx}"), column.name.clone()).label(column.name.clone()),
        );
    }
    table
        .zebra(true)
        .style(grid_style(k))
        .cell(move |s: &State, row_idx, column_id| {
            let QueryState::Results(result) = &s.current_tab().expect("state has an active tab").query else {
                return Cell::text("");
            };
            let Some(column_idx) = column_id
                .strip_prefix("col-")
                .and_then(|index| index.parse::<usize>().ok())
            else {
                return Cell::text("");
            };
            match result.rows.get(row_idx).and_then(|row| row.get(column_idx)) {
                None | Some(SqlValue::Null) => Cell::el(null_text(&cell_k)).label("NULL"),
                Some(value) => Cell::text(format_value(value)).mono(),
            }
        })
        .build(s, k)
        .grow(1.0)
        .min_h(0.0)
}

fn row_pk_at(page: &BrowsePage, pk_column: &str, row_idx: usize) -> Option<SqlValue> {
    let pk_idx = page
        .result
        .columns
        .iter()
        .position(|column| column.name == pk_column)?;
    page.result.rows.get(row_idx)?.get(pk_idx).cloned()
}

fn marked_for_delete(actions: &[EditAction], pk: &SqlValue) -> bool {
    actions
        .iter()
        .any(|action| matches!(action, EditAction::DeleteRow { row_pk } if row_pk == pk))
}

fn browse_header(s: &State, heading: String, k: &rune_kit::Kit) -> El {
    let mut header = row()
        .key("browse-header")
        .w_full()
        .h(34.0)
        .px(12.0)
        .gap(8.0)
        .center_y()
        .border_sides([0.0, 0.0, 1.0, 0.0], k.c.border_muted)
        .child(
            text(heading)
                .font(k.ty.ui_compact)
                .color(k.c.text_muted)
                .truncate()
                .shrink()
                .min_w(0.0),
        );
    if !matches!(s.browse, BrowseState::Hidden) && s.pk_column.is_empty() {
        header = header.child(
            text("read-only")
                .key("browse-read-only")
                .font(k.ty.small)
                .color(k.c.text_muted),
        );
    }
    header
        .child(el().grow(1.0))
        .child(
            Button::new("Add row")
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Regular)
                .disabled(
                    s.pk_column.is_empty() || !matches!(s.browse, BrowseState::Loaded(_, _, _)),
                )
                .on_press(|s: &mut State| crate::add_pending_row(s))
                .build(k)
                .key("add-row"),
        )
}

fn browse_pane(s: &State, k: &rune_kit::Kit) -> El {
    let shell = |heading: String| {
        col()
            .key("browse-pane")
            .w_full()
            .grow(1.0)
            .min_w(0.0)
            .min_h(0.0)
            .gap(0.0)
            .child(browse_header(s, heading, k))
    };
    match &s.browse {
        BrowseState::Hidden => col().key("browse-pane"),
        BrowseState::Loading(target, _) => shell(format!("{}.{}", target.schema, target.name))
            .child(
                col().w_full().px(12.0).py(12.0).child(
                    row()
                        .key("browse-loading")
                        .gap(8.0)
                        .center_y()
                        .child(Spinner::new().essential(true).build(k))
                        .child(text("Loading data…").font(k.ty.body).color(k.c.text_muted)),
                ),
            ),
        BrowseState::Failed(target, message) => shell(format!("{}.{}", target.schema, target.name))
            .child(
                col().w_full().px(12.0).py(12.0).child(
                    text(message.clone())
                        .key("browse-error")
                        .font(k.ty.body)
                        .color(k.c.danger.fg)
                        .wrap(),
                ),
            ),
        BrowseState::Loaded(target, offset, page) => {
            let mut table = Table::new(
                |s: &State| &s.browse_table,
                |s: &mut State| &mut s.browse_table,
                |s: &State| match &s.browse {
                    BrowseState::Loaded(_, _, page) => {
                        page.result.rows.len()
                            + crate::pending_add_rows(s.edits.pending_actions()).len()
                    }
                    _ => 0,
                },
                |_s: &State, row_idx| Cow::Owned(format!("row-{row_idx}")),
            )
            .key("browse-table")
            .zebra(true)
            .style(grid_style(k))
            .column(
                TableColumn::new("__row", "#")
                    .label("Row")
                    .width(48.0)
                    .row_header(true),
            );
            for column in &page.result.columns {
                table = table.column(TableColumn::new(column.name.clone(), column.name.clone()));
            }
            if !s.pk_column.is_empty() {
                table = table.column(
                    TableColumn::new("__actions", "")
                        .label("Row actions")
                        .width(104.0),
                );
            }
            let cell_k = k.clone();
            let grid = table
                .cell(move |s: &State, row_idx, column_id| {
                    let BrowseState::Loaded(_, offset, page) = &s.browse else {
                        return Cell::text("");
                    };
                    let real_rows = page.result.rows.len();
                    let adds = crate::pending_add_rows(s.edits.pending_actions());
                    if row_idx >= real_rows + adds.len() {
                        return Cell::text("");
                    }
                    let editable = !s.pk_column.is_empty();
                    let is_pending_new = row_idx >= real_rows;
                    if column_id == "__actions" {
                        if !editable {
                            return Cell::text("");
                        }
                        let pending_delete = (!is_pending_new)
                            .then(|| row_pk_at(page, &s.pk_column, row_idx))
                            .flatten()
                            .is_some_and(|pk| marked_for_delete(s.edits.pending_actions(), &pk));
                        let index = row_idx;
                        let button = Button::new("Delete row")
                            .variant(ButtonVariant::Danger)
                            .control_size(ControlSize::Regular)
                            .pressed(pending_delete)
                            .on_press(move |s: &mut State| crate::mark_row_delete(s, index))
                            .build(&cell_k)
                            .key(format!("row-delete-{row_idx}"));
                        return Cell::el(button);
                    }
                    if column_id == "__row" {
                        if is_pending_new {
                            return Cell::text("+").mono().color(cell_k.c.warning.fg);
                        }
                        let pending_delete = row_pk_at(page, &s.pk_column, row_idx)
                            .is_some_and(|pk| marked_for_delete(s.edits.pending_actions(), &pk));
                        let number = format!("{}", offset + row_idx as u64 + 1);
                        return if pending_delete {
                            Cell::text(format!("✕ {number}"))
                                .mono()
                                .color(cell_k.c.danger.fg)
                        } else {
                            Cell::text(number).mono().muted()
                        };
                    }
                    let Some(column_idx) = page
                        .result
                        .columns
                        .iter()
                        .position(|column| column.name == column_id)
                    else {
                        return Cell::text("");
                    };
                    let is_pk = editable && s.pk_column == column_id;
                    if editable && s.editing_cell == Some((row_idx, column_idx)) {
                        let editor = TextInput::new(&s.cell_edit)
                            .label(format!("Edit {column_id}"))
                            .width(None)
                            .on_edit(|s: &mut State| &mut s.cell_edit)
                            .on_key_preview(|s: &mut State, ev: &KeyEvent, _: &mut Tx| {
                                crate::cell_edit_key(s, ev)
                            })
                            .on_blur(|s: &mut State, _: &mut Tx| crate::confirm_cell_edit(s))
                            .build(&cell_k)
                            .key("cell-editor");
                        return Cell::el(editor);
                    }
                    if is_pending_new {
                        let add_index = row_idx - real_rows;
                        let Some(values) = adds.get(add_index) else {
                            return Cell::text("");
                        };
                        let value = values
                            .iter()
                            .find(|(name, _)| name == column_id)
                            .map(|(_, value)| value);
                        let (display, is_null) = match value {
                            None | Some(SqlValue::Null) => ("NULL".to_string(), true),
                            Some(value) => (format_value(value), false),
                        };
                        if !editable {
                            return if is_null {
                                Cell::el(null_text(&cell_k)).label("NULL")
                            } else {
                                Cell::text(display).mono()
                            };
                        }
                        let color = if is_null {
                            cell_k.c.text_muted
                        } else {
                            cell_k.c.warning.fg
                        };
                        let content = grid_value_el(&display, is_null, color, is_pk, &cell_k);
                        let target = el()
                            .key(format!("cell-{row_idx}-{column_id}"))
                            .w_full()
                            .min_w(0.0)
                            .on_double_press(move |s: &mut State, tx: &mut Tx| {
                                crate::begin_cell_edit(s, row_idx, column_idx);
                                tx.focus_when_shown("cell-editor", false);
                            })
                            .child(content);
                        return Cell::el(target).label(format!("{display} new row"));
                    }
                    let Some(row) = page.result.rows.get(row_idx) else {
                        return Cell::text("");
                    };
                    let pending_delete = editable
                        && row_pk_at(page, &s.pk_column, row_idx)
                            .is_some_and(|pk| {
                                marked_for_delete(s.edits.pending_actions(), &pk)
                            });
                    let row_pk = editable
                        .then(|| {
                            page.result
                                .columns
                                .iter()
                                .position(|column| column.name == s.pk_column)
                                .and_then(|pk_idx| row.get(pk_idx))
                        })
                        .flatten();
                    let pending = match row_pk {
                        Some(pk) => s.edits.actions().iter().rev().find_map(|action| match action {
                            EditAction::SetCell {
                                row_pk,
                                column,
                                new_value,
                            } if row_pk == pk && column == column_id => Some(new_value),
                            _ => None,
                        }),
                        None => None,
                    };
                    let (display, is_null) = match pending.or_else(|| row.get(column_idx)) {
                        None | Some(SqlValue::Null) => ("NULL".to_string(), true),
                        Some(value) => (format_value(value), false),
                    };
                    if !editable {
                        return if is_null {
                            Cell::el(null_text(&cell_k)).label("NULL")
                        } else {
                            Cell::text(display).mono()
                        };
                    }
                    let color = if pending_delete {
                        cell_k.c.danger.fg
                    } else if pending.is_some() {
                        cell_k.c.warning.fg
                    } else if is_null {
                        cell_k.c.text_muted
                    } else {
                        cell_k.c.text_base
                    };
                    let content = grid_value_el(&display, is_null, color, is_pk, &cell_k);
                    let target = el()
                        .key(format!("cell-{row_idx}-{column_id}"))
                        .w_full()
                        .min_w(0.0)
                        .on_double_press(move |s: &mut State, tx: &mut Tx| {
                            crate::begin_cell_edit(s, row_idx, column_idx);
                            tx.focus_when_shown("cell-editor", false);
                        })
                        .child(content);
                    let mut cell = Cell::el(target);
                    if pending_delete {
                        cell = cell.label(format!("{display} marked for deletion"));
                    } else if pending.is_some() {
                        cell = cell.label(format!("{display} pending"));
                    }
                    cell
                })
                .build(s, k)
                .grow(1.0)
                .min_h(0.0);

            let start = if page.total_rows == 0 { 0 } else { offset + 1 };
            let end = (offset + page.result.rows.len() as u64).min(page.total_rows);
            let prev_disabled = *offset == 0;
            let next_disabled = offset + crate::PAGE_SIZE >= page.total_rows;
            let pagination = row()
                .key("browse-pagination")
                .w_full()
                .h(32.0)
                .px(12.0)
                .gap(6.0)
                .center_y()
                .border_sides([0.0, 0.0, 1.0, 0.0], k.c.border_muted)
                .child(
                    text(format!("{start}–{end} of {}", page.total_rows))
                        .key("browse-range")
                        .font(k.ty.mono)
                        .color(k.c.text_muted),
                )
                .child(el().grow(1.0))
                .child(
                    Button::new("Export")
                        .variant(ButtonVariant::Ghost)
                        .control_size(ControlSize::Regular)
                        .on_press(|s: &mut State| {
                            crate::open_export_dialog(s, ExportSource::Browse)
                        })
                        .build(k)
                        .key("export"),
                )
                .child(
                    Button::new("Import")
                        .variant(ButtonVariant::Ghost)
                        .control_size(ControlSize::Regular)
                        .disabled(s.pk_column.is_empty())
                        .on_press(|s: &mut State| crate::open_import_dialog(s))
                        .build(k)
                        .key("open-import"),
                )
                .child(
                    Button::new("Previous")
                        .variant(ButtonVariant::Ghost)
                        .control_size(ControlSize::Regular)
                        .disabled(prev_disabled)
                        .on_press(|s: &mut State| crate::browse_prev(s))
                        .build(k)
                        .key("browse-prev"),
                )
                .child(
                    Button::new("Next")
                        .variant(ButtonVariant::Ghost)
                        .control_size(ControlSize::Regular)
                        .disabled(next_disabled)
                        .on_press(|s: &mut State| crate::browse_next(s))
                        .build(k)
                        .key("browse-next"),
                );

            let mut pane = shell(format!("{}.{}", target.schema, target.name));
            if s.edits.is_dirty() {
                let (mut cells, mut new_rows, mut deletes) = (0usize, 0usize, 0usize);
                for action in s.edits.pending_actions() {
                    match action {
                        EditAction::SetCell { .. } => cells += 1,
                        EditAction::AddRow { .. } => new_rows += 1,
                        EditAction::DeleteRow { .. } => deletes += 1,
                    }
                }
                let mut parts = Vec::new();
                if cells > 0 {
                    parts.push(format!("{cells} {}", if cells == 1 { "cell" } else { "cells" }));
                }
                if new_rows > 0 {
                    parts.push(format!(
                        "{new_rows} new {}",
                        if new_rows == 1 { "row" } else { "rows" }
                    ));
                }
                if deletes > 0 {
                    parts.push(format!(
                        "{deletes} {}",
                        if deletes == 1 { "delete" } else { "deletes" }
                    ));
                }
                let edit_bar = row()
                    .key("edit-bar")
                    .w_full()
                    .h(32.0)
                    .px(12.0)
                    .gap(6.0)
                    .center_y()
                    .child(
                        text(parts.join(", "))
                            .key("pending-count")
                            .font(k.ty.small_medium)
                            .color(k.c.warning.fg)
                            .grow(1.0),
                    )
                    .child(
                        Button::new("Commit")
                            .variant(ButtonVariant::Submit)
                            .control_size(ControlSize::Regular)
                            .on_press(|s: &mut State| crate::commit_edits(s))
                            .build(k)
                            .key("commit-edits"),
                    )
                    .child(
                        Button::new("Rollback")
                            .variant(ButtonVariant::Ghost)
                            .control_size(ControlSize::Regular)
                            .on_press(|s: &mut State| crate::rollback_edits(s))
                            .build(k)
                            .key("rollback-edits"),
                    );
                pane = pane.child(edit_bar);
            }
            if let Some(message) = &s.edit_error {
                pane = pane.child(
                    col().w_full().px(12.0).pt(4.0).child(
                        text(message.clone())
                            .key("edit-error")
                            .font(k.ty.small)
                            .color(k.c.danger.fg)
                            .wrap(),
                    ),
                );
            }
            pane.child(pagination).child(grid)
        }
    }
}

fn erd_pane(s: &State, cx: &Cx<State>, k: &rune_kit::Kit) -> El {
    let viewport = cx.layout_size("erd-graph").unwrap_or([800.0, 560.0]);
    let mut tables: BTreeMap<String, Vec<ColumnEntry>> = BTreeMap::new();
    if let CatalogState::Loaded(snapshot) = &s.catalog {
        for schema in &snapshot.catalog {
            for table in &schema.tables {
                tables.insert(
                    format!("{}.{}", schema.name, table.name),
                    table.columns.clone(),
                );
            }
        }
    }
    let mut graph = NodeGraph::new(|s: &mut State| &mut s.erd)
        .key("erd-graph")
        .label("Entity relationship diagram")
        .read_only(false)
        .edge_width(1.5)
        .port_hit_size(26.0)
        .show_edge_labels(false)
        .node_view(move |node, ctx, k| {
            let columns = tables
                .get(node.id.as_str())
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            table_card(node, ctx, k, columns)
        })
        .build(&s.erd, viewport, k);
    fix_erd_graph_a11y(&mut graph);
    col()
        .key("erd-pane")
        .grow(1.0)
        .h_full()
        .min_w(0.0)
        .min_h(0.0)
        .fill(k.c.bg_base)
        .px(16.0)
        .py(12.0)
        .gap(10.0)
        .child(
            row()
                .key("erd-header")
                .w_full()
                .gap(8.0)
                .center_y()
                .child(
                    text("Entity relationship diagram")
                        .font(k.ty.ui_medium)
                        .color(k.c.text_base)
                        .grow(1.0),
                )
                .child(
                    Button::new("Back")
                        .variant(ButtonVariant::Neutral)
                        .on_press(|s: &mut State| crate::close_erd(s))
                        .build(k)
                        .key("close-erd"),
                ),
        )
        .child(graph)
}

/// Works around the upstream node graph's focusable role="group" containers: the WCAG audit
/// flags focusable non-interactive roles. The canvas acts as an application region and each node
/// is an item in that region.
fn fix_erd_graph_a11y(el: &mut El) {
    if let Some(key) = el.key_ref() {
        if key == "erd-graph" {
            el.set_role("application");
        } else if key.starts_with("erd-graph:node:") {
            el.set_role("listitem");
        }
    }
    for child in &mut el.children {
        fix_erd_graph_a11y(child);
    }
}

fn table_card(
    node: &GraphNode,
    ctx: NodeRenderCtx,
    k: &rune_kit::Kit,
    columns: &[ColumnEntry],
) -> El {
    let [w, h] = node.size;
    let border_width = if ctx.selected || ctx.dragging { 1.5 } else { 1.0 };
    let border_color = if ctx.selected || ctx.dragging {
        k.c.border_focus
    } else {
        k.c.border_base
    };
    let header = row()
        .w_full()
        .h(30.0)
        .px(10.0)
        .gap(6.0)
        .center_y()
        .fill(k.c.layer_02)
        .child(
            text(node.title.clone())
                .font(k.ty.ui_medium)
                .color(k.c.text_base)
                .grow(1.0)
                .shrink()
                .nowrap()
                .truncate()
                .unselectable(),
        );
    let divider = el().w_full().h(1.0).fill(k.c.border_muted).a11y_hidden();
    let mut body = col().w_full().gap(0.0).py(4.0);
    for column in columns.iter().take(crate::ERD_VISIBLE_COLUMNS) {
        let mut info = row().w_full().h(20.0).px(10.0).gap(6.0).center_y();
        if column.primary_key {
            info = info.child(
                text("PK")
                    .font(k.ty.small_medium)
                    .color(k.c.icon_accent)
                    .nowrap()
                    .unselectable(),
            );
        }
        info = info
            .child(
                text(column.name.clone())
                    .font(k.ty.mono)
                    .color(k.c.text_base)
                    .grow(1.0)
                    .shrink()
                    .nowrap()
                    .truncate()
                    .unselectable(),
            )
            .child(
                text(column.data_type.clone())
                    .font(k.ty.small)
                    .color(k.c.text_muted)
                    .nowrap()
                    .truncate()
                    .unselectable(),
            );
        body = body.child(info);
    }
    if columns.len() > crate::ERD_VISIBLE_COLUMNS {
        let more = format!("+{} more", columns.len() - crate::ERD_VISIBLE_COLUMNS);
        body = body.child(
            el().w_full().h(16.0).px(10.0).child(
                text(more)
                    .font(k.ty.small)
                    .color(k.c.text_muted)
                    .nowrap()
                    .unselectable(),
            ),
        );
    }
    el().size(w, h)
        .radius(k.radius.md)
        .fill(k.c.layer_01)
        .border(border_width, border_color)
        .hover_border(if ctx.selected {
            k.c.border_focus
        } else {
            k.c.border_strong
        })
        .clip_soft(0.0)
        .child(
            col()
                .w_full()
                .h_full()
                .child(header)
                .child(divider)
                .child(body),
        )
}

fn format_value(value: &SqlValue) -> String {
    match value {
        SqlValue::Null => "NULL".into(),
        SqlValue::Bool(value) => value.to_string(),
        SqlValue::Int(value) => value.to_string(),
        SqlValue::Float(value) => value.to_string(),
        SqlValue::Text(value) | SqlValue::Other(value) => value.clone(),
        SqlValue::Bytes(bytes) => {
            let mut out = String::from("\\x");
            for byte in bytes {
                out.push_str(&format!("{byte:02x}"));
            }
            out
        }
    }
}
