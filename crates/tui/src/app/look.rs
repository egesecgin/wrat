//! The look screen: pick what the record screen shows, watching it change. Used
//! from settings and as a step of the intro.

use super::*;
use crate::config::Look;

pub const LOOK_ROWS: usize = 12;

/// The named starting points. Everything they set can still be changed by hand.
const PRESETS: [(&str, &str, bool, bool, bool); 4] = [
    // name, clock, meter, info, keys
    ("cockpit", "big", true, true, true),
    ("clean", "small", true, false, true),
    ("stage", "big", false, false, false),
    ("zen", "off", false, false, false),
];

fn matching_preset(look: &Look) -> Option<usize> {
    PRESETS.iter().position(|(_, clock, meter, info, keys)| {
        look.clock == *clock && look.meter == *meter && look.info == *info && look.keys == *keys
    })
}

fn cycle<'a>(items: &[&'a str], current: &str, dir: i32) -> &'a str {
    let n = items.len() as i32;
    let i = items.iter().position(|c| *c == current).unwrap_or(0) as i32;
    items[(i + dir).rem_euclid(n) as usize]
}

impl App {
    pub(crate) fn open_look(&mut self, from: Screen) {
        self.look_return = from;
        self.look_sel = 0;
        self.screen = Screen::Look;
    }

    /// (label, value) of every row, in order.
    pub fn look_rows(&self) -> Vec<(&'static str, String)> {
        let l = &self.cfg.look;
        let on = |b: bool| if b { "on" } else { "off" }.to_string();
        vec![
            (
                "style",
                matching_preset(l)
                    .map(|i| PRESETS[i].0.to_string())
                    .unwrap_or_else(|| "custom".into()),
            ),
            ("view", self.viz_modes[0].name().to_string()),
            ("system view", self.viz_modes[1].name().to_string()),
            ("theme", ui::theme::label(self.theme().name).to_string()),
            ("clock", l.clock.clone()),
            ("level meter", on(l.meter)),
            ("info line", on(l.info)),
            ("key hints", on(l.keys)),
            (
                "two sources",
                match l.split.as_str() {
                    _ if !self.cfg.desk.split => "one graph".to_string(),
                    "side" => "side by side".to_string(),
                    "stacked" => "stacked".to_string(),
                    _ => "auto".to_string(),
                },
            ),
            ("done animation", self.cfg.finish_label().to_string()),
            ("surprise me", on(self.cfg.randomize)),
            ("smoothness", format!("{} fps", l.fps)),
        ]
    }

    /// One-line explanation of the selected row.
    pub fn look_hint(&self) -> &'static str {
        match self.look_sel {
            0 => "a starting point: cockpit has everything, zen is only the graph",
            1 if self.cfg.randomize => "picking a view here turns surprise me off, so your pick stays",
            3 if self.cfg.randomize => "picking colors here turns surprise me off, so your pick stays",
            1 => "the graph while you record, try them all",
            2 => "the second graph when mic + system are shown as two graphs",
            3 => "colours of the whole window; terminal keeps your terminal's own, custom and follow the app use the app's colours",
            4 => "big digits beside the graph, in the top bar only, or no clock",
            5 => "level gauge and loudness history beside the graph",
            6 => "input, engine and model beside the graph",
            7 => "the key row along the bottom; the keys still work when hidden",
            8 => "mic + system as one graph, or two graphs and how they share the window",
            9 => "plays after every copy, p shows it again",
            10 if self.cfg.randomize => "on: every take rolls a new view and new colors, whatever is picked above",
            10 => "a new view and new colors for every take",
            _ => "lower is gentler on your GPU; the animation speed stays the same",
        }
    }

    /// Change the selected row by one step. Applies immediately, the preview is
    /// the confirmation.
    pub(crate) fn look_adjust(&mut self, dir: i32) {
        let step = |mode: VizMode| {
            let n = VizMode::ALL.len() as i32;
            let i = VizMode::ALL.iter().position(|m| *m == mode).unwrap_or(0) as i32;
            VizMode::ALL[(i + dir).rem_euclid(n) as usize]
        };
        self.look_both = self.look_sel == 2 || self.look_sel == 8;
        // A view or colors picked by hand is a decision. With surprise me on it
        // was thrown away on the very next take, which read as "wrat forgets
        // my look"; the pick now wins and surprise steps aside.
        if matches!(self.look_sel, 1..=3) {
            self.cfg.randomize = false;
        }
        match self.look_sel {
            0 => {
                let n = PRESETS.len() as i32;
                let i = matching_preset(&self.cfg.look)
                    .map(|i| i as i32)
                    .unwrap_or(-1);
                let (_, clock, meter, info, keys) = PRESETS[(i + dir).rem_euclid(n) as usize];
                let l = &mut self.cfg.look;
                l.clock = clock.to_string();
                l.meter = meter;
                l.info = info;
                l.keys = keys;
            }
            1 => self.set_view(0, step(self.viz_modes[0])),
            2 => self.set_view(1, step(self.viz_modes[1])),
            3 => self.step_theme(dir),
            4 => {
                self.cfg.look.clock =
                    cycle(&["big", "small", "off"], &self.cfg.look.clock, dir).to_string()
            }
            5 => self.cfg.look.meter = !self.cfg.look.meter,
            6 => self.cfg.look.info = !self.cfg.look.info,
            7 => self.cfg.look.keys = !self.cfg.look.keys,
            8 => {
                // "one" is desk.split off; the rest are layouts of two graphs.
                let now = if self.cfg.desk.split {
                    self.cfg.look.split.as_str()
                } else {
                    "one"
                };
                match cycle(&["one", "auto", "side", "stacked"], now, dir) {
                    "one" => self.cfg.desk.split = false,
                    layout => {
                        self.cfg.desk.split = true;
                        self.cfg.look.split = layout.to_string();
                    }
                }
                self.pane = 0;
            }
            9 => {
                let choices = ui::viz::finish_choices();
                let names: Vec<&str> = choices.iter().map(String::as_str).collect();
                self.cfg.finish_anim = cycle(&names, self.cfg.finish_label(), dir).to_string();
                self.look_finish = Some(self.roll_finish());
            }
            10 => self.cfg.randomize = !self.cfg.randomize,
            _ => {
                let n = cycle(&["30", "20", "15"], &self.cfg.look.fps.to_string(), dir);
                self.cfg.look.fps = n.parse().unwrap_or(30);
            }
        }
        self.cfg.save();
    }

    /// Returns false when the screen should close.
    pub(crate) fn key_look(&mut self, code: KeyCode) -> bool {
        match code {
            KeyCode::Up | KeyCode::Char('k') => {
                self.look_sel = self.look_sel.saturating_sub(1);
                self.look_both = self.look_sel == 2 || self.look_sel == 8;
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.look_sel = (self.look_sel + 1).min(LOOK_ROWS - 1);
                self.look_both = self.look_sel == 2 || self.look_sel == 8;
            }
            KeyCode::Left | KeyCode::Char('h') => self.look_adjust(-1),
            KeyCode::Right | KeyCode::Char('l') | KeyCode::Char(' ') => self.look_adjust(1),
            KeyCode::Char('p') => self.look_finish = Some(self.roll_finish()),
            KeyCode::Char('b') => self.look_both = !self.look_both,
            KeyCode::Esc | KeyCode::Enter | KeyCode::Char('q') => return false,
            _ => {}
        }
        true
    }
}
