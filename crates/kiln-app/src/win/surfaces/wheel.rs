//! The list of formats or tools over Kiln's window: the footer's
//! "Convert…", the pane's More, a row's Convert to… and Tools…, and
//! Ctrl+Enter open it. Which line is lit, its scrolling and its fade.
//!
//! The window draws no ring: the ring is the floating drag-wheel's alone.
//! The list keeps the wheel's model (`Wheel`, with `list_only` set) and its
//! motion (`WheelMotion`), which the floating wheel shares. What reaches
//! past it goes through `cx.out`: the animation timer and Help on F1. A
//! pick (a format converts at once) is handed back by `tick` as the list
//! starts to fade, for `App` to carry out. The list fades by itself
//! (`App::tick` drops it), so closing it needs nothing from `App`.

use std::collections::BTreeMap;

use super::*;

use crate::layout::Rect;
use crate::wheel::{self as ring, FlyoutPlace, FlyoutRow, HubLines, WheelMotion};

/// How far one notch of the mouse wheel scrolls More's list, in DIPs.
const SCROLL_NOTCH: f32 = 48.0;

/// What `App` works out before the wheel opens.
pub(in crate::win) struct Opening {
    pub wheel: Wheel,
    /// The files it acts on.
    pub paths: Vec<PathBuf>,
    /// Opened from the keyboard rather than by the pointer.
    pub keyboard: bool,
    /// What Kiln suggests on this wheel, once every file's facts are in.
    pub suggestion: Option<Suggestion>,
    /// The segment lit as it opens: the keyboard starts on one.
    pub hover: Option<Spot>,
    /// Where More's list may go: the window under the title bar.
    pub bounds: Rect,
    /// One file's likely size as each format, by extension, for the hub.
    pub estimates: BTreeMap<String, u64>,
}

/// The wheel while it is on screen.
pub(in crate::win) struct WheelUi {
    wheel: Wheel,
    /// The files it acts on.
    paths: Vec<PathBuf>,
    /// What is lit, More's list and the opening.
    motion: WheelMotion,
    closing: Option<Instant>,
    /// What was chosen, handed to `App` at the next tick.
    chosen: Option<Picked>,
    keyboard: bool,
    suggestion: Option<Suggestion>,
    bounds: Rect,
    /// How far More's list is scrolled.
    scroll: f32,
    estimates: BTreeMap<String, u64>,
}

/// What a tick of the clock did to the wheel.
pub(in crate::win) enum Tick {
    /// Nothing for `App` to do.
    Idle,
    /// It has faded out: `App` drops it.
    Gone,
    /// Something was chosen and the wheel has started to fade. `App`
    /// carries the pick out for `paths`.
    Picked {
        picked: Option<Picked>,
        paths: Vec<PathBuf>,
        keyboard: bool,
    },
}

/// What UI Automation reads of the list.
pub(in crate::win) struct WheelSeen<'a> {
    pub wheel: &'a Wheel,
    pub paths: &'a [PathBuf],
    pub hover: Option<Spot>,
    /// The list, while it is open: its lines and where they are.
    pub flyout: Option<(Vec<FlyoutRow<'a>>, FlyoutPlace)>,
}

impl WheelUi {
    /// The list, opened at `now`.
    pub fn new(opening: Opening, now: Instant) -> Self {
        debug_assert!(opening.wheel.list_only, "the window draws no ring");
        let motion = WheelMotion::starting_on(&opening.wheel, opening.hover, now);
        let mut ui = WheelUi {
            wheel: opening.wheel,
            paths: opening.paths,
            motion,
            closing: None,
            chosen: None,
            keyboard: opening.keyboard,
            suggestion: opening.suggestion,
            bounds: opening.bounds,
            scroll: 0.0,
            estimates: opening.estimates,
        };
        // Open from the start; from the keyboard it starts on the
        // suggestion, or the first line.
        ui.open_more(now, ui.keyboard);
        ui
    }

    /// It takes input: it is not fading.
    pub fn is_open(&self) -> bool {
        self.closing.is_none()
    }

    /// The wheel's kind: Convert or Tools.
    pub fn kind(&self) -> WheelKind {
        self.wheel.kind
    }

    /// What is lit now.
    pub fn lit(&self) -> Option<Spot> {
        self.motion.hover
    }

    /// Whether More's list is open.
    pub fn flyout_open(&self) -> bool {
        self.motion.flyout_open()
    }

    /// Whether it is open and waiting on `path`'s facts for a suggestion.
    pub fn awaits(&self, path: &Path) -> bool {
        self.is_open() && self.suggestion.is_none() && self.paths.iter().any(|p| p == path)
    }

    /// The wheel's kind and files, to work out what it suggests.
    pub fn subject(&self) -> (WheelKind, Vec<PathBuf>) {
        (self.wheel.kind, self.paths.clone())
    }

    /// The files it acts on.
    pub fn paths(&self) -> &[PathBuf] {
        &self.paths
    }

    /// The ring and More as they are now.
    #[cfg(test)]
    pub fn ring(&self) -> &Wheel {
        &self.wheel
    }

    /// What it offers changed while it was open, as when a video turns out
    /// to have no sound: the ring and More hold `items` and `flyout` from
    /// now on. More shuts and nothing stays lit, unless it was opened from
    /// the keyboard, which starts on the first segment again.
    pub fn restock(&mut self, items: Vec<ring::Item>, flyout: Vec<ring::Group>) {
        // The list holds everything in its groups.
        let (items, flyout) = (
            vec![],
            ring::all_groups(items, flyout, self.wheel.source_kind),
        );
        if self.wheel.items == items && self.wheel.flyout == flyout {
            return;
        }
        self.wheel.items = items;
        self.wheel.flyout = flyout;
        // Only formats still offered can be the footer's.
        let offered: Vec<String> = self
            .wheel
            .items
            .iter()
            .chain(self.wheel.more_items())
            .filter_map(|i| match &i.action {
                ring::Action::Convert(ext) => Some(ext.clone()),
                ring::Action::Tool(..) | ring::Action::Workflow(_) => None,
            })
            .collect();
        self.wheel.settable.retain(|e| offered.contains(e));
        self.motion.format = None;
        self.motion.set_hover(&self.wheel, None);
        // Still open, from the top; from the keyboard on its first line.
        self.open_more(Instant::now(), self.keyboard);
    }

    /// The suggestion arrived while the wheel was open. Nothing on it
    /// changes: it is where the keyboard starts in More.
    pub fn suggest(&mut self, s: Suggestion) {
        // The footer's options are for the suggestion when nothing is lit.
        if let kiln_core::Suggested::Convert(ext) = &s.action {
            if let Some(at) = self.wheel.settable.iter().position(|e| e == ext) {
                let ext = self.wheel.settable.remove(at);
                self.wheel.settable.insert(0, ext);
            }
        }
        self.suggestion = Some(s);
    }

    /// Where the suggestion is: its segment, or More and its line.
    fn marks(&self) -> Vec<Spot> {
        self.suggestion
            .as_ref()
            .map_or_else(Vec::new, |s| ring::marks(&self.wheel, &s.action))
    }

    /// Whether anything on it is moving at `now` and needs full frame
    /// rate: the opening, More's list, a fade or a pick.
    pub fn animating(&self, now: Instant, animations: bool) -> bool {
        self.motion.animating(now, animations) || self.closing.is_some() || self.chosen.is_some()
    }

    /// The options dialog's format for `spot`, as Tab or "Options…" opens
    /// it: its extension, the files and whether the wheel was opened from
    /// the keyboard. `None` when `spot` is no format. The footer row is for
    /// the format last lit if it has settings, else the suggested or the
    /// first that has.
    pub fn options_for(&self, spot: Option<Spot>) -> Option<(String, Vec<PathBuf>, bool)> {
        let ext = match spot {
            // The footer row: the format last lit, or else the one it falls
            // back to.
            Some(Spot::Options) => self
                .wheel
                .options_subject(self.motion.format)
                .map(str::to_owned),
            other => match ring::picked_options(&self.wheel, other)? {
                Picked::Options(ext) => Some(ext),
                _ => None,
            },
        }?;
        Some((ext, self.paths.clone(), self.keyboard))
    }

    /// More's lines as the list shows them: "Options…" last for the format
    /// last lit.
    fn rows(&self) -> Vec<FlyoutRow<'_>> {
        self.wheel.flyout_rows(self.motion.format)
    }

    /// Where More's list is, scrolled as it is.
    fn place(&self, rows: &[FlyoutRow]) -> FlyoutPlace {
        ring::flyout_place(&self.wheel, rows, self.bounds, self.scroll)
    }

    /// The line under `(x, y)`, if any.
    pub fn spot_at(&self, x: f32, y: f32) -> Option<Spot> {
        let rows = self.rows();
        let place = self.place(&rows);
        if place.rect.contains(x, y) {
            return ring::flyout_hit(&place, &rows, x, y);
        }
        None
    }

    /// Whether `(x, y)` is on the list, a line or not.
    fn on_flyout(&self, x: f32, y: f32) -> bool {
        let rows = self.rows();
        self.place(&rows).rect.contains(x, y)
    }

    /// Start to fade it out. True when that is new.
    pub fn close(&mut self, now: Instant) -> bool {
        if self.closing.is_some() {
            return false;
        }
        self.closing = Some(now);
        true
    }

    /// Open More's list, from the keyboard lighting its first line, or
    /// the suggestion's when it is in it.
    fn open_more(&mut self, now: Instant, by_key: bool) {
        self.motion.open_flyout(now);
        self.scroll = 0.0;
        if by_key {
            let rows = self.rows();
            let first = self
                .marks()
                .into_iter()
                .find(|m| matches!(m, Spot::Flyout(_)))
                .or_else(|| ring::flyout_step(&rows, None, 1));
            drop(rows);
            self.light_in_list(first);
        }
    }

    /// Light `spot` in More's list and scroll it into view.
    fn light_in_list(&mut self, spot: Option<Spot>) {
        self.motion.set_hover(&self.wheel, spot);
        let rows = self.rows();
        let place = self.place(&rows);
        if let Some(i) = rows
            .iter()
            .position(|r| ring::row_spot(r) == spot && spot.is_some())
        {
            self.scroll = place.scroll_to(i);
        }
    }

    /// Choose `spot`: More opens its list; anything else is picked, and
    /// the wheel starts to fade. `by_key` when Enter or Space chose it.
    /// True when something changed.
    pub fn choose(&mut self, spot: Spot, now: Instant, by_key: bool) -> bool {
        if !self.is_open() {
            return false;
        }
        if self.wheel.is_more_spot(spot) {
            self.open_more(now, by_key);
            return true;
        }
        let picked = match spot {
            Spot::Options => self
                .options_for(Some(spot))
                .map(|(ext, ..)| Picked::Options(ext)),
            _ => ring::picked(&self.wheel, spot),
        };
        let Some(picked) = picked else {
            return false;
        };
        self.motion.set_hover(&self.wheel, Some(spot));
        self.chosen = Some(picked);
        self.closing = Some(now);
        true
    }

    /// Point at `spot`. Returns whether anything changed.
    pub fn point(&mut self, spot: Option<Spot>, now: Instant) -> bool {
        self.motion.point(Some(&self.wheel), spot, now)
    }

    /// Hand back what was chosen, and drop a faded wheel.
    pub fn tick(&mut self, now: Instant, animations: bool) -> Tick {
        if let Some(picked) = self.chosen.take() {
            return Tick::Picked {
                picked: Some(picked),
                paths: self.paths.clone(),
                keyboard: self.keyboard,
            };
        }
        if self
            .closing
            .is_some_and(|t| anim::wheel_close(anim::elapsed_ms(t, now), animations) <= 0.0)
        {
            return Tick::Gone;
        }
        Tick::Idle
    }

    /// The footer's hint while it is open: one sentence for the lit
    /// format ("JPG. Photo that opens anywhere, about 85 KB."), or nothing,
    /// and the footer says what it did before.
    pub fn hint(&self, kiln: &Kiln) -> Option<String> {
        if !self.is_open() {
            return None;
        }
        // "(text and structure)" when every file becomes it by way of its text.
        let text_only = |ext: &str| model::text_only_for(kiln, &self.paths, ext);
        let one = self.paths.len() == 1;
        let estimate = |ext: &str| one.then(|| self.estimates.get(ext).copied()).flatten();
        ring::lit_footer(
            self.motion.hover.and_then(|spot| self.wheel.item(spot)),
            &text_only,
            &estimate,
        )
    }

    /// What the hub says now.
    fn hub(&self) -> HubLines {
        let one = self.paths.len() == 1;
        let estimate = |ext: &str| one.then(|| self.estimates.get(ext).copied()).flatten();
        self.wheel
            .hub_lines(self.motion.hover, self.paths.len(), &estimate)
    }

    /// Keys on the list: Up and Down move through it, Enter and Space
    /// choose, Esc and Left close it.
    fn list_key(&mut self, key: VIRTUAL_KEY, now: Instant) -> bool {
        let delta = match key {
            VK_DOWN => 1,
            VK_UP => -1,
            _ => 0,
        };
        match key {
            _ if delta != 0 => {
                let rows = self.rows();
                let from = self.motion.hover.filter(|s| !matches!(s, Spot::Inner(_)));
                let next = ring::flyout_step(&rows, from, delta);
                drop(rows);
                self.light_in_list(next);
            }
            VK_ESCAPE | VK_LEFT => {
                self.close(now);
            }
            VK_RETURN | VK_SPACE => {
                if let Some(spot) = self.motion.hover {
                    self.choose(spot, now, true);
                }
            }
            _ => return false,
        }
        true
    }
}

impl Surface for WheelUi {
    type View<'a> = WheelView<'a>;
    type A11y<'a> = WheelSeen<'a>;

    fn hit(&self, _cx: &Ctx, x: f32, y: f32) -> Option<ControlId> {
        self.spot_at(x, y).map(ControlId::Wheel)
    }

    /// Point the open wheel at whatever is under `(x, y)`. The hub
    /// selects nothing, so a drop there converts nothing. It takes every
    /// move.
    fn hover(&mut self, cx: &mut Ctx, x: f32, y: f32) -> Reply {
        if self.is_open() {
            let spot = self.spot_at(x, y);
            if self.point(spot, cx.now) {
                cx.out.animate = true;
            }
        }
        Reply::Taken
    }

    /// A press while the list is up, which takes every press. Off the
    /// list, it closes it.
    fn press(&mut self, cx: &mut Ctx, x: f32, y: f32) -> Reply {
        if self.is_open() {
            let changed = match self.spot_at(x, y) {
                Some(spot) => self.choose(spot, cx.now, false),
                // A heading in the list is a label, not a way out.
                None if self.on_flyout(x, y) => false,
                None => self.close(cx.now),
            };
            cx.out.animate |= changed;
        }
        Reply::Taken
    }

    /// Nothing acts on release: a choice is made by the press.
    fn release(&mut self, _cx: &mut Ctx, _x: f32, _y: f32) -> Reply {
        Reply::Pass
    }

    /// A key while a wheel is up. A fading wheel no longer takes keys.
    fn key(&mut self, cx: &mut Ctx, key: VIRTUAL_KEY, mods: Mods) -> Reply {
        // F1 opens help from the list or a wheel.
        if key == VK_F1 {
            cx.out.follow = Some(Follow::Help);
            return Reply::Taken;
        }
        if !self.is_open() {
            return Reply::Pass;
        }
        // A pick converts at once: an Enter or Space held down from
        // whatever opened the wheel picks nothing until pressed again.
        if mods.repeat && matches!(key, VK_RETURN | VK_SPACE) {
            return Reply::Taken;
        }
        if self.list_key(key, cx.now) {
            cx.out.animate = true;
        }
        Reply::Taken
    }

    /// The mouse wheel scrolls the list; nothing under it scrolls.
    fn scroll(&mut self, _cx: &mut Ctx, by: TextScroll) -> Reply {
        if let TextScroll::Wheel(notches) = by {
            let rows = self.rows();
            let max = self.place(&rows).max_scroll();
            drop(rows);
            self.scroll = (self.scroll - notches * SCROLL_NOTCH).clamp(0.0, max);
        }
        Reply::Block
    }

    /// The wheel doesn't hear the pointer leave: it keeps what is lit.
    fn leave(&mut self) {}

    fn view<'a>(
        &'a self,
        cx: &Ctx,
        _frame: Frame<'a>,
        _button: &'a dyn Fn(ButtonId) -> (f32, f32),
    ) -> WheelView<'a> {
        let (now, animations) = (cx.now, cx.animations);
        let m = &self.motion;
        let (open, grow) = m.opening(now, animations);
        let fade = self.closing.map_or(1.0, |t| {
            anim::wheel_close(anim::elapsed_ms(t, now), animations)
        });
        let flyout = self.flyout_open().then(|| {
            let rows = self.rows();
            let place = self.place(&rows);
            render::FlyoutView {
                rows,
                place,
                lit: m.hover,
                shown: m.flyout_shown(now, animations),
            }
        });
        WheelView {
            wheel: &self.wheel,
            hover: m.hover,
            hub: self.hub(),
            opacity: open * fade,
            grow,
            smoke: true,
            flyout,
            thumb: None,
            kind: self.wheel.source_kind,
        }
    }

    fn a11y<'a>(&'a self, _cx: &Ctx, _frame: Frame<'a>) -> WheelSeen<'a> {
        let flyout = self.flyout_open().then(|| {
            let rows = self.rows();
            let place = self.place(&rows);
            (rows, place)
        });
        WheelSeen {
            wheel: &self.wheel,
            paths: &self.paths,
            hover: self.motion.hover,
            flyout,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::time::Duration;

    use crate::wheel::{Action, Item, Origin};
    use kiln_core::{Kind, Tool};

    struct Lines;
    impl Measure for Lines {
        fn mono_height(&self, _text: &str, _width: f32) -> f32 {
            10.0
        }
        fn body_height(&self, _text: &str, _width: f32) -> f32 {
            10.0
        }
    }

    const SIZE: (f32, f32) = (1100.0, 720.0);

    /// Where the list is opened from: it lies to the left of this point.
    const AT: (f32, f32) = (700.0, 300.0);

    fn item(i: usize) -> Item {
        Item {
            label: format!("F{i}"),
            is_code: true,
            action: Action::Convert(format!("f{i}")),
            kind: Some(Kind::Image),
        }
    }

    /// The list of `n` formats, f0 to f(n-1), all with something to set.
    fn opening(n: usize, keyboard: bool) -> Opening {
        Opening {
            wheel: Wheel {
                kind: WheelKind::Convert,
                origin: Origin::Window,
                items: vec![],
                flyout: ring::all_groups((0..n).map(item).collect(), vec![], Some(Kind::Image)),
                center: AT,
                scale: 1.0,
                source_code: "PNG".into(),
                source_kind: Some(Kind::Image),
                list_only: true,
                settable: (0..n).map(|i| format!("f{i}")).collect(),
            },
            paths: vec![PathBuf::from("a.png")],
            keyboard,
            suggestion: None,
            hover: None,
            bounds: Rect::new(0.0, 48.0, SIZE.0, SIZE.1 - 48.0),
            estimates: BTreeMap::from([("f1".to_owned(), 1_100_000)]),
        }
    }

    fn make(n: usize, keyboard: bool) -> WheelUi {
        WheelUi::new(opening(n, keyboard), Instant::now())
    }

    fn with<R>(f: impl FnOnce(&mut Ctx) -> R) -> (R, Out) {
        let settings = Settings::default();
        let mut cx = Ctx::new(&Lines, &settings, SIZE);
        let r = f(&mut cx);
        (r, cx.out)
    }

    fn none() -> Mods {
        Mods::default()
    }

    /// The middle of the list's line `i`; line 0 is the group's heading.
    fn line(w: &WheelUi, i: usize) -> (f32, f32) {
        let rows = w.rows();
        let r = w.place(&rows).rows[i];
        (r.x + r.w / 2.0, r.y + r.h / 2.0)
    }

    /// A point well clear of the list: to the right of where it opens.
    const OFF: (f32, f32) = (1050.0, 650.0);

    #[test]
    fn it_opens_open_lit_on_its_first_line_from_the_keyboard_and_on_nothing_by_pointer() {
        let w = make(3, false);
        assert!(w.is_open() && w.flyout_open());
        assert_eq!(w.lit(), None);
        let w = make(3, true);
        assert_eq!(w.lit(), Some(Spot::Flyout(0)));
        // It lies to the left of its point, inside its bounds.
        let r = w.place(&w.rows()).rect;
        assert!(r.right() <= AT.0 + 0.5 && r.x >= 0.0, "{r:?}");
        assert!(matches!(w.rows()[0], FlyoutRow::Heading("Photos")));
    }

    #[test]
    fn the_pointer_lights_a_line_and_a_press_converts_it_at_once_and_the_list_fades() {
        let mut w = make(3, false);
        // A heading is a label: a press on it leaves the list open.
        let head = line(&w, 0);
        let (reply, out) = with(|cx| w.press(cx, head.0, head.1));
        assert_eq!(reply, Reply::Taken);
        assert!(w.is_open() && !out.animate);
        let at = line(&w, 2);
        let (reply, out) = with(|cx| {
            assert_eq!(
                w.hit(cx, at.0, at.1),
                Some(ControlId::Wheel(Spot::Flyout(1)))
            );
            w.hover(cx, at.0, at.1)
        });
        assert_eq!(reply, Reply::Taken);
        assert!(out.animate);
        assert_eq!(w.lit(), Some(Spot::Flyout(1)));
        // The same line again changes nothing, and still takes the move.
        let (reply, out) = with(|cx| w.hover(cx, at.0, at.1));
        assert_eq!(reply, Reply::Taken);
        assert!(!out.animate);
        let (_, out) = with(|cx| w.press(cx, at.0, at.1));
        assert!(out.animate);
        assert!(!w.is_open(), "fading, it takes no more");
        let now = Instant::now();
        match w.tick(now, true) {
            Tick::Picked {
                picked,
                paths,
                keyboard,
            } => {
                assert_eq!(picked, Some(Picked::Run(Action::Convert("f1".into()))));
                assert_eq!(paths, [PathBuf::from("a.png")]);
                assert!(!keyboard);
            }
            _ => panic!("the pick comes back at the next tick"),
        }
        // It fades out on the exit curve, and then is gone.
        assert!(matches!(w.tick(now, true), Tick::Idle));
        assert!(matches!(
            w.tick(now + Duration::from_millis(200), true),
            Tick::Gone
        ));
    }

    #[test]
    fn a_press_off_the_list_closes_it() {
        let mut w = make(3, false);
        let (reply, out) = with(|cx| w.press(cx, OFF.0, OFF.1));
        assert_eq!(reply, Reply::Taken);
        assert!(out.animate && w.closing.is_some());
        // A fading list takes the press and does nothing.
        let (reply, out) = with(|cx| w.press(cx, OFF.0, OFF.1));
        assert_eq!(reply, Reply::Taken);
        assert!(!out.animate);
    }

    #[test]
    fn keys_move_through_the_list_to_its_options_row_and_esc_or_left_closes_it() {
        let mut w = make(3, true);
        with(|cx| w.key(cx, VK_DOWN, none()));
        with(|cx| w.key(cx, VK_DOWN, none()));
        assert_eq!(w.lit(), Some(Spot::Flyout(2)));
        // Options… for the format last lit, last.
        with(|cx| w.key(cx, VK_DOWN, none()));
        assert_eq!(w.lit(), Some(Spot::Options));
        assert!(matches!(w.rows().last(), Some(FlyoutRow::Options("f2"))));
        // Down wraps to the first line, and Up back to the last.
        with(|cx| w.key(cx, VK_DOWN, none()));
        assert_eq!(w.lit(), Some(Spot::Flyout(0)));
        with(|cx| w.key(cx, VK_UP, none()));
        assert_eq!(w.lit(), Some(Spot::Options));
        let (reply, out) = with(|cx| w.key(cx, VK_ESCAPE, none()));
        assert_eq!(reply, Reply::Taken);
        assert!(out.animate && !w.is_open());
        let mut w = make(3, true);
        with(|cx| w.key(cx, VK_LEFT, none()));
        assert!(!w.is_open());
    }

    #[test]
    fn options_in_the_list_opens_the_options_for_the_format_last_lit() {
        let mut w = make(3, true);
        with(|cx| w.key(cx, VK_DOWN, none()));
        assert_eq!(
            w.options_for(Some(Spot::Options)).map(|o| o.0),
            Some("f1".to_owned())
        );
        for _ in 0..2 {
            with(|cx| w.key(cx, VK_DOWN, none()));
        }
        assert_eq!(w.lit(), Some(Spot::Options));
        with(|cx| w.key(cx, VK_RETURN, none()));
        match w.tick(Instant::now(), true) {
            Tick::Picked { picked, .. } => {
                assert_eq!(picked, Some(Picked::Options("f2".into())));
            }
            _ => panic!("picked"),
        }
    }

    #[test]
    fn options_are_for_a_format() {
        let w = make(3, true);
        let (ext, paths, keyboard) = w.options_for(Some(Spot::Flyout(1))).unwrap();
        assert_eq!((ext.as_str(), paths.len(), keyboard), ("f1", 1, true));
        assert!(w.options_for(None).is_none());
    }

    #[test]
    fn a_repeated_enter_or_space_chooses_nothing() {
        let mut w = make(3, true);
        let held = Mods::with_repeat(false, false, true);
        for key in [VK_RETURN, VK_SPACE] {
            let (reply, _) = with(|cx| w.key(cx, key, held));
            assert_eq!(reply, Reply::Taken);
            assert!(w.is_open() && w.chosen.is_none());
        }
        with(|cx| w.key(cx, VK_RETURN, none()));
        assert!(w.chosen.is_some(), "a fresh press chooses");
    }

    #[test]
    fn enter_with_nothing_lit_chooses_nothing() {
        let mut w = make(3, false);
        with(|cx| w.key(cx, VK_RETURN, none()));
        assert!(w.is_open() && w.chosen.is_none());
        with(|cx| w.key(cx, VK_DOWN, none()));
        with(|cx| w.key(cx, VK_SPACE, none()));
        assert!(!w.is_open() && w.chosen.is_some());
    }

    #[test]
    fn f1_asks_for_help_even_while_fading_and_other_keys_pass_then() {
        let mut w = make(3, false);
        w.close(Instant::now());
        let (reply, out) = with(|cx| w.key(cx, VK_F1, none()));
        assert_eq!(reply, Reply::Taken);
        assert_eq!(out.follow, Some(Follow::Help));
        let (reply, _) = with(|cx| w.key(cx, VK_DOWN, none()));
        assert_eq!(reply, Reply::Pass);
    }

    #[test]
    fn another_key_is_taken_and_nothing_scrolls_under_it() {
        let mut w = make(3, false);
        let (reply, out) = with(|cx| w.key(cx, VK_F2, none()));
        assert_eq!(reply, Reply::Taken);
        assert!(!out.animate);
        let (reply, _) = with(|cx| w.scroll(cx, TextScroll::Wheel(1.0)));
        assert_eq!(reply, Reply::Block);
        let (reply, _) = with(|cx| w.release(cx, 1.0, 1.0));
        assert_eq!(reply, Reply::Pass);
    }

    #[test]
    fn a_long_list_scrolls_with_the_mouse_wheel_and_follows_the_keys() {
        let mut o = opening(30, true);
        o.bounds = Rect::new(0.0, 48.0, 1100.0, 400.0);
        let mut w = WheelUi::new(o, Instant::now());
        assert_eq!(w.scroll, 0.0);
        with(|cx| w.scroll(cx, TextScroll::Wheel(-1.0)));
        assert_eq!(w.scroll, SCROLL_NOTCH);
        with(|cx| w.scroll(cx, TextScroll::Wheel(-100.0)));
        let rows = w.rows();
        let max = w.place(&rows).max_scroll();
        drop(rows);
        assert!(max > 0.0);
        assert_eq!(w.scroll, max);
        // Up from the first line goes to the footer row, which never
        // scrolls, and once more to the last line, which is in view.
        with(|cx| w.scroll(cx, TextScroll::Wheel(100.0)));
        with(|cx| w.key(cx, VK_UP, none()));
        assert_eq!(w.lit(), Some(Spot::Options));
        assert_eq!(w.scroll, 0.0);
        with(|cx| w.key(cx, VK_UP, none()));
        assert_eq!(w.scroll, max);
    }

    #[test]
    fn make_smaller_runs_as_a_tool() {
        let mut o = opening(0, true);
        o.wheel.kind = WheelKind::Tools;
        let smaller = Item {
            label: "Make smaller".into(),
            is_code: false,
            action: Action::Tool(Tool::Smaller, Kind::Image),
            kind: None,
        };
        o.wheel.flyout = ring::all_groups(vec![smaller], vec![], Some(Kind::Image));
        o.wheel.settable = vec![];
        let mut w = WheelUi::new(o, Instant::now());
        assert_eq!(w.lit(), Some(Spot::Flyout(0)));
        with(|cx| w.key(cx, VK_RETURN, none()));
        match w.tick(Instant::now(), true) {
            Tick::Picked { picked, .. } => assert_eq!(
                picked,
                Some(Picked::Run(Action::Tool(Tool::Smaller, Kind::Image)))
            ),
            _ => panic!("picked"),
        }
    }

    #[test]
    fn a_suggestion_that_comes_late_marks_its_line_and_nothing_moves() {
        let mut w = make(3, false);
        let t = Instant::now();
        assert!(w.awaits(Path::new("a.png")) && !w.awaits(Path::new("z.png")));
        w.suggest(Suggestion {
            action: kiln_core::Suggested::Convert("f1".into()),
            reason: "why".into(),
            estimate: None,
        });
        assert!(!w.awaits(Path::new("a.png")));
        // Its line in the list (the model also names More's segment,
        // which a list never shows).
        assert!(w.marks().contains(&Spot::Flyout(1)), "{:?}", w.marks());
        let settled = t + Duration::from_millis(5000);
        assert!(!w.animating(settled, true));
    }

    #[test]
    fn from_the_keyboard_it_starts_on_the_suggestion() {
        let mut o = opening(3, true);
        o.suggestion = Some(Suggestion {
            action: kiln_core::Suggested::Convert("f2".into()),
            reason: String::new(),
            estimate: None,
        });
        let w = WheelUi::new(o, Instant::now());
        assert_eq!(w.lit(), Some(Spot::Flyout(2)));
    }

    #[test]
    fn the_options_row_falls_back_to_the_suggestion_then_the_first_format_with_settings() {
        // Of f0 to f3, f1 has nothing to set.
        let mut w = make(4, false);
        w.wheel.settable = ["f0", "f2", "f3"].map(String::from).to_vec();
        let subject = |w: &WheelUi, lit| w.wheel.options_subject(lit).map(str::to_owned);
        // Nothing lit, and the format lit having nothing: the first.
        assert_eq!(subject(&w, None).as_deref(), Some("f0"));
        assert_eq!(subject(&w, Some(Spot::Flyout(1))).as_deref(), Some("f0"));
        // A lit format with settings: itself.
        assert_eq!(subject(&w, Some(Spot::Flyout(2))).as_deref(), Some("f2"));
        // The suggestion, once it arrives, is the fall-back; one with
        // nothing to set changes nothing.
        w.suggest(Suggestion {
            action: kiln_core::Suggested::Convert("f3".into()),
            reason: String::new(),
            estimate: None,
        });
        assert_eq!(subject(&w, None).as_deref(), Some("f3"));
        assert_eq!(subject(&w, Some(Spot::Flyout(1))).as_deref(), Some("f3"));
        w.suggest(Suggestion {
            action: kiln_core::Suggested::Convert("f1".into()),
            reason: String::new(),
            estimate: None,
        });
        assert_eq!(subject(&w, None).as_deref(), Some("f3"));
        assert_eq!(
            w.options_for(Some(Spot::Options)).map(|o| o.0),
            Some("f3".to_owned())
        );
    }

    #[test]
    fn restocking_drops_a_format_no_longer_offered_and_the_list_stays_open() {
        let mut w = make(3, true);
        w.wheel.settable = ["f1", "f0", "f2"].map(String::from).to_vec();
        // f1 goes: the row is for the next.
        w.restock(vec![item(0), item(2)], vec![]);
        assert_eq!(w.wheel.settable, ["f0", "f2"]);
        assert_eq!(w.wheel.options_subject(None), Some("f0"));
        assert!(w.wheel.items.is_empty(), "everything is in the list");
        assert!(w.flyout_open() && w.is_open());
        assert_eq!(w.lit(), Some(Spot::Flyout(0)), "from the keyboard, the top");
    }

    #[test]
    fn it_is_animating_while_it_opens_or_fades() {
        let mut w = make(3, true);
        let settled = Instant::now() + Duration::from_millis(5000);
        assert!(w.animating(Instant::now(), true));
        assert!(!w.animating(settled, true));
        w.close(settled);
        assert!(w.animating(settled, true));
    }

    #[test]
    fn what_ui_automation_reads_is_the_list_as_it_is() {
        let w = make(3, true);
        let (seen, _) = with(|cx| {
            let s = w.a11y(cx, Frame::default());
            (
                s.hover,
                s.flyout.map(|f| f.0.len()),
                s.paths.len(),
                s.wheel.list_only,
            )
        });
        assert_eq!(seen, (Some(Spot::Flyout(0)), Some(w.rows().len()), 1, true));
    }
}
