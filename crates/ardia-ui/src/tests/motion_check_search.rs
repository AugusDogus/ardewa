use std::time::Duration;

use ardia_state::TabId;
use gpui::AppContext as _;
use gpui::{Bounds, Pixels, Quad, TestAppContext, VisualTestContext};

use super::support::Browser;
use crate::omnibox::Variant;
use crate::omnibox::motion::{self, CURRENT, Drive, MORPH, Spec};
use crate::primitives::tokens::Curve;
use crate::sidebar::motion_clock;

const FRAME: Duration = Duration::from_micros(16_667);
const SETTLE: usize = 6;
const PT: f32 = 0.5;
const ALPHA: f32 = 0.02;

#[derive(Clone, Copy, Debug, Default)]
pub struct Painted {
    pub alpha: f32,
    pub left: f32,
    pub top: f32,
    pub width: f32,
    pub height: f32,
    visible_width: f32,
    visible_height: f32,
}

#[derive(Clone, Copy, Debug)]
pub struct Shot {
    pub open: bool,
    pub variant: Variant,
    pub rows: usize,
    pub layout: Option<Bounds<Pixels>>,
    pub painted: Option<Painted>,
    pub field: Option<Bounds<Pixels>>,
    pub viewport: Option<f32>,
}

pub struct Film {
    pub phase: &'static str,
    pub shots: Vec<Shot>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Opener {
    CentredBar,
    ToolbarField,
    SidebarField,
    NewTabHero,
}

impl Opener {
    fn keys(self) -> &'static str {
        match self {
            Opener::NewTabHero => "cmd-t",
            Opener::CentredBar | Opener::ToolbarField | Opener::SidebarField => "cmd-l",
        }
    }

    fn variant(self) -> Variant {
        match self {
            Opener::CentredBar => Variant::Floating,
            Opener::ToolbarField => Variant::Panel,
            Opener::SidebarField => Variant::Dropdown,
            Opener::NewTabHero => Variant::Hero,
        }
    }
}

pub struct SearchCase {
    pub name: &'static str,
    pub opener: Opener,
    pub spec: Spec,
}

pub const SEARCH_CASES: &[SearchCase] = &[
    SearchCase {
        name: "instant centered command bar",
        opener: Opener::CentredBar,
        spec: CURRENT,
    },
    SearchCase {
        name: "toolbar field B morph",
        opener: Opener::ToolbarField,
        spec: MORPH,
    },
    SearchCase {
        name: "new tab bar B morph",
        opener: Opener::NewTabHero,
        spec: MORPH,
    },
    SearchCase {
        name: "sidebar field B morph",
        opener: Opener::SidebarField,
        spec: MORPH,
    },
];

fn painted_panel(quads: &[Quad], layout: Bounds<Pixels>, scale: f32) -> Option<Painted> {
    let cx = f32::from(layout.center().x);
    let cy = f32::from(layout.center().y);
    let lw = f32::from(layout.size.width);
    quads
        .iter()
        .filter_map(|quad| {
            let left = quad.bounds.origin.x.0 / scale;
            let top = quad.bounds.origin.y.0 / scale;
            let width = quad.bounds.size.width.0 / scale;
            let height = quad.bounds.size.height.0 / scale;
            let alpha = quad.background.as_solid().map(|f| f.a)?;
            let centred =
                (left + width / 2.0 - cx).abs() < 2.0 && (top + height / 2.0 - cy).abs() < 2.0;
            let sized = width >= lw * 0.9 && width <= lw + 1.0;
            let visible = quad.bounds.intersect(&quad.content_mask.bounds);
            (alpha > 0.0 && quad.corner_radii.top_left.0 > 0.0 && centred && sized).then_some(
                Painted {
                    alpha,
                    left,
                    top,
                    width,
                    height,
                    visible_width: visible.size.width.0 / scale,
                    visible_height: visible.size.height.0 / scale,
                },
            )
        })
        .max_by(|a, b| (a.width * a.height).total_cmp(&(b.width * b.height)))
}

fn capture(browser: &Browser, cx: &mut TestAppContext) -> Shot {
    let (quads, scale) = cx
        .update_window(browser.handle.into(), |_, window, cx| {
            window.refresh();
            window.draw(cx).clear(cx);
            (window.painted_quads(), window.scale_factor())
        })
        .expect("the window is open");
    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    let layout = visual.debug_bounds("command-panel");
    let field = visual.debug_bounds("command-field");
    let viewport = visual
        .debug_bounds("command-suggestions-viewport")
        .map(|b| f32::from(b.size.height));
    let (open, variant, rows) = browser.view(cx, |v| {
        (
            v.panel.is_open(),
            v.panel.variant,
            v.panel.result.items.len(),
        )
    });
    Shot {
        open,
        variant,
        rows,
        layout,
        painted: layout.and_then(|l| painted_panel(&quads, l, scale)),
        field,
        viewport,
    }
}

fn step(cx: &mut TestAppContext) {
    motion_clock::advance(FRAME);
    cx.executor().advance_clock(FRAME);
    cx.run_until_parked();
}

fn roll(browser: &Browser, cx: &mut TestAppContext, frames: usize) -> Vec<Shot> {
    let mut shots = vec![capture(browser, cx)];
    for _ in 0..frames {
        step(cx);
        shots.push(capture(browser, cx));
    }
    shots
}

pub struct Script {
    pub open: Film,
    pub grow: Film,
    pub shrink: Film,
    pub close: Film,
    pub reopen: Film,
    pub closed_at_once: bool,
}

pub const GROW_TEXT: &str = "s";
pub const SHRINK_TEXT: &str = "ite3";

pub fn stage(cx: &mut TestAppContext, opener: Opener) -> Browser {
    let browser = Browser::open(cx);
    let setting = match opener {
        Opener::CentredBar => Some(("commandBarPlacement", "centred")),
        Opener::SidebarField => Some(("addressBar", "sidebar")),
        Opener::ToolbarField | Opener::NewTabHero => None,
    };
    if let Some((key, value)) = setting {
        browser.act(
            cx,
            ardia_state::Action::UpdateSettings {
                patch: ardia_state::settings::SettingsPatch::new().set(key, value),
                from_sync: false,
            },
        );
    }
    let tabs: Vec<TabId> = (0..9)
        .map(|i| browser.new_tab(cx, &format!("https://site{i}.test/page")))
        .collect();
    browser.act(
        cx,
        ardia_state::Action::ActivateTab {
            tab: tabs[3].clone(),
        },
    );
    browser.redraw(cx);
    browser
}

pub fn shoot(cx: &mut TestAppContext, case: &SearchCase) -> Script {
    let opener = case.opener;
    let browser = stage(cx, opener);
    motion_clock::step_by_hand();
    let frames = 16;
    roll(&browser, cx, SETTLE);
    browser.keys(cx, opener.keys());
    let open = Film {
        phase: "open",
        shots: roll(&browser, cx, frames),
    };
    browser.typed(cx, GROW_TEXT);
    let grow = Film {
        phase: "grow",
        shots: roll(&browser, cx, frames),
    };
    browser.typed(cx, SHRINK_TEXT);
    let shrink = Film {
        phase: "shrink",
        shots: roll(&browser, cx, frames),
    };
    if opener == Opener::NewTabHero {
        motion_clock::run_freely();
        return Script {
            open,
            grow,
            shrink,
            close: Film {
                phase: "close",
                shots: Vec::new(),
            },
            reopen: Film {
                phase: "reopen",
                shots: Vec::new(),
            },
            closed_at_once: true,
        };
    }
    browser.keys(cx, "escape");
    let closed_at_once = !browser.view(cx, |v| v.panel.is_open());
    let close = Film {
        phase: "close",
        shots: roll(&browser, cx, frames),
    };
    browser.keys(cx, opener.keys());
    let mut reopen = roll(&browser, cx, 3);
    browser.keys(cx, "escape");
    reopen.extend(roll(&browser, cx, 2).into_iter().skip(1));
    browser.keys(cx, opener.keys());
    reopen.extend(roll(&browser, cx, frames).into_iter().skip(1));
    motion_clock::run_freely();
    Script {
        open,
        grow,
        shrink,
        close,
        reopen: Film {
            phase: "reopen",
            shots: reopen,
        },
        closed_at_once,
    }
}

fn frames_for(ms: f32) -> usize {
    (ms / (FRAME.as_secs_f32() * 1000.0)).ceil() as usize
}

pub fn budget(drive: Drive) -> usize {
    match drive.spring {
        Some(response) => {
            let w = std::f32::consts::TAU / response;
            let mut t = 0.0f32;
            while (1.0 + w * t) * (-w * t).exp() > motion::REST_SLOP && t < 2.0 {
                t += 0.001;
            }
            frames_for(t * 1000.0) + 1
        }
        None => frames_for(drive.ms as f32) + 1,
    }
}

pub fn max_step(drive: Drive) -> f32 {
    let dt = FRAME.as_secs_f32();
    let curve = |t: f32| -> f32 {
        match drive.spring {
            Some(response) => {
                let w = std::f32::consts::TAU / response;
                1.0 - (1.0 + w * t) * (-w * t).exp()
            }
            None if drive.ms == 0 => 1.0,
            None => Curve::Enter.ease(t / (drive.ms as f32 / 1000.0)),
        }
    };
    (0..=400)
        .map(|i| {
            let t = i as f32 / 1000.0;
            curve(t + dt) - curve(t)
        })
        .fold(0.0, f32::max)
}

#[derive(Debug)]
pub struct Violation {
    pub case: &'static str,
    pub phase: &'static str,
    pub frame: usize,
    pub what: String,
}

impl std::fmt::Display for Violation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "[{} / {}] frame {}: {}",
            self.case, self.phase, self.frame, self.what
        )
    }
}

struct Series {
    case: &'static str,
    phase: &'static str,
    what: &'static str,
    values: Vec<f32>,
    slop: f32,
    drive: Drive,
}

impl Series {
    fn check(self, settle_by: usize) -> Vec<Violation> {
        let mut out = Vec::new();
        let Some(&end) = self.values.last() else {
            return out;
        };
        let start = self.values[0];
        let travel = (end - start).abs();
        if travel <= self.slop {
            return out;
        }
        let toward = (end - start).signum();
        let limit = if self.drive.instant() {
            f32::INFINITY
        } else {
            travel * max_step(self.drive) * 1.25 + self.slop
        };
        let mut started = false;
        let mut stalled: Option<usize> = None;
        let mut last_move = 0;
        for n in 1..self.values.len() {
            let (a, b) = (self.values[n - 1], self.values[n]);
            if (b - a) * toward < -self.slop {
                out.push(Violation {
                    case: self.case,
                    phase: self.phase,
                    frame: n,
                    what: format!(
                        "{} goes back from {a:.3} to {b:.3}, away from {end:.3}",
                        self.what
                    ),
                });
            }
            if (b - end) * toward > self.slop {
                out.push(Violation {
                    case: self.case,
                    phase: self.phase,
                    frame: n,
                    what: format!("{} overshoots to {b:.3} past {end:.3}", self.what),
                });
            }
            let step = (b - a).abs();
            if step > limit {
                out.push(Violation {
                    case: self.case,
                    phase: self.phase,
                    frame: n,
                    what: format!(
                        "{} jumps {step:.3} in one frame ({a:.3} to {b:.3}), the curve allows {limit:.3}",
                        self.what
                    ),
                });
            }
            if step > self.slop * 0.1 {
                if let Some(at) = stalled.filter(|_| step > self.slop) {
                    out.push(Violation {
                        case: self.case,
                        phase: self.phase,
                        frame: at,
                        what: format!(
                            "{} holds a frame at {a:.3}, then jumps {step:.3}: a dropped frame",
                            self.what
                        ),
                    });
                    stalled = None;
                }
                started = true;
                last_move = n;
            } else if started && stalled.is_none() && (b - end).abs() > self.slop {
                stalled = Some(n);
            }
        }
        if last_move > settle_by {
            out.push(Violation {
                case: self.case,
                phase: self.phase,
                frame: last_move,
                what: format!(
                    "{} still moves at frame {last_move}, its curve is done by frame {settle_by}",
                    self.what
                ),
            });
        }
        out
    }
}

fn alpha_of(shot: &Shot, rest: f32) -> f32 {
    shot.painted.map_or(0.0, |p| p.alpha / rest)
}

pub fn violations(case: &SearchCase, script: &Script) -> Vec<String> {
    let mut out = Vec::new();
    let spec = case.spec;
    let name = case.name;
    let rest = script
        .open
        .shots
        .last()
        .and_then(|s| s.painted)
        .map(|p| p.alpha);
    let Some(rest) = rest else {
        return vec![format!("[{name}] the panel never painted")];
    };
    let want_variant = case.opener.variant();
    let hero = case.opener == Opener::NewTabHero;
    if script.open.shots.last().map(|s| s.variant) != Some(want_variant) {
        out.push(format!(
            "[{name}] opened as {:?}, not {want_variant:?}",
            script.open.shots.last().map(|s| s.variant)
        ));
    }
    if case.opener == Opener::CentredBar {
        let first = script.open.shots.iter().find_map(|shot| shot.painted);
        let settled = script.open.shots.last().and_then(|shot| shot.painted);
        if !first.zip(settled).is_some_and(|(first, settled)| {
            (first.visible_width - settled.visible_width).abs() <= PT
                && (first.visible_height - settled.visible_height).abs() <= PT
        }) {
            out.push(format!(
                "[{name}] first visible panel {first:?} differed from the settled panel {settled:?}"
            ));
        }
    }
    let open_budget = budget(spec.open);
    let close_budget = budget(spec.close);
    let presence: &[&Film] = if hero {
        &[]
    } else {
        &[&script.open, &script.close]
    };
    for film in presence.iter().copied() {
        let opening = film.phase == "open";
        let drive = if opening { spec.open } else { spec.close };
        let opacity_drive = if opening && spec.from_field {
            Drive::INSTANT
        } else {
            drive
        };
        let settle = if opening { open_budget } else { close_budget };
        let series = |what, values, slop| Series {
            case: name,
            phase: film.phase,
            what,
            values,
            slop,
            drive,
        };
        let mut found = Vec::new();
        found.extend(
            Series {
                drive: opacity_drive,
                ..series(
                    "opacity",
                    film.shots.iter().map(|s| alpha_of(s, rest)).collect(),
                    ALPHA,
                )
            }
            .check(settle),
        );
        if spec.shrunk < 1.0 {
            let full = script
                .open
                .shots
                .last()
                .and_then(|s| s.painted)
                .map_or(1.0, |p| p.width);
            found.extend(
                series(
                    "scale",
                    film.shots
                        .iter()
                        .filter(|s| s.painted.is_some())
                        .map(|s| s.painted.map_or(1.0, |p| p.width / full))
                        .collect(),
                    0.002,
                )
                .check(settle),
            );
        }
        if spec.from_field || spec.from_edge {
            found.extend(
                series(
                    "box height",
                    film.shots
                        .iter()
                        .filter_map(|s| s.layout.map(|l| f32::from(l.size.height)))
                        .collect(),
                    PT,
                )
                .check(settle),
            );
            found.extend(
                series(
                    "box width",
                    film.shots
                        .iter()
                        .filter_map(|s| s.layout.map(|l| f32::from(l.size.width)))
                        .collect(),
                    PT,
                )
                .check(settle),
            );
        }
        out.extend(found.into_iter().map(|v| v.to_string()));
        if !opening && film.shots.last().is_some_and(|s| s.painted.is_some()) {
            out.push(format!(
                "[{name}] close: the panel is still painted after {} frames",
                film.shots.len()
            ));
        }
    }
    if !script.closed_at_once {
        out.push(format!(
            "[{name}] Escape left the panel open while it animated"
        ));
    }
    let close_frames = script
        .close
        .shots
        .iter()
        .rposition(|s| s.painted.is_some())
        .unwrap_or(0);
    let open_frames = {
        let shots = &script.open.shots;
        let last = shots.last().and_then(|s| s.painted);
        shots
            .iter()
            .rposition(|s| match (s.painted, last) {
                (Some(p), Some(l)) => {
                    (p.alpha - l.alpha).abs() > 0.002
                        || (p.width - l.width).abs() > 0.05
                        || (p.height - l.height).abs() > 0.05
                }
                _ => true,
            })
            .map_or(0, |n| n + 1)
    };
    if !hero && !spec.open.instant() && close_frames >= open_frames {
        out.push(format!("[{name}] close takes {close_frames} frames, open takes {open_frames}: close must be faster"));
    }
    for (before, film) in [(&script.open, &script.grow), (&script.grow, &script.shrink)] {
        let rows: Vec<usize> = film.shots.iter().map(|s| s.rows).collect();
        let field_tops: Vec<f32> = film
            .shots
            .iter()
            .filter_map(|s| s.field.map(|f| f32::from(f.top())))
            .collect();
        if field_tops.len() != film.shots.len() {
            out.push(format!("[{name}] {}: the field went missing", film.phase));
        }
        if let (Some(min), Some(max)) = (
            field_tops.iter().copied().reduce(f32::min),
            field_tops.iter().copied().reduce(f32::max),
        ) && max - min > 0.01
        {
            out.push(format!(
                "[{name}] {}: the field moved {:.2}pt while the box resized",
                film.phase,
                max - min
            ));
        }
        let panel_tops: Vec<f32> = film
            .shots
            .iter()
            .filter_map(|s| s.painted.map(|p| p.top))
            .collect();
        if let (Some(min), Some(max)) = (
            panel_tops.iter().copied().reduce(f32::min),
            panel_tops.iter().copied().reduce(f32::max),
        ) && max - min > 0.01
        {
            out.push(format!(
                "[{name}] {}: the box's top edge moved {:.2}pt",
                film.phase,
                max - min
            ));
        }
        let heights: Vec<f32> = film
            .shots
            .iter()
            .map(|s| s.painted.map_or(0.0, |p| p.height))
            .collect();
        let found = Series {
            case: name,
            phase: film.phase,
            what: "box height",
            values: heights.clone(),
            slop: PT,
            drive: spec.resize,
        }
        .check(budget(spec.resize));
        out.extend(found.into_iter().map(|v| v.to_string()));
        let moved = before
            .shots
            .last()
            .and_then(|s| s.painted)
            .map(|p| p.height)
            .zip(heights.last())
            .is_some_and(|(a, b)| (a - b).abs() > 1.0);
        let counted = before.shots.last().map(|s| s.rows) != rows.last().copied();
        if !moved || !counted {
            out.push(format!("[{name}] {}: rows {rows:?} and heights {:?}..{:?} did not change, nothing was checked", film.phase, heights.first(), heights.last()));
        }
        if !spec.resize.instant()
            && heights
                .windows(2)
                .filter(|w| (w[1] - w[0]).abs() > 0.05)
                .count()
                < 3
        {
            out.push(format!(
                "[{name}] {}: the box jumped instead of resizing ({heights:?})",
                film.phase
            ));
        }
    }
    let shots = &script.reopen.shots;
    let alphas: Vec<f32> = shots.iter().map(|s| alpha_of(s, rest)).collect();
    let reversal = 5;
    if !hero && alphas.len() > reversal + 2 && !spec.close.instant() {
        let at_close = alphas[reversal - 1];
        let after = alphas[reversal];
        if spec.fades && at_close > 0.99 {
            out.push(format!(
                "[{name}] reopen: the close never started ({alphas:?})"
            ));
        }
        let limit = max_step(spec.open).max(max_step(spec.close)) * 1.25 + ALPHA;
        if spec.fades && (after - at_close).abs() > limit && !spec.open.instant() {
            out.push(format!("[{name}] reopen: opacity jumps {at_close:.3} → {after:.3}, it must reverse from where it is"));
        }
        if !spec.open.instant() {
            for n in reversal + 1..alphas.len() {
                if alphas[n] + ALPHA < alphas[n - 1] {
                    out.push(format!(
                        "[{name}] reopen: opacity falls at frame {n} after the reopen ({alphas:?})"
                    ));
                }
            }
        }
        if alphas.last().is_none_or(|a| (a - 1.0).abs() > ALPHA) {
            out.push(format!(
                "[{name}] reopen: ends at opacity {:?}",
                alphas.last()
            ));
        }
    }
    out
}

fn dump(name: &str, script: &Script) {
    if std::env::var_os("ARDIA_MOTION_DUMP").is_none() {
        return;
    }
    for film in [
        &script.open,
        &script.grow,
        &script.shrink,
        &script.close,
        &script.reopen,
    ] {
        eprintln!("== {name} / {}", film.phase);
        for (n, s) in film.shots.iter().enumerate() {
            eprintln!(
                "  {n:2} open {} {:?} rows {} painted {:?} layout {:?} field {:?} viewport {:?}",
                s.open,
                s.variant,
                s.rows,
                s.painted.map(|p| (
                    format!("a{:.3}", p.alpha),
                    format!("x{:.1}", p.left),
                    format!("y{:.1}", p.top),
                    format!("w{:.1}", p.width),
                    format!("h{:.1}", p.height)
                )),
                s.layout
                    .map(|l| (f32::from(l.size.width), f32::from(l.size.height))),
                s.field.map(|f| f32::from(f.top())),
                s.viewport
            );
        }
    }
}

pub fn check(cx: &mut TestAppContext, name: &str) {
    let case = SEARCH_CASES
        .iter()
        .find(|c| c.name == name)
        .unwrap_or_else(|| panic!("no search motion case named {name:?}"));
    let script = shoot(cx, case);
    dump(name, &script);
    let found = violations(case, &script);
    assert!(
        found.is_empty(),
        "{} search motion violation(s):\n{}",
        found.len(),
        found.join("\n")
    );
}

macro_rules! search_cases {
    ($($test:ident => $name:literal),* $(,)?) => {
        $(
            #[gpui::test]
            fn $test(cx: &mut TestAppContext) {
                check(cx, $name);
            }
        )*

        #[test]
        fn every_search_case_in_the_table_has_a_test() {
            let tested: &[&str] = &[$($name),*];
            for case in SEARCH_CASES {
                assert!(tested.contains(&case.name), "{:?} has no test", case.name);
            }
        }
    };
}

search_cases! {
    the_centered_command_bar_opens_and_closes_in_one_frame => "instant centered command bar",
    the_toolbar_field_b_morph_moves_cleanly => "toolbar field B morph",
    the_new_tab_bar_b_morph_moves_cleanly => "new tab bar B morph",
    the_sidebar_field_b_morph_moves_cleanly => "sidebar field B morph",
}

#[gpui::test]
fn dismissing_the_centered_bar_clears_the_previous_dropdown(cx: &mut TestAppContext) {
    let browser = stage(cx, Opener::SidebarField);
    browser.act(
        cx,
        ardia_state::Action::UpdateSettings {
            patch: ardia_state::settings::SettingsPatch::new().set("newTabOpens", "commandBar"),
            from_sync: false,
        },
    );
    motion_clock::step_by_hand();
    browser.keys(cx, "cmd-l");
    let dropdown = roll(&browser, cx, SETTLE).pop().unwrap();
    assert_eq!(dropdown.variant, Variant::Dropdown);
    assert!(dropdown.painted.is_some());
    browser.keys(cx, "cmd-t");
    let floating = capture(&browser, cx);
    assert_eq!(floating.variant, Variant::Floating);
    assert!(floating.painted.is_some());
    browser.keys(cx, "escape");
    assert!(
        roll(&browser, cx, 8)
            .iter()
            .all(|frame| frame.painted.is_none())
    );

    browser.keys(cx, "cmd-l");
    assert!(roll(&browser, cx, SETTLE).last().unwrap().painted.is_some());
    browser
        .handle
        .update(cx, |view, window, cx| {
            view.run_command("newTab", window, cx);
            assert_eq!(view.panel.variant, Variant::Floating);
            view.run_command("closeTab", window, cx);
            assert!(!view.panel.is_open());
        })
        .unwrap();
    let closed = roll(&browser, cx, 8);
    motion_clock::run_freely();
    assert!(closed.iter().all(|frame| frame.painted.is_none()));
}

#[test]
fn the_checker_catches_an_overshoot_a_jump_and_a_dropped_frame() {
    let out = Series {
        case: "synthetic",
        phase: "open",
        what: "height",
        values: vec![0.0, 40.0, 90.0, 104.0, 100.0],
        slop: PT,
        drive: Drive::timed(140),
    }
    .check(10);
    assert!(out.iter().any(|v| v.what.contains("overshoots")), "{out:?}");
    let out = Series {
        case: "synthetic",
        phase: "open",
        what: "height",
        values: vec![0.0, 100.0, 100.0],
        slop: PT,
        drive: Drive::timed(140),
    }
    .check(10);
    assert!(out.iter().any(|v| v.what.contains("jumps")), "{out:?}");
    let out = Series {
        case: "synthetic",
        phase: "open",
        what: "height",
        values: vec![0.0, 30.0, 30.0, 60.0, 80.0, 90.0, 100.0],
        slop: PT,
        drive: Drive::timed(140),
    }
    .check(10);
    assert!(
        out.iter().any(|v| v.what.contains("dropped frame")),
        "{out:?}"
    );
}
