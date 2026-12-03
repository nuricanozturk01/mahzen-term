//! Short, purposeful motion: a fade-in after start and after switching tab or workspace, a thin light sweeping
//! across the top once at start, overlays that rise a few pixels as they open, and the active tab's accent line growing
//! from its middle.
//!
//! Rules (CLAUDE.md): 150 to 200 ms, nothing while idle, nothing at all with `appearance.reduced_motion`. An effect
//! starts when something changes and ends by itself; frames are requested only while one runs, so an idle app draws
//! nothing and uses no CPU.

use std::time::{Duration, Instant};

use mahzenterm_core::workspace::TabId;

/// How long a fade or a rise takes.
const FADE: Duration = Duration::from_millis(180);
/// How long the start-up fade lasts, and the sweep of light (a little longer than the fade).
const START_FADE: Duration = Duration::from_millis(320);
const START_SWEEP: Duration = Duration::from_millis(650);
/// How far an overlay rises while it opens (pixels), and how dark a switch fade starts (0..1).
const RISE_PX: f32 = 12.0;
const SWITCH_VEIL: f32 = 0.5;

/// Fast start, gentle stop.
fn ease_out(p: f32) -> f32 {
    1.0 - (1.0 - p.clamp(0.0, 1.0)).powi(3)
}

/// How far an effect that started at `at` has come after `dur` (0 to 1), or `None` once it is over.
fn progress(at: Option<Instant>, dur: Duration, now: Instant) -> Option<f32> {
    let p = now.saturating_duration_since(at?).as_secs_f32() / dur.as_secs_f32();
    (p < 1.0).then_some(p)
}

/// What was on screen when motion last looked, to notice changes.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Seen {
    tab: TabId,
    workspace: usize,
    overlay: bool,
}

pub struct Motion {
    reduced: bool,
    startup: Option<Instant>,
    switch: Option<Instant>,
    overlay: Option<Instant>,
    tab_grow: Option<(TabId, Instant)>,
    seen: Option<Seen>,
}

impl Motion {
    pub fn new(reduced: bool) -> Self {
        Self {
            reduced,
            startup: None,
            switch: None,
            overlay: None,
            tab_grow: None,
            seen: None,
        }
    }

    pub fn set_reduced(&mut self, reduced: bool) {
        self.reduced = reduced;
        if reduced {
            *self = Self::new(true);
        }
    }

    /// The program just started.
    pub fn start(&mut self, now: Instant) {
        if !self.reduced {
            self.startup = Some(now);
        }
    }

    /// Look at what is shown and start the effect for whatever changed since the last look.
    pub fn observe(&mut self, now: Instant, tab: TabId, workspace: usize, overlay: bool) {
        let now_seen = Seen {
            tab,
            workspace,
            overlay,
        };
        let Some(before) = self.seen.replace(now_seen) else {
            return; // the first look only notes the starting point
        };
        if self.reduced || before == now_seen {
            return;
        }
        if before.tab != tab || before.workspace != workspace {
            self.switch = Some(now);
            self.tab_grow = Some((tab, now));
        }
        if overlay && !before.overlay {
            self.overlay = Some(now);
        }
    }

    /// Whether any effect is still running (the app then asks for frames).
    pub fn active(&self, now: Instant) -> bool {
        !self.reduced
            && (progress(self.startup, START_SWEEP, now).is_some()
                || progress(self.switch, FADE, now).is_some()
                || progress(self.overlay, FADE, now).is_some()
                || self
                    .tab_grow
                    .is_some_and(|(_, t)| progress(Some(t), FADE, now).is_some()))
    }

    /// How opaque the cover over the content is (0 none, 1 all): it fades away to reveal the new content.
    pub fn veil(&self, now: Instant) -> f32 {
        let start = progress(self.startup, START_FADE, now).map_or(0.0, |p| 1.0 - ease_out(p));
        let switch =
            progress(self.switch, FADE, now).map_or(0.0, |p| SWITCH_VEIL * (1.0 - ease_out(p)));
        start.max(switch)
    }

    /// Where the sweep of light is across the width (0 left to 1 right), while it runs.
    pub fn sweep(&self, now: Instant) -> Option<f32> {
        progress(self.startup, START_SWEEP, now).map(ease_out)
    }

    /// How many pixels below its place an opening overlay still is.
    pub fn overlay_dy(&self, now: Instant) -> f32 {
        progress(self.overlay, FADE, now).map_or(0.0, |p| RISE_PX * (1.0 - ease_out(p)))
    }

    /// How much of its width the accent line of `tab` shows (1 when it is not growing).
    pub fn tab_line(&self, tab: TabId, now: Instant) -> f32 {
        match self.tab_grow {
            Some((t, at)) if t == tab => progress(Some(at), FADE, now).map_or(1.0, ease_out),
            _ => 1.0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn nothing_moves_until_something_changes_and_everything_ends_by_itself() {
        let t0 = Instant::now();
        let mut m = Motion::new(false);
        m.observe(t0, TabId(0), 0, false); // the first look is the starting point
        assert!(!m.active(t0), "idle: no frames wanted");
        assert_eq!(
            (m.veil(t0), m.overlay_dy(t0), m.sweep(t0)),
            (0.0, 0.0, None)
        );
        // Another tab: a fade and a growing line, over after the fade time.
        m.observe(t0, TabId(1), 0, false);
        assert!(m.active(t0 + ms(50)));
        assert!(m.veil(t0 + ms(10)) > 0.3, "starts covered");
        assert!(m.veil(t0 + ms(150)) < m.veil(t0 + ms(10)), "and clears");
        assert!(m.tab_line(TabId(1), t0 + ms(10)) < 0.5);
        assert_eq!(
            m.tab_line(TabId(0), t0 + ms(10)),
            1.0,
            "other tabs do not grow"
        );
        assert!(!m.active(t0 + ms(400)));
        assert_eq!(
            (m.veil(t0 + ms(400)), m.tab_line(TabId(1), t0 + ms(400))),
            (0.0, 1.0)
        );
    }

    #[test]
    fn a_workspace_switch_and_an_opening_overlay_each_have_their_effect() {
        let t0 = Instant::now();
        let mut m = Motion::new(false);
        m.observe(t0, TabId(0), 0, false);
        m.observe(t0, TabId(0), 1, false); // workspace changed, same tab id
        assert!(m.veil(t0 + ms(5)) > 0.0);
        m.observe(t0 + ms(500), TabId(0), 1, true); // an overlay opened
        assert!(m.overlay_dy(t0 + ms(505)) > 8.0, "starts low");
        assert!(m.overlay_dy(t0 + ms(700)) == 0.0, "and settles");
        // Closing it, or looking again without change, starts nothing.
        m.observe(t0 + ms(900), TabId(0), 1, false);
        m.observe(t0 + ms(901), TabId(0), 1, false);
        assert!(!m.active(t0 + ms(902)));
    }

    #[test]
    fn start_up_fades_in_and_sweeps_once() {
        let t0 = Instant::now();
        let mut m = Motion::new(false);
        m.start(t0);
        assert!(m.veil(t0) > 0.95, "begins fully covered");
        assert!(m.veil(t0 + ms(400)) == 0.0);
        let early = m.sweep(t0 + ms(100)).unwrap();
        let late = m.sweep(t0 + ms(500)).unwrap();
        assert!(early < late && late <= 1.0);
        assert!(m.sweep(t0 + ms(700)).is_none());
        assert!(!m.active(t0 + ms(700)));
    }

    #[test]
    fn reduced_motion_means_none_at_all() {
        let t0 = Instant::now();
        let mut m = Motion::new(true);
        m.start(t0);
        m.observe(t0, TabId(0), 0, false);
        m.observe(t0, TabId(1), 1, true);
        assert!(!m.active(t0));
        assert_eq!(
            (
                m.veil(t0),
                m.overlay_dy(t0),
                m.sweep(t0),
                m.tab_line(TabId(1), t0)
            ),
            (0.0, 0.0, None, 1.0)
        );
        // Turning it on later works; turning it on while an effect runs stops the effect.
        let mut m = Motion::new(false);
        m.start(t0);
        m.set_reduced(true);
        assert!(!m.active(t0));
    }
}
