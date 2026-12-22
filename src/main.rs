#![forbid(unsafe_code)]

mod view;

use rune::AppSpec;

/// Demo options for the kit `Select`.
pub const MODELS: &[&str] = &["glm-5.3", "glm-5.3-air", "glm-5.4"];

#[derive(Default)]
pub struct State {
    /// The kit `Switch`.
    pub on: bool,
    /// Kit `Button` press count.
    pub presses: u32,
    /// Kit `Select` choice.
    pub model: String,
    /// Which keyed overlay is open; `Select` menus mount above the body.
    pub open: Option<&'static str>,
}

fn main() {
    rune::run(AppSpec::<State> {
        scenes: &[
            ("on", |s| s.on = true),
            ("menu", |s| s.open = Some("model")),
            ("picked", |s| {
                s.on = true;
                s.presses = 7;
                s.model = MODELS[2].into();
            }),
        ],
        ..AppSpec::new("Rune Boilerplate", (420.0, 320.0), State::default, view::view)
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Runtime};

    #[test]
    fn tapping_the_kit_switch_flips_state() {
        let env = Env { system_dark: true, scale: 2.0 };
        let mut rt = Runtime::new(State::default(), view::view, (420.0, 320.0), env);
        rt.frame(0.0);

        let (x, y) = rt.find("lights").unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        for _ in 0..3 {
            rt.frame(1.0 / 60.0);
        }
        assert!(rt.state.on, "tapping the switch should flip it on");
    }

    #[test]
    fn accessibility_audit_passes_in_every_scene() {
        let scenes: &[(&str, fn(&mut State))] = &[
            ("on", |s| s.on = true),
            ("menu", |s| s.open = Some("model")),
            ("picked", |s| {
                s.on = true;
                s.presses = 7;
                s.model = MODELS[2].into();
            }),
        ];
        for (name, apply) in scenes {
            let mut state = State::default();
            apply(&mut state);
            let env = Env { system_dark: true, scale: 2.0 };
            let mut rt = Runtime::new(state, view::view, (420.0, 320.0), env);
            rt.frame(0.0);
            let issues = rt.a11y_audit();
            assert!(issues.is_empty(), "scene {name}: {issues:?} a11y issues");
        }
    }
}
