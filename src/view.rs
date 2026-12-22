//! View built from `rune-kit` design-system components on the OpenCode theme.
//! Under `rune dev`, edits to function bodies in this file patch live without restarting.

use rune::{Cx, El, Tx, col, text};
use rune_kit::{Button, ButtonVariant, ControlSize, Select, Switch};

use crate::{MODELS, State};

pub fn view(s: &State, cx: &mut Cx<State>) -> El {
    let k = rune_theme_opencode::kit(cx.system_dark());
    let mut layer = Vec::new(); // anchored overlays (the Select menu) mount above the body

    let title = text(if s.on { "Lights on" } else { "Lights off" })
        .font(k.ty.ui_medium)
        .color(k.c.text_base);

    let counter = Button::new(format!("Pressed {}×", s.presses))
        .variant(ButtonVariant::Contrast)
        .on_press(|s: &mut State| s.presses += 1)
        .build(k);

    let lights = Switch::new(s.on)
        .control_size(ControlSize::Regular)
        .key("lights")
        .label("Lights")
        .on_toggle(|s: &mut State| s.on = !s.on)
        .build(k);

    let model = Select::new("model", MODELS)
        .label("Model")
        .current(Some(&s.model))
        .open(s.open == Some("model"))
        .on_toggle(|s: &mut State| {
            s.open = if s.open == Some("model") { None } else { Some("model") }
        })
        .on_close(|s: &mut State| s.open = None)
        .on_choose(|s: &mut State, v: &str, _: &mut Tx| s.model = v.into())
        .build(k, &mut layer);

    let body = col()
        .w_full()
        .h_full()
        .center()
        .gap(16.0)
        .fill(k.c.page)
        .child(title)
        .child(counter)
        .child(lights)
        .child(model);

    // Mount the body with any open overlays above it.
    rune_kit::root(body, layer)
}
