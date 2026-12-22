//! View built from `rune-kit` design-system components on the OpenCode theme.
//! Under `rune dev`, edits to function bodies in this file patch live without restarting.

use rune::{Cx, El, Tx, col, row, text};
use rune_kit::{
    Button, ButtonVariant, Dialog, Field, Select, Sidebar, SidebarHeader, SidebarRow,
    SidebarSection, Spinner, TextField, TextInput, Tree,
};

use crate::model::{CatalogState, ConnectionState};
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
        .child(status_pane);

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
