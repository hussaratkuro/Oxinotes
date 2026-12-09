//! Fingers on the screen, sorted before egui sees them. Those that land on the
//! sheet move, zoom and turn it, tap it to undo, or draw; those that land
//! anywhere else press buttons. A palm that lands while the pen is near does
//! none of this. One that lands just before the pen is only known for what it
//! is once the pen arrives, so whatever it did is taken back then.
//!
//! The window toolkit turns one touch into egui's mouse and lets go of it only
//! when that very touch ends; a single end that never arrives leaves every
//! later touch unable to press a button. So the toolkit's mouse events are
//! dropped here and made anew, and the newest finger always takes them over.

use crate::pen::Phase;
use eframe::egui::{self, Event, Modifiers, PointerButton, Pos2, TouchDeviceId, TouchId, TouchPhase, Vec2};

/// Longest tap, in seconds, and how far a finger may slip in one.
pub const TAP: f64 = 0.3;
const SLIP: f32 = 16.0;
/// How far fingers move before the sheet follows, so a palm landing doesn't nudge it.
const SLOP: f32 = 8.0;
/// A pen arriving this soon (seconds) after the sheet's last touch unmasks it as a palm.
pub const GRACE: f64 = 0.25;
/// Longest tap on a button that counts while the pen is near.
const HELD_TAP: f64 = 0.5;
/// Two fingers must twist this far (radians) before they turn the sheet, so that zooming doesn't.
const TWIST: f32 = 0.2;

/// Fingers moved the sheet by `by`, and zoomed and turned it around `at`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FingerMove {
    pub fingers: usize,
    pub at: Pos2,
    pub by: Vec2,
    pub zoom: f32,
    pub turn: f32,
}

/// The fingers that came down on the sheet and are still there.
#[derive(Default)]
pub struct Fingers {
    pub on: Vec<(TouchId, Pos2)>,
    /// How far they have twisted, and whether that turns the sheet yet.
    twist: f32,
    turning: bool,
    /// Where they were when the last one landed or lifted, and whether the sheet follows yet.
    start: (Pos2, f32),
    moving: bool,
}

impl Fingers {
    pub fn lift(&mut self, id: TouchId) {
        self.on.retain(|f| f.0 != id);
        if self.on.len() < 2 {
            (self.twist, self.turning) = (0.0, false);
        }
        self.moving &= !self.on.is_empty();
        self.start = self.spread();
    }

    pub fn land(&mut self, id: TouchId, at: Pos2) {
        self.lift(id);
        self.on.push((id, at));
        self.start = self.spread();
    }

    /// Their middle, and how far out from it they are.
    fn spread(&self) -> (Pos2, f32) {
        let n = self.on.len().max(1) as f32;
        let mid = (self.on.iter().fold(Vec2::ZERO, |a, f| a + f.1.to_vec2()) / n).to_pos2();
        (mid, self.on.iter().map(|f| f.1.distance(mid)).sum::<f32>() / n)
    }

    pub fn slide(&mut self, id: TouchId, to: Pos2) -> Option<FingerMove> {
        let before = self.spread();
        let old = self.on.clone();
        self.on.iter_mut().find(|f| f.0 == id)?.1 = to;
        let after = self.spread();
        let ratio = |a: f32, b: f32| if a > 1.0 && b > 1.0 { b / a } else { 1.0 };
        let (sin, cos) = old.iter().zip(&self.on).fold((0.0, 0.0), |(s, c), (o, n)| {
            let (a, b) = (o.1 - before.0, n.1 - after.0);
            (s + a.x * b.y - a.y * b.x, c + a.dot(b))
        });
        let twist = sin.atan2(cos);
        let turn = if self.turning { twist } else { 0.0 };
        self.twist += twist;
        self.turning |= self.twist.abs() > TWIST;
        let fingers = self.on.len();
        if !self.moving {
            let (mid, spread) = self.start;
            self.moving = (after.0 - mid).length() > SLOP || (after.1 - spread).abs() > SLOP || self.turning;
            // Once they're past the slop, the sheet catches up with them in one go.
            let m = if self.moving { FingerMove { fingers, at: after.0, by: after.0 - mid, zoom: ratio(spread, after.1), turn: 0.0 } } else { FingerMove { fingers, at: after.0, by: Vec2::ZERO, zoom: 1.0, turn: 0.0 } };
            return Some(m);
        }
        Some(FingerMove { fingers, at: after.0, by: after.0 - before.0, zoom: ratio(before.1, after.1), turn })
    }
}

/// Spots several fingers tapping the sheet together.
#[derive(Default)]
pub struct Taps {
    on: Vec<(TouchId, Pos2)>,
    since: f64,
    most: usize,
    pub spoiled: bool,
}

impl Taps {
    pub fn land(&mut self, id: TouchId, at: Pos2, now: f64, on_canvas: bool) {
        self.on.retain(|f| f.0 != id);
        if self.on.is_empty() {
            *self = Self { since: now, ..Self::default() };
        }
        self.on.push((id, at));
        self.most = self.most.max(self.on.len());
        self.spoiled |= !on_canvas;
    }

    pub fn slide(&mut self, id: TouchId, at: Pos2) {
        self.spoiled |= self.on.iter().any(|f| f.0 == id && f.1.distance(at) > SLIP);
    }

    /// How many fingers tapped, once the last one is up.
    pub fn lift(&mut self, id: TouchId, now: f64) -> Option<usize> {
        self.on.retain(|f| f.0 != id);
        let n = self.on.is_empty().then_some(self.most).filter(|n| self.may_be(now) && *n <= 3);
        if self.on.is_empty() {
            self.most = 0;
        }
        n
    }

    /// This could still become a tap.
    pub fn may_be(&self, now: f64) -> bool {
        self.most >= 2 && !self.spoiled && now - self.since < TAP
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind {
    /// On the sheet, with no pen near.
    Sheet,
    /// On a button or menu.
    Button,
    /// On a button while the pen was near: a short tap still counts, once it lifts.
    Held,
    /// A resting hand: ignored.
    Palm,
}

struct Touch {
    id: TouchId,
    kind: Kind,
    from: Pos2,
    since: f64,
}

/// What to do with a touch.
#[derive(Debug, PartialEq)]
pub enum Out {
    /// For egui: a mouse, made from the touch that presses buttons.
    Egui(Event),
    /// A finger drawing on the sheet (when fingers draw).
    Draw(Phase, Pos2),
    /// Moving, zooming or turning the sheet.
    Move(FingerMove),
    /// A first finger came down on the sheet: remember things as they are, in case it's a palm.
    Mark,
    /// Fingers that were drawing or selecting aren't any more.
    Stop,
}

/// What the toolkit sends after a touch event as its own mouse, in order;
/// the release may be missing (it needs a known pointer position).
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Echo {
    Moved,
    Press,
    Release,
    Gone,
}

impl Echo {
    pub fn fits(self, e: &Event) -> bool {
        match (self, e) {
            (Echo::Moved, Event::PointerMoved(_)) | (Echo::Gone, Event::PointerGone) => true,
            (Echo::Press | Echo::Release, Event::PointerButton { button: PointerButton::Primary, pressed, .. }) => *pressed == (self == Echo::Press),
            _ => false,
        }
    }
}

/// Every touch, sorted.
#[derive(Default)]
pub struct Touches {
    on: Vec<Touch>,
    pub fingers: Fingers,
    taps: Taps,
    /// The touch that is egui's mouse.
    button: Option<TouchId>,
    /// The touch the toolkit makes its mouse from, followed as the toolkit does.
    toolkit: Option<TouchId>,
    /// A held-back tap's release, sent the frame after its press.
    later: Vec<Event>,
    /// Fingers that tapped, waiting out GRACE, and when they lifted.
    tap: Option<(usize, f64)>,
    /// Since when the sheet's touches may still turn out to be a palm: while they're down, and GRACE after.
    marked: Option<f64>,
    pub mods: Modifiers,
    /// The sheet's first finger draws, or moves what it landed on.
    drawing: bool,
}

/// The one touch egui is told about, whichever finger it is.
const SAME: (TouchDeviceId, TouchId) = (TouchDeviceId(u64::MAX), TouchId(0));

impl Touches {
    /// How many fingers are on the sheet.
    pub fn sheet_fingers(&self) -> usize {
        self.fingers.on.len()
    }

    /// Fingers are on the sheet.
    pub fn busy(&self) -> bool {
        self.on.iter().any(|t| t.kind == Kind::Sheet)
    }

    /// Something is still to happen once some time has passed.
    pub fn waiting(&self) -> bool {
        self.tap.is_some() || self.marked.is_some_and(f64::is_finite) || !self.later.is_empty()
    }

    /// The mouse events the toolkit sends after this touch event, which aren't to reach egui.
    pub fn echo(&mut self, id: TouchId, phase: TouchPhase) -> &'static [Echo] {
        // As the toolkit decides: the first touch while it has none, until that one ends.
        if self.toolkit.is_some_and(|t| t != id) {
            return &[];
        }
        match phase {
            TouchPhase::Start => {
                self.toolkit = Some(id);
                &[Echo::Moved, Echo::Press]
            }
            TouchPhase::Move => &[Echo::Moved],
            TouchPhase::End => {
                self.toolkit = None;
                &[Echo::Release, Echo::Gone]
            }
            TouchPhase::Cancel => {
                self.toolkit = None;
                &[Echo::Gone]
            }
        }
    }

    /// What's due now: a held-back tap's release, and a tap that has waited out GRACE.
    pub fn due(&mut self, now: f64) -> (Vec<Event>, Option<usize>) {
        let tap = self.tap.take_if(|(_, at)| now - *at >= GRACE).map(|t| t.0);
        (std::mem::take(&mut self.later), tap)
    }

    /// The sheet's last touches are long enough ago that they weren't a palm.
    pub fn settled(&mut self, now: f64) -> bool {
        let done = self.tap.is_none() && self.marked.is_some_and(|t| now - t >= GRACE);
        if done {
            self.marked = None;
        }
        done
    }

    /// One touch event; `on_sheet` when it lands on the sheet with nothing over it, `pen`
    /// when the pen is near, `draws` when fingers draw, `grab` when it lands on
    /// something to move or resize (a selection, or a picture to pick up).
    pub fn touch(&mut self, id: TouchId, phase: TouchPhase, pos: Pos2, now: f64, on_sheet: bool, pen: bool, draws: bool, grab: bool) -> Vec<Out> {
        let mut out = vec![];
        let kind = self.on.iter().find(|t| t.id == id).map(|t| t.kind);
        match phase {
            TouchPhase::Start => {
                // The same id again means its last touch ended unseen.
                if kind.is_some() {
                    self.end(id, pos, now, false, &mut out);
                }
                let kind = match (on_sheet, pen) {
                    (true, false) => Kind::Sheet,
                    (true, true) => Kind::Palm,
                    (false, false) => Kind::Button,
                    (false, true) => Kind::Held,
                };
                self.on.push(Touch { id, kind, from: pos, since: now });
                match kind {
                    Kind::Sheet => {
                        if self.marked.is_none() {
                            out.push(Out::Mark);
                        }
                        self.marked = Some(f64::INFINITY);
                        self.fingers.land(id, pos);
                        self.taps.land(id, pos, now, true);
                        if self.fingers.on.len() == 1 {
                            self.drawing = draws || grab;
                        }
                        match self.fingers.on.len() {
                            1 if self.drawing => out.push(Out::Draw(Phase::Down, pos)),
                            2 => out.push(Out::Stop),
                            _ => {}
                        }
                    }
                    Kind::Button => self.press(id, pos, &mut out),
                    Kind::Held | Kind::Palm => {}
                }
            }
            TouchPhase::Move => match kind {
                Some(Kind::Sheet) => {
                    self.taps.slide(id, pos);
                    let m = self.fingers.slide(id, pos);
                    let one = self.fingers.on.len() == 1;
                    // A tap doesn't move the sheet, nor a finger that draws.
                    if !self.taps.may_be(now) && !(one && self.drawing) {
                        out.extend(m.map(Out::Move));
                    }
                    if one && self.drawing {
                        out.push(Out::Draw(Phase::Move, pos));
                    }
                }
                Some(Kind::Button) if self.button == Some(id) => {
                    out.push(Out::Egui(Event::Touch { device_id: SAME.0, id: SAME.1, phase: TouchPhase::Move, pos, force: None }));
                    out.push(Out::Egui(Event::PointerMoved(pos)));
                }
                Some(Kind::Held) => {
                    if let Some(t) = self.on.iter_mut().find(|t| t.id == id && t.from.distance(pos) > SLIP) {
                        t.kind = Kind::Palm;
                    }
                }
                _ => {}
            },
            TouchPhase::End | TouchPhase::Cancel => self.end(id, pos, now, phase == TouchPhase::End, &mut out),
        }
        out
    }

    fn end(&mut self, id: TouchId, pos: Pos2, now: f64, lifted: bool, out: &mut Vec<Out>) {
        let Some(i) = self.on.iter().position(|t| t.id == id) else { return };
        let t = self.on.remove(i);
        match t.kind {
            Kind::Sheet => {
                let drew = self.drawing && self.fingers.on.len() == 1;
                self.fingers.lift(id);
                if !lifted {
                    self.taps.spoiled = true;
                }
                if let Some(n) = self.taps.lift(id, now) {
                    self.tap = Some((n, now));
                }
                if drew {
                    out.push(if lifted { Out::Draw(Phase::Up, pos) } else { Out::Stop });
                }
                if !self.busy() {
                    self.marked = Some(now);
                }
            }
            Kind::Button if self.button == Some(id) => {
                self.button = None;
                if lifted {
                    out.extend(self.release(pos).into_iter().map(Out::Egui));
                } else {
                    self.let_go(out);
                }
            }
            Kind::Held if lifted && now - t.since < HELD_TAP => {
                // Pressed now and let go next frame, so egui sees a whole click.
                self.press(id, t.from, out);
                self.button = None;
                self.later = self.release(t.from);
            }
            _ => {}
        }
    }

    fn press(&mut self, id: TouchId, pos: Pos2, out: &mut Vec<Out>) {
        // The newest finger takes over, whatever became of the one before.
        if self.button.take().is_some() {
            self.let_go(out);
        }
        self.button = Some(id);
        out.push(Out::Egui(Event::Touch { device_id: SAME.0, id: SAME.1, phase: TouchPhase::Start, pos, force: None }));
        out.push(Out::Egui(Event::PointerMoved(pos)));
        out.push(Out::Egui(Event::PointerButton { pos, button: PointerButton::Primary, pressed: true, modifiers: self.mods }));
    }

    fn release(&self, pos: Pos2) -> Vec<Event> {
        vec![
            Event::Touch { device_id: SAME.0, id: SAME.1, phase: TouchPhase::End, pos, force: None },
            Event::PointerButton { pos, button: PointerButton::Primary, pressed: false, modifiers: self.mods },
            Event::PointerGone,
        ]
    }

    /// Lets go far from everything, so it doesn't click.
    fn let_go(&self, out: &mut Vec<Out>) {
        let far = egui::pos2(-1e4, -1e4);
        out.push(Out::Egui(Event::Touch { device_id: SAME.0, id: SAME.1, phase: TouchPhase::Cancel, pos: far, force: None }));
        out.push(Out::Egui(Event::PointerMoved(far)));
        out.push(Out::Egui(Event::PointerButton { pos: far, button: PointerButton::Primary, pressed: false, modifiers: self.mods }));
        out.push(Out::Egui(Event::PointerGone));
    }

    /// The pen is here: the sheet's touches are a palm. True when what they did is to be taken back.
    pub fn pen(&mut self, now: f64, out: &mut Vec<Out>) -> bool {
        let was = self.marked.is_some_and(|t| now - t < GRACE) || self.tap.is_some();
        let busy = self.busy();
        for t in &mut self.on {
            if matches!(t.kind, Kind::Sheet | Kind::Held) {
                t.kind = Kind::Palm;
            }
        }
        if busy {
            out.push(Out::Stop);
        }
        (self.fingers, self.taps, self.tap, self.marked) = (Fingers::default(), Taps::default(), None, None);
        was
    }

    /// Forget every touch (the window lost them all), letting go of egui's mouse.
    pub fn reset(&mut self, out: &mut Vec<Out>) {
        if self.button.is_some() {
            self.let_go(out);
        }
        if self.busy() {
            out.push(Out::Stop);
        }
        *self = Self { mods: self.mods, ..Self::default() };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{pos2, vec2};

    const ID: fn(u64) -> TouchId = TouchId;

    fn moves(out: &[Out]) -> Vec<FingerMove> {
        out.iter().filter_map(|o| if let Out::Move(m) = o { Some(*m) } else { None }).collect()
    }

    fn presses(out: &[Out]) -> Vec<bool> {
        out.iter().filter_map(|o| if let Out::Egui(Event::PointerButton { pressed, .. }) = o { Some(*pressed) } else { None }).collect()
    }

    #[test]
    fn taps() {
        let p = |k: u64| pos2(100.0 * k as f32, 200.0);
        // Lands so many fingers, slides the last one and lifts them after a while.
        let tap = |n: u64, slide: f32, secs: f64, on_canvas: bool| {
            let mut t = Taps::default();
            (1..=n).for_each(|k| t.land(ID(k), p(k), 5.0, on_canvas));
            t.slide(ID(n), p(n) + vec2(slide, 0.0));
            (1..=n).filter_map(|k| t.lift(ID(k), 5.0 + secs)).last()
        };
        assert_eq!((tap(2, 3.0, 0.15, true), tap(3, 0.0, 0.2, true)), (Some(2), Some(3)));
        assert_eq!((tap(1, 0.0, 0.1, true), tap(4, 0.0, 0.1, true)), (None, None));
        assert_eq!((tap(2, 40.0, 0.15, true), tap(2, 0.0, 0.8, true), tap(2, 0.0, 0.1, false)), (None, None, None), "a pinch, a long hold, off the sheet");
        // The next tap counts again after a spoiled one.
        let mut t = Taps { spoiled: true, ..Taps::default() };
        t.land(ID(1), p(1), 9.0, true);
        t.land(ID(2), p(2), 9.05, true);
        assert_eq!((t.lift(ID(2), 9.1), t.lift(ID(1), 9.12)), (None, Some(2)));
    }

    /// Two fingers tap the sheet, on their own or with the pen arriving after.
    #[test]
    fn two_finger_tap_or_palm() {
        let tap = |pen_after: Option<f64>| {
            let mut t = Touches::default();
            let mut out = vec![];
            out.extend(t.touch(ID(1), TouchPhase::Start, pos2(100.0, 100.0), 1.0, true, false, false, false));
            out.extend(t.touch(ID(2), TouchPhase::Start, pos2(160.0, 100.0), 1.02, true, false, false, false));
            out.extend(t.touch(ID(1), TouchPhase::End, pos2(100.0, 100.0), 1.12, true, false, false, false));
            out.extend(t.touch(ID(2), TouchPhase::End, pos2(160.0, 100.0), 1.14, true, false, false, false));
            // Frame by frame, with the pen arriving when it does.
            let (mut undo, mut fired) = (false, None);
            for k in 0..=100 {
                let now = 1.14 + k as f64 * 0.01;
                if pen_after.is_some_and(|a| (1.14 + a - now).abs() < 0.005) {
                    undo = t.pen(now, &mut out);
                }
                fired = fired.or(t.due(now).1);
            }
            (fired, undo, out.contains(&Out::Mark))
        };
        assert_eq!(tap(None), (Some(2), false, true), "a deliberate tap undoes, after a moment");
        assert_eq!(tap(Some(0.1)), (None, true, true), "the pen right after: a palm, nothing undone");
        assert_eq!(tap(Some(1.0)).0, Some(2), "the pen much later doesn't matter");
        // A palm landing with the pen near is never a tap, a move or a drawing.
        let mut t = Touches::default();
        let mut out = vec![];
        for (k, x) in [(1, 100.0), (2, 140.0)] {
            out.extend(t.touch(ID(k), TouchPhase::Start, pos2(x, 100.0), 2.0, true, true, true, false));
        }
        for k in 1..=2 {
            out.extend(t.touch(ID(k), TouchPhase::Move, pos2(300.0, 300.0), 2.05, true, true, true, false));
            out.extend(t.touch(ID(k), TouchPhase::End, pos2(300.0, 300.0), 2.1, true, true, true, false));
        }
        assert!(out.is_empty() && t.due(3.0) == (vec![], None), "{out:?}");
    }

    /// A palm lands and rolls before the pen: the sheet moves, then the pen takes it back.
    #[test]
    fn palm_before_the_pen() {
        let mut t = Touches::default();
        let mut out = t.touch(ID(1), TouchPhase::Start, pos2(500.0, 500.0), 1.0, true, false, false, false);
        assert_eq!(out, vec![Out::Mark]);
        // A few pixels of landing don't move the sheet; more do, all at once.
        out = t.touch(ID(1), TouchPhase::Move, pos2(504.0, 503.0), 1.05, true, false, false, false);
        assert!(moves(&out).iter().all(|m| m.by == Vec2::ZERO));
        out = t.touch(ID(1), TouchPhase::Move, pos2(530.0, 500.0), 1.1, true, false, false, false);
        assert_eq!(moves(&out)[0].by, vec2(30.0, 0.0));
        let mut pen = vec![];
        assert!(t.pen(1.2, &mut pen), "the pen unmasks it");
        assert_eq!(pen, vec![Out::Stop]);
        // From now on that touch does nothing, and lifting it doesn't count as a tap.
        out = t.touch(ID(1), TouchPhase::Move, pos2(600.0, 500.0), 1.3, true, true, true, false);
        out.extend(t.touch(ID(1), TouchPhase::End, pos2(600.0, 500.0), 1.4, true, true, true, false));
        assert!(out.is_empty() && !t.busy());
        assert!(!t.pen(1.5, &mut pen), "only once");
        // A touch lifted well before the pen came was a finger.
        t.touch(ID(2), TouchPhase::Start, pos2(10.0, 10.0), 5.0, true, false, false, false);
        t.touch(ID(2), TouchPhase::End, pos2(10.0, 10.0), 5.1, true, false, false, false);
        assert!(t.settled(5.5));
        assert!(!t.pen(5.6, &mut pen));
    }

    /// Buttons answer every finger, even after a touch's end was lost or a palm rests.
    #[test]
    fn buttons_never_stick() {
        let mut t = Touches::default();
        // A finger presses a button and its end never comes.
        let out = t.touch(ID(1), TouchPhase::Start, pos2(10.0, 10.0), 1.0, false, false, false, false);
        assert_eq!(presses(&out), vec![true]);
        // The next finger lets go of it (far away, so nothing is clicked) and presses anew.
        let out = t.touch(ID(2), TouchPhase::Start, pos2(50.0, 10.0), 2.0, false, false, false, false);
        assert_eq!(presses(&out), vec![false, true]);
        assert!(out.contains(&Out::Egui(Event::PointerMoved(egui::pos2(-1e4, -1e4)))));
        let out = t.touch(ID(2), TouchPhase::End, pos2(50.0, 10.0), 2.1, false, false, false, false);
        assert_eq!(presses(&out), vec![false]);
        // With the pen near, a short tap on a button still clicks once it lifts; a resting hand doesn't.
        assert!(t.touch(ID(3), TouchPhase::Start, pos2(20.0, 20.0), 3.0, false, true, false, false).is_empty());
        let out = t.touch(ID(3), TouchPhase::End, pos2(20.0, 20.0), 3.1, false, true, false, false);
        assert_eq!(presses(&out), vec![true]);
        let (later, _) = t.due(3.2);
        assert!(later.iter().any(|e| matches!(e, Event::PointerButton { pressed: false, .. })));
        t.touch(ID(4), TouchPhase::Start, pos2(20.0, 20.0), 4.0, false, true, false, false);
        assert!(t.touch(ID(4), TouchPhase::End, pos2(20.0, 20.0), 5.0, false, true, false, false).is_empty());
        // A sheet finger whose end was lost goes when its id comes back.
        t.touch(ID(7), TouchPhase::Start, pos2(300.0, 300.0), 6.0, true, false, false, false);
        t.touch(ID(7), TouchPhase::Start, pos2(300.0, 300.0), 9.0, true, false, false, false);
        assert_eq!(t.sheet_fingers(), 1);
        // And the pen clears whatever is left on the sheet.
        t.pen(9.1, &mut vec![]);
        assert_eq!((t.sheet_fingers(), t.busy()), (0, false));
    }

    /// A finger on a picture or selection moves it, not the sheet; fingers elsewhere still move the sheet.
    #[test]
    fn a_finger_grabs() {
        let mut t = Touches::default();
        let mut out = t.touch(ID(1), TouchPhase::Start, pos2(100.0, 100.0), 1.0, true, false, false, true);
        out.extend(t.touch(ID(1), TouchPhase::Move, pos2(160.0, 100.0), 1.1, true, false, false, true));
        out.extend(t.touch(ID(1), TouchPhase::End, pos2(160.0, 100.0), 1.2, true, false, false, true));
        assert!(moves(&out).is_empty());
        assert_eq!(out.iter().filter(|o| matches!(o, Out::Draw(..))).count(), 3);
        let mut out = t.touch(ID(2), TouchPhase::Start, pos2(100.0, 100.0), 2.0, true, false, false, false);
        out.extend(t.touch(ID(2), TouchPhase::Move, pos2(160.0, 100.0), 2.1, true, false, false, false));
        assert!(!moves(&out).is_empty() && !out.iter().any(|o| matches!(o, Out::Draw(..))));
    }

    #[test]
    fn toolkit_mouse_is_followed() {
        let mut t = Touches::default();
        assert_eq!(t.echo(ID(1), TouchPhase::Start), &[Echo::Moved, Echo::Press]);
        assert_eq!(t.echo(ID(2), TouchPhase::Start), &[] as &[Echo], "a second finger isn't its mouse");
        assert_eq!(t.echo(ID(2), TouchPhase::End), &[] as &[Echo]);
        assert_eq!(t.echo(ID(1), TouchPhase::Move), &[Echo::Moved]);
        assert_eq!(t.echo(ID(1), TouchPhase::End), &[Echo::Release, Echo::Gone]);
        assert!(Echo::Release.fits(&Event::PointerButton { pos: Pos2::ZERO, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE }));
        assert!(!Echo::Press.fits(&Event::PointerGone));
    }
}
