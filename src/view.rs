//! View built from `rune-kit` design-system components on the OpenCode theme.
//! Under `rune dev`, edits to function bodies in this file patch live without restarting.

use std::borrow::Cow;

use rune::{Cx, El, Tx, col, row, text};
use rune_kit::{
    Button, ButtonVariant, Cell, Dialog, Field, Select, Sidebar, SidebarHeader, SidebarRow,
    SidebarSection, Spinner, Table, TableColumn, TextField, TextInput, Tree,
};

use crate::model::{BrowseState, CatalogState, ConnectionState, SqlValue};
use crate::{SchemaNode, State};

pub fn view(s: &State, cx: &mut Cx<State>) -> El {
    let k = rune_theme_opencode::kit(cx.system_dark());
    let mut layer: Vec<El> = Vec::new();

    let rows = s.conns.iter().map(|config| {
        let id = config.id;
        SidebarRow::new(config.name.clone())
            .subtitle(format!("{}:{}", config.host, config.port))
            .selected(s.selected == Some(id))
            .on_select(move |s: &mut State, _: &mut Tx| s.selected = Some(id))
            .build(k)
            .key(format!("conn-{}", id.0))
    });

    let mut footer = col().w_full().gap(6.0).child(
        Button::new("Connect")
            .variant(ButtonVariant::Submit)
            .disabled(!crate::can_connect(s))
            .on_press(|s: &mut State| crate::request_connect_selected(s))
            .build(k)
            .key("connect")
            .w_full(),
    );
    if matches!(s.conn, ConnectionState::Connected(_)) {
        footer = footer.child(
            Button::new("Disconnect")
                .variant(ButtonVariant::Neutral)
                .on_press(|s: &mut State| crate::request_disconnect(s))
                .build(k)
                .key("disconnect")
                .w_full(),
        );
    }
    if crate::can_connect(s) {
        footer = footer.child(
            row()
                .w_full()
                .gap(6.0)
                .child(
                    Button::new("Edit")
                        .variant(ButtonVariant::Neutral)
                        .on_press(|s: &mut State| crate::open_edit_dialog(s))
                        .build(k)
                        .key("edit-connection")
                        .grow(1.0),
                )
                .child(
                    Button::new("Delete")
                        .variant(ButtonVariant::Danger)
                        .on_press(|s: &mut State| crate::delete_selected(s))
                        .build(k)
                        .key("delete-connection")
                        .grow(1.0),
                ),
        );
    }
    footer = footer.child(
        Button::new("New")
            .variant(ButtonVariant::Neutral)
            .on_press(|s: &mut State| crate::open_new_dialog(s))
            .build(k)
            .key("new-connection")
            .w_full(),
    );

    let section = SidebarSection::new("Saved connections")
        .key("saved-connections")
        .count(s.conns.len())
        .rows(rows);

    let schema_body = if matches!(s.conn, ConnectionState::Connected(_)) {
        let mut schema = col()
            .key("schema-section")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .gap(6.0)
            .child(
                text("Schema")
                    .font(k.ty.ui)
                    .color(k.c.text_muted),
            );
        match &s.catalog {
            CatalogState::Loaded(_) => {
                let tree = Tree::new(
                    |s: &State| &s.schema_tree,
                    |s: &mut State| &mut s.schema_tree,
                    |node: &SchemaNode| node.label.as_str(),
                )
                .name("Schema")
                .on_select(|s: &mut State, id: &str, _: &mut Tx| {
                    let target = {
                        let CatalogState::Loaded(catalog) = &s.catalog else {
                            return;
                        };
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

    let mut sidebar_builder = Sidebar::new()
        .label("Saved connections")
        .header(SidebarHeader::new("Grimo").build(k))
        .section(section);
    if let Some(schema_body) = schema_body {
        sidebar_builder = sidebar_builder.body(schema_body);
    }
    let sidebar = sidebar_builder.footer(footer).build(k);

    let status = match &s.conn {
        ConnectionState::Disconnected => text("Not connected")
            .font(k.ty.body)
            .color(k.c.text_muted)
            .key("conn-status"),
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
        .px(32.0)
        .py(24.0)
        .gap(12.0)
        .child(
            text("Connection")
                .font(k.ty.ui)
                .color(k.c.text_muted),
        )
        .child(status);

    let pane_shell = |heading: String| {
        col()
            .key("browse-pane")
            .grow(1.0)
            .h_full()
            .min_w(0.0)
            .fill(k.c.bg_base)
            .px(32.0)
            .py(24.0)
            .gap(12.0)
            .child(text(heading).font(k.ty.ui).color(k.c.text_muted))
    };

    let main_pane = match &s.browse {
        BrowseState::Hidden => status_pane,
        BrowseState::Loading(target, _) => pane_shell(format!("{}.{}", target.schema, target.name))
            .child(
                row()
                    .key("browse-loading")
                    .gap(8.0)
                    .center_y()
                    .child(Spinner::new().essential(true).build(k))
                    .child(
                        text("Loading data…")
                            .font(k.ty.body)
                            .color(k.c.text_muted),
                    ),
            ),
        BrowseState::Failed(target, message) => pane_shell(format!(
            "{}.{}",
            target.schema, target.name
        ))
        .child(
            text(message.clone())
                .key("browse-error")
                .font(k.ty.body)
                .color(k.c.danger.fg)
                .wrap(),
        ),
        BrowseState::Loaded(target, offset, page) => {
            let mut table = Table::new(
                |s: &State| &s.browse_table,
                |s: &mut State| &mut s.browse_table,
                |s: &State| match &s.browse {
                    BrowseState::Loaded(_, _, page) => page.result.rows.len(),
                    _ => 0,
                },
                |_s: &State, row_idx| Cow::Owned(format!("row-{row_idx}")),
            )
            .key("browse-table")
            .column(
                TableColumn::new("__row", "#")
                    .label("Row")
                    .width(56.0)
                    .row_header(true),
            );
            for column in &page.result.columns {
                table = table.column(TableColumn::new(
                    column.name.clone(),
                    column.name.clone(),
                ));
            }
            let grid = table
                .cell(|s: &State, row_idx, column_id| {
                    let BrowseState::Loaded(_, offset, page) = &s.browse else {
                        return Cell::text("");
                    };
                    if column_id == "__row" {
                        return Cell::text(format!("{}", offset + row_idx as u64 + 1))
                            .mono()
                            .muted();
                    }
                    let Some(column_idx) = page
                        .result
                        .columns
                        .iter()
                        .position(|column| column.name == column_id)
                    else {
                        return Cell::text("");
                    };
                    match page.result.rows.get(row_idx).and_then(|row| row.get(column_idx)) {
                        None | Some(SqlValue::Null) => Cell::text("NULL").muted(),
                        Some(value) => Cell::text(format_value(value)),
                    }
                })
                .build(s, &k)
                .grow(1.0)
                .min_h(0.0);

            let start = if page.total_rows == 0 { 0 } else { offset + 1 };
            let end = (offset + page.result.rows.len() as u64).min(page.total_rows);
            let prev_disabled = *offset == 0;
            let next_disabled = offset + crate::PAGE_SIZE >= page.total_rows;
            let pagination = row()
                .key("browse-pagination")
                .gap(8.0)
                .center_y()
                .child(
                    text(format!("{start}–{end} of {}", page.total_rows))
                        .key("browse-range")
                        .font(k.ty.body)
                        .color(k.c.text_muted),
                )
                .child(
                    Button::new("Previous")
                        .variant(ButtonVariant::Neutral)
                        .disabled(prev_disabled)
                        .on_press(|s: &mut State| crate::browse_prev(s))
                        .build(k)
                        .key("browse-prev"),
                )
                .child(
                    Button::new("Next")
                        .variant(ButtonVariant::Neutral)
                        .disabled(next_disabled)
                        .on_press(|s: &mut State| crate::browse_next(s))
                        .build(k)
                        .key("browse-next"),
                );

            pane_shell(format!("{}.{}", target.schema, target.name))
                .child(grid)
                .child(pagination)
        }
    };

    let body = row()
        .w_full()
        .h_full()
        .fill(k.c.page)
        .child(
            col()
                .key("connections-pane")
                .w(300.0)
                .h_full()
                .fill(k.c.layer_01)
                .border(1.0, k.c.border_muted)
                .child(sidebar),
        )
        .child(main_pane);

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

        let form = col()
            .w_full()
            .gap(12.0)
            .child(
                TextField::new("Name", &draft.name)
                    .placeholder("Local dev")
                    .on_edit(|s: &mut State| &mut s.dialog.as_mut().expect("dialog open").name)
                    .build(k)
                    .key("draft-name"),
            )
            .child(
                TextField::new("Host", &draft.host)
                    .placeholder("localhost")
                    .on_edit(|s: &mut State| &mut s.dialog.as_mut().expect("dialog open").host)
                    .build(k)
                    .key("draft-host"),
            )
            .child(
                Field::new()
                    .label("Port")
                    .control(port.build(k).key("draft-port"))
                    .build(k),
            )
            .child(
                TextField::new("User", &draft.user)
                    .placeholder("postgres")
                    .on_edit(|s: &mut State| &mut s.dialog.as_mut().expect("dialog open").user)
                    .build(k)
                    .key("draft-user"),
            )
            .child(
                Field::new()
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
                    .build(k),
            )
            .child(
                TextField::new("Database", &draft.database)
                    .placeholder("postgres")
                    .on_edit(|s: &mut State| {
                        &mut s.dialog.as_mut().expect("dialog open").database
                    })
                    .build(k)
                    .key("draft-database"),
            )
            .child(
                Select::new("draft-ssl", &["disable", "prefer", "require", "verify-full"])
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
            .gap(8.0)
            .justify_end()
            .child(
                Button::new("Cancel")
                    .variant(ButtonVariant::Ghost)
                    .on_press(|s: &mut State| crate::close_dialog(s))
                    .build(k)
                    .key("dialog-cancel"),
            )
            .child(
                Button::new("Save")
                    .variant(ButtonVariant::Submit)
                    .disabled(!valid)
                    .on_press(|s: &mut State| crate::save_dialog(s))
                    .build(k)
                    .key("dialog-save"),
            )
            .child(
                Button::new("Connect")
                    .variant(ButtonVariant::Neutral)
                    .disabled(!valid)
                    .on_press(|s: &mut State| crate::connect_from_dialog(s))
                    .build(k)
                    .key("dialog-connect"),
            );

        Dialog::new("conn-dialog", title)
            .open(true)
            .close_button(false)
            .child(form)
            .footer(buttons)
            .on_close(|s: &mut State| crate::close_dialog(s))
            .build(k, &mut layer);
    }

    rune_kit::root(body, layer)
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
