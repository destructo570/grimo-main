//! View built from `rune-kit` design-system components on the OpenCode theme.
//! Under `rune dev`, edits to function bodies in this file patch live without restarting.

use rune::{Cx, El, Tx, col, row, text};
use rune_kit::{
    Button, ButtonVariant, Sidebar, SidebarHeader, SidebarRow, SidebarSection, Spinner,
};

use crate::model::ConnectionState;
use crate::State;

pub fn view(s: &State, cx: &mut Cx<State>) -> El {
    let k = rune_theme_opencode::kit(cx.system_dark());
    let layer: Vec<El> = Vec::new();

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

    let section = SidebarSection::new("Saved connections")
        .key("saved-connections")
        .count(s.conns.len())
        .rows(rows);
    let sidebar = Sidebar::new()
        .label("Saved connections")
        .header(SidebarHeader::new("Grimo").build(k))
        .section(section)
        .footer(footer)
        .build(k);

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

    rune_kit::root(body, layer)
}
