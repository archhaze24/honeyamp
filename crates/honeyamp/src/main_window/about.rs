//! The About card and the Thanks card behind it.
//!
//! The About card shows the icon, the name, the version and licence, update
//! actions and links. Left and right (`h`, `l`, Tab) choose an action and Return
//! runs it. The mouse works too. Thanks turns the card into the Thanks
//! card: the friends who tested honeyamp (from `assets/thanks.toml`), what inspired it
//! and the main libraries it is built with, with a count of the other crates taken
//! from `Cargo.lock` when it was built. The cursor moves between Back and the links.
//! Escape returns to About. Press it again to close the card.
//!
//! Both cards have the colours of the rest of the window: the ground of the command
//! palette and the accent of the cover that plays (neutral for a colourless cover),
//! following the tint as it changes. A single opaque frame fits both pages, so
//! the window behind it never flashes through a turn.

use std::{
    cell::Cell,
    rc::Rc,
    sync::{Arc, LazyLock},
};

use gpui::{
    App, Context, FontWeight, Global, MouseButton, RenderImage, Rgba, ScrollHandle, SharedString, Window, div, img,
    linear_color_stop, linear_gradient, point, prelude::*, px,
};
use honeyamp_core::keys::{Key, KeyStroke, Modifiers};
use honeyamp_i18n::tr;
use honeyamp_ui::controls::{HoverTint, Outline, Tooltip};
use honeyamp_ui::highlight::highlighted;
use honeyamp_ui::icon::{Icon, icon};
use honeyamp_ui::images::{self, ImageStore};
use honeyamp_ui::keyboard_cursor;
use honeyamp_ui::lyrics_visual::{Bands, MusicLight};
use honeyamp_ui::motion::{Clock, Easing, Motion, Spring, Time, Tween};
use honeyamp_ui::theme::{self, Frame, tabular};
use honeyamp_ui::tint::Palette;
use serde::Deserialize;

use super::MainWindow;
use crate::{build_info, log, updates};

/// The app icon, as large as the card shows it at twice its size.
const ICON: &[u8] =
    include_bytes!("../../../../packaging/linux/icons/hicolor/256x256/apps/io.github.archhaze24.honeyamp.png");
/// How large the icon is drawn on each card.
const ICON_SIZE: f32 = 112.0;
const SMALL_ICON: f32 = 40.0;
/// The rounded square of the icon within its image, as shares of its side: where its
/// shadow goes.
const ICON_INSET: f32 = 20.0 / 256.0;
const ICON_CORNER: f32 = 0.19;

const ABOUT_WIDTH: f32 = 340.0;
const SHORT_HEIGHT: f32 = 426.0;
const THANKS_WIDTH: f32 = 400.0;
const RADIUS: f32 = 16.0;
/// The tallest the list of the Thanks card gets.
const BODY_HEIGHT: f32 = 400.0;
/// How far below its place a card starts as it fades in.
const RISE: f32 = 6.0;
/// Keep a linear position for reversals. Ease layout and text separately.
const PAGE_SWAP: Motion = Motion { seconds: 0.34, easing: Easing::Linear, moves: false };
/// Allow for rounding at a fractional scale.
fn row_visible(top: f32, bottom: f32, height: f32) -> bool {
    // A wrapped description can be taller than a short viewport. In that
    // case the link is ready when its first line has reached the top.
    height > 0.0 && top >= -0.5 && (bottom <= height + 0.5 || top <= 0.5 && bottom - top > height)
}

const GITHUB: &str = "https://github.com/archhaze24/honeyamp";
const LICENSE: &str = "https://github.com/archhaze24/honeyamp/blob/main/LICENSE";

/// Keep the same selection and fade for each action when a check adds a link.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AboutLink {
    Check,
    Release,
    GitHub,
    License,
    Thanks,
}

impl AboutLink {
    const ALL: [Self; 5] = [Self::Check, Self::Release, Self::GitHub, Self::License, Self::Thanks];

    fn step(current: Option<Self>, forward: bool, has_release: bool) -> Self {
        let count = Self::ALL.len();
        let advance = |at| (at + if forward { 1 } else { count - 1 }) % count;
        let mut next = current.map_or(if forward { 0 } else { count - 1 }, |link| advance(link as usize));
        if Self::ALL[next] == Self::Release && !has_release {
            next = advance(next);
        }
        Self::ALL[next]
    }
}

/// A wrapped message or release link between the two button rows. Give a new
/// label one layout pass at its natural width before opening space for it.
struct UpdateRow<T> {
    label: Option<T>,
    opacity: Tween,
    measured: Rc<Cell<f32>>,
    /// None lets the card take its natural height, including after a resize.
    height: Option<Tween>,
}

impl<T: PartialEq> UpdateRow<T> {
    fn new(label: Option<T>) -> Self {
        Self { opacity: Tween::fixed(f32::from(label.is_some())), label, measured: Rc::default(), height: None }
    }

    fn visible(&self, now: Time) -> bool {
        self.opacity.target() > 0.0 && self.opacity.value(now) > 0.5
    }

    fn update(&mut self, next: Option<T>, hold: bool, clock: &Clock, now: Time) -> bool {
        let alpha = self.opacity.value(now);
        if self.label != next {
            // Finish hiding the old text before replacing it. A retry can
            // reverse the fade or replace a result that never became visible.
            if alpha > 0.0 {
                if self.opacity.target() > 0.0 {
                    let motion = Motion { seconds: 0.12 * alpha, ..Motion::POPUP_HIDE };
                    self.opacity = clock.tween_at(now, alpha, 0.0, motion);
                }
                return true;
            }
            let room = self.height.map_or(self.measured.get(), |height| height.value(now));
            self.height = Some(Tween::fixed(room));
            self.measured.set(0.0);
            self.label = next;
            self.opacity = Tween::fixed(0.0);
        }

        // Keep a previous message's space while checking. A quick response
        // with the same line count need not move any of the buttons.
        if hold && self.label.is_none() {
            self.height = self.height.map(|height| Tween::fixed(height.value(now)));
            return false;
        }
        if let Some(height) = self.height {
            let target = self.measured.get();
            if clock.reduce_motion() {
                self.height = None;
            } else if self.label.is_some() && target == 0.0 {
                return true;
            } else if height.target() != target {
                self.height = Some(clock.tween_at(now, height.value(now), target, Motion::SIDEBAR));
            } else if height.done(now) {
                self.height = None;
            }
        }
        if self.label.is_some() && self.opacity.target() == 0.0 {
            let start = if self.height.is_some() && alpha == 0.0 { now.after(0.08) } else { now };
            self.opacity = clock.tween_at(start, alpha, 1.0, Motion::SIDEBAR_FADE);
        }
        self.height.is_some() || !self.opacity.done(now)
    }

    fn element(&self, now: Time, row: impl FnOnce(&T) -> gpui::Div) -> Option<gpui::Div> {
        let Some(label) = self.label.as_ref() else {
            let height = self.height?.value(now);
            return (height > 0.0).then(|| div().h(px(height)).flex_none());
        };
        let measured = self.measured.clone();
        Some(
            div()
                .flex()
                .flex_col()
                .flex_none()
                .when_some(self.height, |clip, height| clip.h(px(height.value(now))).overflow_hidden())
                .opacity(self.opacity.value(now))
                .on_children_prepainted(move |children, _, _| {
                    if let Some(bounds) = children.first() {
                        measured.set(f32::from(bounds.size.height));
                    }
                })
                .child(row(label).flex_none().pt(px(6.0))),
        )
    }
}

struct UpdateMotion {
    checking: Tween,
    release: UpdateRow<String>,
    feedback: UpdateRow<&'static str>,
}

impl UpdateMotion {
    fn new(checking: bool, release: Option<String>, feedback: Option<&'static str>) -> Self {
        Self {
            checking: Tween::fixed(f32::from(checking)),
            release: UpdateRow::new(release),
            feedback: UpdateRow::new(feedback),
        }
    }

    fn update(
        &mut self,
        checking: bool,
        release: Option<String>,
        feedback: Option<&'static str>,
        clock: &Clock,
        now: Time,
    ) -> bool {
        let target = f32::from(checking);
        if self.checking.target() != target {
            let busy = self.checking.value(now);
            let motion = Motion { seconds: 0.22 * (target - busy).abs(), ..PAGE_SWAP };
            self.checking = clock.tween_at(now, busy, target, motion);
        }
        let link = self.release.update(release, false, clock, now);
        let message = self.feedback.update(feedback, checking, clock, now);
        link || message || !self.checking.done(now)
    }
}

/// What inspired honeyamp: the name, what it is, its site.
const INSPIRED: [(&str, &str, &str); 3] = [
    ("MusicBee", "card-musicbee", "https://getmusicbee.com/"),
    ("Poweramp", "card-poweramp", "https://powerampapp.com/"),
    ("Sonora", "card-sonora", "https://github.com/sonorahq/sonora"),
];

/// A library honeyamp is built with, as the Thanks card names it.
struct Library {
    name: &'static str,
    role: &'static str,
    license: &'static str,
    url: &'static str,
    /// Whether a crate of `Cargo.lock` is part of it: it is not counted among the rest.
    includes: fn(&str) -> bool,
}

/// The main libraries, by what they do for the player.
const BUILT_WITH: [Library; 10] = [
    Library {
        name: "GPUI",
        role: "card-gpui",
        license: "Apache-2.0",
        url: "https://github.com/zed-industries/gpui",
        includes: |name| matches!(name, "gpui" | "gpui-macros") || name.starts_with("gpui_"),
    },
    Library {
        name: "Symphonia",
        role: "card-symphonia",
        license: "MPL-2.0",
        url: "https://github.com/pdeljanov/Symphonia",
        includes: |name| name.starts_with("symphonia") && name != "symphonia-adapter-libopus",
    },
    Library {
        name: "libopus",
        role: "card-opus",
        license: "BSD-3-Clause",
        url: "https://opus-codec.org/",
        includes: |name| matches!(name, "opusic-sys" | "symphonia-adapter-libopus"),
    },
    Library {
        name: "cpal",
        role: "card-cpal",
        license: "Apache-2.0",
        url: "https://github.com/RustAudio/cpal",
        includes: |name| name == "cpal",
    },
    Library {
        name: "Rubato",
        role: "card-rubato",
        license: "MIT/Apache-2.0",
        url: "https://github.com/HEnquist/rubato",
        includes: |name| name == "rubato",
    },
    Library {
        name: "Lofty",
        role: "card-lofty",
        license: "MIT/Apache-2.0",
        url: "https://github.com/Serial-ATA/lofty-rs",
        includes: |name| name.starts_with("lofty"),
    },
    Library {
        name: "nucleo",
        role: "card-nucleo",
        license: "MPL-2.0",
        url: "https://github.com/helix-editor/nucleo",
        includes: |name| name.starts_with("nucleo"),
    },
    Library {
        name: "SQLite",
        role: "card-sqlite",
        license: "card-domain",
        url: "https://sqlite.org/",
        includes: |name| matches!(name, "rusqlite" | "libsqlite3-sys"),
    },
    Library {
        name: "image",
        role: "card-image",
        license: "MIT/Apache-2.0",
        url: "https://github.com/image-rs/image",
        includes: |name| name == "image",
    },
    Library {
        name: "notify",
        role: "card-notify",
        license: "CC0-1.0",
        url: "https://github.com/notify-rs/notify",
        includes: |name| name.starts_with("notify"),
    },
];

/// The crates of `Cargo.lock` from outside the workspace, one per line, listed when
/// the app was built (see `build.rs`).
const LOCKED_CRATES: &str = include_str!(concat!(env!("OUT_DIR"), "/crates.txt"));

/// How many crates the app is built from besides those the card names.
fn more_crates() -> usize {
    LOCKED_CRATES
        .lines()
        .filter(|name| !name.is_empty() && !BUILT_WITH.iter().any(|library| (library.includes)(name)))
        .count()
}

/// A friend who tested honeyamp, from `assets/thanks.toml`.
#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Friend {
    name: String,
    #[serde(default)]
    url: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct ThanksFile {
    #[serde(default)]
    friends: Vec<Friend>,
}

/// The friends of `assets/thanks.toml`; none if the file cannot be read.
fn read_friends(text: &str) -> Vec<Friend> {
    match toml::from_str::<ThanksFile>(text) {
        Ok(file) => file.friends.into_iter().filter(|friend| !friend.name.trim().is_empty()).collect(),
        Err(error) => {
            log::warn(format_args!("assets/thanks.toml cannot be read: {error}"));
            Vec::new()
        }
    }
}

static FRIENDS: LazyLock<Vec<Friend>> = LazyLock::new(|| read_friends(include_str!("../../assets/thanks.toml")));

/// A row of the Thanks card the cursor stops at: each opens a page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ThanksRow {
    Friend(usize),
    Inspired(usize),
    Library(usize),
}

impl ThanksRow {
    /// Every row the cursor stops at, from the top: the friends with a page, what
    /// inspired honeyamp, the libraries.
    fn all() -> &'static [ThanksRow] {
        static ROWS: LazyLock<Vec<ThanksRow>> = LazyLock::new(|| {
            FRIENDS
                .iter()
                .enumerate()
                .filter(|(_, friend)| friend.url.is_some())
                .map(|(at, _)| ThanksRow::Friend(at))
                .chain((0..INSPIRED.len()).map(ThanksRow::Inspired))
                .chain((0..BUILT_WITH.len()).map(ThanksRow::Library))
                .collect()
        });
        &ROWS
    }

    fn url(self) -> Option<String> {
        match self {
            ThanksRow::Friend(at) => FRIENDS.get(at).and_then(|friend| friend.url.clone()),
            ThanksRow::Inspired(at) => Some(INSPIRED[at].2.to_string()),
            ThanksRow::Library(at) => Some(BUILT_WITH[at].url.to_string()),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ThanksFocus {
    Back,
    Link(usize),
}

impl ThanksFocus {
    fn step(current: Option<Self>, forward: bool) -> Self {
        match (current, forward) {
            (Some(Self::Link(i)), true) => Self::Link((i + 1).min(ThanksRow::all().len() - 1)),
            (Some(Self::Link(i)), false) if i > 0 => Self::Link(i - 1),
            (_, true) => Self::Link(0),
            (_, false) => Self::Back,
        }
    }

    // Keep the link slots aligned with the scrollable rows. Back lives in the header.
    fn slot(self) -> usize {
        match self {
            Self::Link(i) => i,
            Self::Back => ThanksRow::all().len(),
        }
    }
}

/// Which card shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Page {
    About,
    Thanks,
}

/// What the cards keep while they are shown: the card, the change from the other one,
/// the link chosen on each and the list of the Thanks card with its smooth scroll.
pub(super) struct AboutState {
    page: Page,
    /// About is at 0, Thanks at 1.
    position: Tween,
    /// Natural page heights at their own widths, including wrapped translations.
    heights: [Rc<Cell<f32>>; 2],
    updates: Option<UpdateMotion>,
    /// The action chosen on the About card, initially none.
    link: Option<AboutLink>,
    thanks_focus: Option<ThanksFocus>,
    /// For each row of the Thanks card, its place among the children of the list, to
    /// find it on screen.
    row_children: Vec<usize>,
    outlines: [Outline<usize>; 2],
    link_fades: Vec<Tween>,
    row_fades: Vec<Tween>,
    scroll: ScrollHandle,
    friends: ScrollHandle,
    /// Where the list is going, while the keys move it.
    glide: Option<Spring>,
    /// A navigation key can arrive before Thanks has laid out its rows.
    pending_follow: bool,
    /// How far the ambience (the glow's breath, the flight of the specks) has come, in
    /// seconds: it moves while the card is open, also with the window in the
    /// background, and stands still with reduced motion.
    phase: f32,
    /// The time of the last frame drawn, to move `phase` on.
    last_frame: Option<Time>,
    light: MusicLight,
    shadow: theme::SoftShadow,
}

impl Default for AboutState {
    fn default() -> Self {
        Self {
            page: Page::About,
            position: Tween::fixed(0.0),
            heights: Default::default(),
            updates: None,
            link: None,
            thanks_focus: None,
            row_children: Vec::new(),
            outlines: Default::default(),
            link_fades: Vec::new(),
            row_fades: Vec::new(),
            scroll: ScrollHandle::new(),
            friends: ScrollHandle::new(),
            glide: None,
            pending_follow: false,
            phase: 0.0,
            last_frame: None,
            light: MusicLight::default(),
            shadow: theme::SoftShadow::default(),
        }
    }
}

/// How long one breath of the glow behind the icon takes, in seconds.
const BREATH: f32 = 4.8;
/// How long the specks take to fly their figure of eight once, and how far it reaches
/// beside and above the centre of the icon.
const FLIGHT: f32 = 9.0;
const FLIGHT_REACH: (f32, f32) = (122.0, 30.0);
/// How long the icon takes to lift and settle once, in seconds. It does not move: GPUI
/// places an image on whole device pixels, so a float of a pixel or two goes in
/// visible steps. Its shadow lifts instead, softer and fainter as if the icon rose,
/// which is drawn smoothly.
const LIFT_TIME: f32 = 5.6;
/// The specks: where each is on the loop (a share of it), how bright it is at most, its
/// size, and how many fading dots trail it, how far apart (radians of the loop).
const SPECKS: [(f32, f32, f32, usize); 3] = [(0.0, 1.0, 4.0, 8), (0.37, 0.55, 2.6, 5), (0.71, 0.4, 2.2, 4)];
const TRAIL_STEP: f32 = 0.075;

/// What moves on the cards at one frame.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Ambience {
    /// The time of the ambience, in seconds; still with reduced motion.
    t: f32,
    /// The glow follows bass and overall loudness, especially after a quiet passage.
    beat: f32,
}

impl Ambience {
    /// The music gradually takes over from the slow resting glow.
    fn glow(self) -> f32 {
        let breath = 0.5 - 0.5 * (self.t * std::f32::consts::TAU / BREATH).cos();
        // A low resting glow leaves room for the music to lift it.
        0.25 + 0.12 * breath * (1.0 - self.beat) + 0.75 * self.beat
    }

    /// How far the icon's shadow has lifted, from 0 (settled) to 1.
    fn lift(self) -> f32 {
        0.5 - 0.5 * (self.t * std::f32::consts::TAU / LIFT_TIME).cos()
    }

    /// Where a point `behind` radians behind the speck at `share` of the loop is, from
    /// the centre of the icon, and whether it passes in front of the icon.
    fn speck(self, share: f32, behind: f32) -> (f32, f32, bool) {
        let angle = (self.t / FLIGHT + share) * std::f32::consts::TAU - behind;
        let (reach_x, reach_y) = FLIGHT_REACH;
        (reach_x * angle.sin(), reach_y * (2.0 * angle).sin(), angle.cos() > 0.0)
    }
}

/// The opening glow peaks at a quarter second. Even the first frame at zero
/// needs another frame, so only return None once the glow has settled.
pub(super) fn opening_flare(since: f32, reduce_motion: bool) -> Option<f32> {
    const PEAK: f32 = 0.25;
    const END: f32 = 1.3;
    if reduce_motion || since >= END {
        None
    } else if since < PEAK {
        Some(Easing::OutCubic.apply(since / PEAK))
    } else {
        Some(1.0 - Easing::InOutCubic.apply((since - PEAK) / (END - PEAK)))
    }
}

/// The loudness of the low bands in `levels`, for the glow's pulse.
pub(super) fn beat(levels: &honeyamp_ui::spectrum::Levels) -> f32 {
    let low = &levels.bands[..3];
    (low.iter().sum::<f32>() / low.len() as f32 * levels.live).clamp(0.0, 1.0)
}

impl AboutState {
    /// The About card as it opens: no link chosen.
    pub(super) fn reset(&mut self) {
        *self = AboutState::default();
    }

    fn turn_to(&mut self, page: Page, cx: &App) {
        let clock = Clock::global(cx);
        self.turn_at(page, clock, clock.now());
    }

    fn turn_at(&mut self, page: Page, clock: &Clock, now: Time) {
        if self.page == page {
            return;
        }
        let at = self.position.value(now);
        let target = f32::from(page == Page::Thanks);
        let seconds = (target - at).abs() * PAGE_SWAP.seconds;
        self.position = clock.tween_at(now, at, target, Motion { seconds, ..PAGE_SWAP });
        self.page = page;
        if page == Page::About {
            self.link = Some(AboutLink::Thanks);
        } else if at <= 0.5 {
            // A reversal while Thanks is still visible keeps its cursor and scroll.
            self.thanks_focus = None;
            self.row_children.clear();
            self.row_fades.clear();
            self.glide = None;
            self.pending_follow = false;
            self.outlines[Page::Thanks as usize].reset();
            self.scroll.set_offset(point(px(0.0), px(0.0)));
        }
    }

    fn visible_page(&self, now: Time) -> (Page, f32) {
        let offset = self.position.value(now) * 2.0 - 1.0;
        let page = if offset < 0.0 { Page::About } else { Page::Thanks };
        (page, Easing::OutCubic.apply(offset.abs()))
    }

    fn accepts_links(&self, page: Page, now: Time) -> bool {
        let (visible, opacity) = self.visible_page(now);
        page == self.page && page == visible && opacity > 0.5
    }

    fn frame_amount(&self, now: Time, reduced: bool) -> f32 {
        if reduced {
            return f32::from(self.visible_page(now).0 == Page::Thanks);
        }
        // Make room for the Thanks header before it becomes readable.
        Easing::InOutCubic.apply((self.position.value(now) / 0.72).min(1.0))
    }

    /// Vertical range in list coordinates. The friend links wrap, and their
    /// entire group can be taller than the viewport in a small window.
    fn row_range(&self) -> Option<(f32, f32)> {
        let ThanksFocus::Link(row) = self.thanks_focus? else { return None };
        let child = self.scroll.bounds_for_item(*self.row_children.get(row)?)?;
        let mut top = child.top() - self.scroll.bounds().top();
        let mut height = child.size.height;
        if let ThanksRow::Friend(index) = ThanksRow::all()[row] {
            let pill = self.friends.bounds_for_item(index)?;
            top += pill.top() - self.friends.bounds().top();
            height = pill.size.height;
        }
        Some((top.into(), (top + height).into()))
    }

    fn selected_row_visible(&self) -> bool {
        if self.thanks_focus == Some(ThanksFocus::Back) {
            return true;
        }
        let Some((top, bottom)) = self.row_range() else { return false };
        let offset = f32::from(self.scroll.offset().y);
        row_visible(top + offset, bottom + offset, self.scroll.bounds().size.height.into())
    }

    /// Moves the list so that the row chosen shows whole, with some room around it.
    fn follow_row(&mut self, cx: &App) {
        self.pending_follow = matches!(self.thanks_focus, Some(ThanksFocus::Link(_))) && self.row_children.is_empty();
        let Some((top, bottom)) = self.row_range() else { return };
        let height = f32::from(self.scroll.bounds().size.height);
        let most = f32::from(self.scroll.max_offset().y).max(0.0);
        let at = -f32::from(self.scroll.offset().y);
        // A wheel event cancels the glide. Until then follow its goal, not the
        // previous frame's offset, which can trail by several rows on key repeat.
        let glide = self.glide.get_or_insert_with(|| Spring::rest(at));
        let pitch = (bottom - top).max(1.0);
        let (margin, stiffness) = Spring::list_follow(pitch, (height - pitch) * 0.8);
        let wanted = glide.target().max(bottom + margin - height).min(top - margin);
        // Show the ends of the list without hiding the selection in the edge fades.
        let rows = self.row_children.len();
        let wanted = match self.thanks_focus {
            Some(ThanksFocus::Link(0)) => (bottom + margin.min(28.) - height).clamp(0., top.max(0.)),
            Some(ThanksFocus::Link(row)) if row + 1 == rows => most.min(top - margin.min(20.)),
            _ => wanted,
        }
        .clamp(0.0, most);
        let clock = Clock::global(cx);
        let now = clock.now();
        clock.spring_to_at(now, glide, wanted, stiffness);
    }
}

/// The decoded icon, made once.
struct AboutIcon(Option<Arc<RenderImage>>);

impl Global for AboutIcon {}

pub(super) fn about_icon(cx: &mut App) -> Option<Arc<RenderImage>> {
    if let Some(icon) = cx.try_global::<AboutIcon>() {
        return icon.0.clone();
    }
    let decoded = crate::tray::decode_png(ICON)
        .inspect_err(|error| log::warn(format_args!("the app icon cannot be shown: {error}")))
        .ok()
        .and_then(|(rgba, width, height)| images::render_image(width, height, rgba));
    cx.set_global(AboutIcon(decoded.clone()));
    decoded
}

/// A vertical strip of square RGBA frames at the original 10 fps.
struct Signature(Vec<Arc<RenderImage>>);

impl Global for Signature {}

impl Signature {
    fn decode() -> Result<Self, String> {
        let (rgba, side, height) = crate::tray::decode_png(include_bytes!("../../assets/signature.png"))?;
        if side == 0 || !height.is_multiple_of(side) {
            return Err("invalid signature strip".into());
        }
        let frames = rgba
            .chunks_exact(4 * side as usize * side as usize)
            .filter_map(|pixels| images::render_image(side, side, pixels.to_vec()))
            .collect();
        Ok(Self(frames))
    }

    fn frame(&self, time: f32) -> Option<Arc<RenderImage>> {
        let index = ((time * 10.0) as usize).checked_rem(self.0.len())?;
        self.0.get(index).cloned()
    }
}

fn signature(time: f32, short: bool, palette: &Palette, cx: &mut App) -> gpui::Div {
    if cx.try_global::<Signature>().is_none() {
        let signature = Signature::decode().unwrap_or_else(|error| {
            log::warn(format_args!("the signature cannot be shown: {error}"));
            Signature(Vec::new())
        });
        cx.set_global(signature);
    }
    let image = cx.global::<Signature>().frame(time);
    ImageStore::track_option(cx, image.as_ref());
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .mt(px(if short { 4.0 } else { 12.0 }))
        .gap(px(4.0))
        .text_size(px(12.0))
        .line_height(px(16.0))
        .text_color(palette.text_3)
        .child("built with")
        .child(div().text_color(gpui::rgb(0xff595e)).child("❤️"))
        .child("by")
        .child(div().font_weight(FontWeight::MEDIUM).text_color(palette.text_2).child("archhaze24"))
        // The frames have more transparent space above the face than below the feet.
        .when_some(image, |row, frame| row.child(img(frame).size(px(16.0)).mt(px(-2.0))))
}

impl MainWindow {
    /// A key pressed while the About card or the Thanks card is shown. Returns whether
    /// it was the card's: the keys that choose and open links, and Escape. Other keys
    /// (Space, the volume) go on as usual.
    pub(super) fn about_key(
        &mut self,
        stroke: KeyStroke,
        pressed: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let shift = Modifiers { shift: true, ..Modifiers::NONE };
        let plain = |key| stroke == KeyStroke::plain(key);
        let char = |c| stroke == KeyStroke::plain(Key::Char(c));
        let back =
            plain(Key::Left) || plain(Key::Up) || char('h') || char('k') || stroke == KeyStroke::new(shift, Key::Tab);
        let on = plain(Key::Right) || plain(Key::Down) || char('l') || char('j') || plain(Key::Tab);
        let state = &mut self.about_state;
        if back || on || state.page == Page::Thanks && (plain(Key::Home) || plain(Key::End)) {
            keyboard_cursor::show(window, cx);
        }
        // A click can hide the selection without changing the chosen link.
        // Reveal it before letting Enter open a browser or start a check.
        let reveal = plain(Key::Enter) && keyboard_cursor::show(window, cx);
        match state.page {
            Page::About => {
                if plain(Key::Escape) {
                    self.set_about(false, cx);
                } else if back || on {
                    state.link = Some(AboutLink::step(state.link, on, updates::available(cx).is_some()));
                } else if plain(Key::Enter) {
                    if !reveal
                        && let Some(link) = state.link
                        && (link == AboutLink::Thanks || state.accepts_links(Page::About, Clock::global(cx).now()))
                    {
                        self.open_about_link(link, cx);
                    }
                } else {
                    return false;
                }
            }
            Page::Thanks => {
                let previous = state.thanks_focus;
                if plain(Key::Escape) {
                    state.turn_to(Page::About, cx);
                } else if plain(Key::Home) || plain(Key::End) {
                    let index = if plain(Key::Home) { 0 } else { ThanksRow::all().len() - 1 };
                    state.thanks_focus = Some(ThanksFocus::Link(index));
                    state.follow_row(cx);
                } else if (back || on) && previous.is_some() && state.glide.is_none() && !state.selected_row_visible() {
                    // The wheel cancels the glide. Let keyboard scrolling finish normally.
                    state.follow_row(cx);
                    cx.default_global::<crate::keyseq::ShortcutPress>().capture(pressed);
                } else if back || on {
                    state.thanks_focus = Some(ThanksFocus::step(previous, on));
                    state.follow_row(cx);
                } else if plain(Key::Enter) {
                    // A wheel scroll can hide the chosen link. Reveal it before
                    // handing anything to the browser on a fresh press.
                    if reveal
                        || !state.accepts_links(Page::Thanks, Clock::global(cx).now())
                        || !state.selected_row_visible()
                    {
                        state.follow_row(cx);
                    } else if let Some(focus) = previous {
                        match focus {
                            ThanksFocus::Back => state.turn_to(Page::About, cx),
                            ThanksFocus::Link(i) => {
                                if let Some(url) = ThanksRow::all()[i].url() {
                                    cx.open_url(&url);
                                }
                            }
                        }
                    }
                } else {
                    return false;
                }
            }
        }
        cx.notify();
        true
    }

    pub(crate) fn notify_update(&mut self, message: &str, window: &mut Window, cx: &mut Context<Self>) {
        if !self.about {
            self.notify_user(message.to_owned(), window, cx);
        }
    }

    fn open_about_link(&mut self, link: AboutLink, cx: &mut Context<Self>) {
        match link {
            AboutLink::Check => {
                if !updates::checking(cx) {
                    updates::manual(cx);
                }
            }
            AboutLink::Release => {
                if let Some(update) = &self.about_state.updates
                    && update.release.visible(Clock::global(cx).now())
                    && update.release.label == updates::available(cx)
                {
                    updates::open(cx);
                }
            }
            AboutLink::GitHub => cx.open_url(GITHUB),
            AboutLink::License => cx.open_url(LICENSE),
            AboutLink::Thanks => self.about_state.turn_to(Page::Thanks, cx),
        }
        cx.notify();
    }

    /// The card over the window, while it shows.
    pub(super) fn about_element(
        &mut self,
        now: Time,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Div> {
        let shown = self.about_shown.value(now);
        if !self.about_shown.done(now) {
            honeyamp_ui::debug::animate(window, cx, "about card");
        }
        if shown <= 0.0 {
            return None;
        }
        let frame = Frame::begin(window, cx);
        let palette = frame.palette;
        let image = about_icon(cx);
        ImageStore::track_option(cx, image.as_ref());
        let reduce = Clock::global(cx).reduce_motion();
        // The ambience moves while the card is open, the window in front or not (in the
        // background at the power policy's rate for such windows), and never with
        // reduced motion or in the saver tier.
        let alive = self.about && !reduce && !honeyamp_ui::power::still(cx);
        let ambience = {
            let state = &mut self.about_state;
            let step = state.last_frame.map_or(0.0, |last| now.since(last).min(0.1));
            state.last_frame = Some(now);
            if alive {
                state.phase += step;
            }
            let beat = if alive {
                let levels = honeyamp_ui::spectrum::levels(window, cx, "about glow", honeyamp_ui::power::Pace::Visual);
                state.light = state.light.follow(Bands::of(&levels), step);
                state.light.level
            } else {
                state.light = MusicLight::default();
                0.0
            };
            if alive {
                // Endless and only for the look, like the visuals behind the lyrics: the
                // power tier and a window in the background hold it to fewer frames.
                honeyamp_ui::debug::animate_at(window, cx, "about ambience", honeyamp_ui::power::Pace::Visual);
            }
            Ambience { t: state.phase, beat }
        };
        let state = &mut self.about_state;
        if state.pending_follow && !state.row_children.is_empty() {
            state.follow_row(cx);
        }
        if let Some(glide) = &mut state.glide {
            let scale = window.scale_factor();
            let moving = glide.settle(now);
            let travel = ((glide.value(now) - glide.target()) * scale).round() / scale;
            state.scroll.set_offset(point(px(0.), px(-glide.target() - travel)));
            if moving {
                honeyamp_ui::debug::animate(window, cx, "thanks scroll");
            } else {
                state.glide = None;
            }
        }
        let (visible, presence) = state.visible_page(now);
        let turning = !state.position.done(now);
        if turning {
            honeyamp_ui::debug::animate(window, cx, "about page");
        }
        let amount = state.frame_amount(now, reduce);
        let available = (f32::from(window.viewport_size().width) - 20.0).max(3.0);
        let height = f32::from(window.viewport_size().height);
        let width = ABOUT_WIDTH.min(available) + amount * (THANKS_WIDTH.min(available) - ABOUT_WIDTH.min(available));
        let [small, large] = state.heights.each_ref().map(|height| height.get());
        let measured = turning && small > 0.0 && large > 0.0;
        let fade = honeyamp_ui::fades::CardFade::new(shown);
        let mut resizing = turning;
        let mut frame_card = card_frame(&palette, ambience.glow(), 1.0 - 0.4 * amount)
            .overflow_hidden()
            .when(measured, |surface| surface.h(px(2.0 + small + amount * (large - small))));
        let interactive = self.about && state.accepts_links(visible, now);
        let rise = if reduce { 0.0 } else { (1.0 - shown) * RISE };
        let other = if visible == Page::About { Page::Thanks } else { Page::About };
        // Its old size may be stale after a resize or language change.
        if !turning {
            state.heights[other as usize].set(0.0);
            if visible == Page::Thanks {
                state.updates = None;
            }
        }
        // Lay out the destination under the visible page as soon as the turn starts.
        // Never rewrap text to fit an intermediate width.
        let show_cursor = keyboard_cursor::visible(window, cx);
        if state.link == Some(AboutLink::Release) && updates::available(cx).is_none() {
            state.link = None;
        }
        for page in [other, visible] {
            if page != visible && (!turning || measured) {
                continue;
            }
            let (fades, count, selected) = match page {
                Page::About => (&mut state.link_fades, AboutLink::ALL.len(), state.link.map(|link| link as usize)),
                Page::Thanks => {
                    (&mut state.row_fades, ThanksRow::all().len() + 1, state.thanks_focus.map(ThanksFocus::slot))
                }
            };
            fades.resize(count, Tween::fixed(0.0));
            let clock = Clock::global(cx);
            for (index, fade) in fades.iter_mut().enumerate() {
                let target = f32::from(show_cursor && selected == Some(index));
                if !show_cursor || clock.reduce_motion() {
                    *fade = Tween::fixed(target);
                } else if fade.target() != target {
                    *fade = clock.tween_at(now, fade.value(now), target, Motion { seconds: 0.11, ..Motion::FADE });
                }
            }
            if fades.iter().any(|fade| !fade.done(now)) {
                honeyamp_ui::debug::animate(window, cx, "about links");
            }
            let outline = &state.outlines[page as usize];
            if !show_cursor || selected.is_none() {
                outline.reset();
            }
            let cursor = CardCursor { selected: selected.filter(|_| show_cursor), outline, fades, now };
            let entity = cx.entity();
            let card = match page {
                Page::About => {
                    // While the frame grows, its inner edge rises above the centered page.
                    let above = if measured { (large - small).max(0.0) * amount * 0.5 } else { 0.0 };
                    let checking = updates::checking(cx);
                    let release = updates::available(cx);
                    let feedback = updates::feedback(cx).filter(|_| !checking);
                    let update =
                        state.updates.get_or_insert_with(|| UpdateMotion::new(checking, release.clone(), feedback));
                    if update.update(checking, release, feedback, clock, now) {
                        resizing = true;
                        honeyamp_ui::debug::animate(window, cx, "about updates");
                    }
                    // Reserve both widths so a brief check leaves the focus ring in place.
                    let width =
                        |key| honeyamp_ui::controls::label_width(&tr(key).into(), FontWeight::MEDIUM, 13.0, window, cx);
                    let check_width = width("update-check").max(width("update-checking"));
                    about_card(
                        image.clone(),
                        (cursor, update, check_width),
                        ambience,
                        &palette,
                        &frame.display_font,
                        (height, above),
                        entity,
                    )
                    .child(signature(ambience.t, height < SHORT_HEIGHT, &palette, cx))
                }
                Page::Thanks => {
                    let room = height - 2.0 * 24.0 - 120.0 - THANKS_FOOTER;
                    let (card, children) = thanks_card(
                        image.clone(),
                        (cursor, &state.scroll, &state.friends),
                        (available.min(THANKS_WIDTH), room.clamp(68.0, BODY_HEIGHT)),
                        ambience,
                        &palette,
                        &frame.display_font,
                        entity,
                    );
                    state.row_children = children;
                    card
                }
            };
            let height = state.heights[page as usize].clone();
            let natural = if page == Page::About { ABOUT_WIDTH } else { THANKS_WIDTH };
            let content = card.flex_none().w(px(natural.min(available) - 2.0));
            let layer = div()
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .when(measured || page != visible, |layer| layer.absolute().inset_0())
                .opacity(if page == visible { presence * fade.content } else { 0.0 })
                .on_children_prepainted(move |children, _, _| {
                    if let Some(bounds) = children.first() {
                        height.set(f32::from(bounds.size.height));
                    }
                })
                .child(content);
            frame_card = frame_card.child(layer);
        }
        let frame = div()
            .relative()
            .flex()
            .flex_col()
            .w(px(width))
            .max_w_full()
            .mt(px(rise))
            .opacity(fade.surface)
            .rounded(px(RADIUS));
        // The tint changes with the music. Reuse just the drop shadow
        // while the card stays the same size.
        let frame = if resizing {
            frame.shadow(honeyamp_ui::search_popup::popup_shadow())
        } else {
            frame.child(honeyamp_ui::search_popup::popup_shadow_layer(&state.shadow, RADIUS))
        };
        let closer = cx.entity();
        Some(
            div()
                .occlude()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .bg(palette.black(0.32 * shown))
                // A click beside the card closes it; the card keeps its own clicks.
                .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                    closer.update(cx, |this, cx| this.set_about(false, cx));
                })
                .child(
                    frame.child(frame_card.when(!interactive, |card| card.child(div().absolute().inset_0().occlude()))),
                ),
        )
    }
}

/// The ground of the cards: that of the command palette and the search popup, tinted
/// by the cover that plays as the rest of the window is.
fn ground(palette: &Palette) -> Rgba {
    Rgba { a: 1.0, ..palette.overlay }
}

/// The tinted glow breathes with the light behind the icon. It is
/// fainter on the Thanks card.
fn card_frame(palette: &Palette, glow: f32, strength: f32) -> gpui::Div {
    let accent = palette.accent_soft;
    let shadows = theme::glow(Rgba { a: (0.08 + 0.36 * glow) * strength, ..accent }, 12.0 + 14.0 * glow, 0.0);
    div()
        .occlude()
        .relative()
        .w_full()
        .flex()
        .flex_col()
        .rounded(px(RADIUS))
        .bg(ground(palette))
        .border_1()
        .border_color(palette.white(0.14))
        .shadow(shadows)
}

fn icon_light(glow: f32, strength: f32, palette: &Palette) -> Rgba {
    Rgba { a: (0.1 + 0.8 * glow) * strength, ..palette.accent_soft }
}

/// A soft round glow in the accent around a circle `side` across (a little larger than
/// the icon's rounded square, which hides its middle), as strong as `glow` (from
/// [`Ambience::glow`]) times `strength`.
fn icon_glow(side: f32, glow: f32, strength: f32, palette: &Palette) -> gpui::Div {
    // Only the blurred shadow of the circle shows, reaching well past the icon in front
    // of it: a glow without an edge.
    div().absolute().size(px(side)).rounded_full().shadow(theme::glow(
        icon_light(glow, strength, palette),
        side * (0.22 + 0.12 * glow),
        side * 0.22 * glow,
    ))
}

/// A speck, or a dot of its trail: where it is from the centre of the icon, its radius,
/// how bright it is, and whether it glows (the speck itself, not its trail).
#[derive(Clone, Copy, Debug, PartialEq)]
struct Dot {
    x: f32,
    y: f32,
    radius: f32,
    alpha: f32,
    glows: bool,
}

/// The rings of a speck's glow, from the outermost: how far each reaches past the
/// speck and how strong it is, as a share of the speck's brightness. Drawn over each
/// other they fade out from the speck like a small blur.
const SPECK_GLOW: [(f32, f32); 3] = [(3.5, 0.08), (2.2, 0.12), (1.1, 0.16)];

/// The specks of `dots` around the centre of the element, in `light` with a glow of
/// `glow`. They are drawn as round paths, which GPUI places at any fraction of a pixel:
/// a rounded div would snap to whole device pixels, and step and change its size by a
/// pixel as it flies.
fn specks(dots: Vec<Dot>, light: Rgba, glow: Rgba) -> gpui::Canvas<()> {
    gpui::canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let centre = bounds.center();
            let disc = |x: f32, y: f32, radius: f32| {
                let (x, y, r) = (centre.x + px(x), centre.y + px(y), px(radius));
                let mut path = gpui::PathBuilder::fill();
                path.move_to(point(x + r, y));
                path.arc_to(point(r, r), px(0.0), false, true, point(x - r, y));
                path.arc_to(point(r, r), px(0.0), false, true, point(x + r, y));
                path.close();
                path.build().ok()
            };
            for dot in &dots {
                if dot.glows {
                    for (reach, share) in SPECK_GLOW {
                        if let Some(path) = disc(dot.x, dot.y, dot.radius + reach) {
                            window.paint_path(path, Rgba { a: dot.alpha * share, ..glow });
                        }
                    }
                }
                if let Some(path) = disc(dot.x, dot.y, dot.radius) {
                    window.paint_path(path, Rgba { a: dot.alpha, ..light });
                }
            }
        },
    )
}

/// The icon of the About card in its little sky: the glow breathing behind it, the
/// icon's shadow lifting and settling, and the specks flying a figure of eight around
/// it with faint trails, in front of the icon on one half of their loop and behind it
/// on the other.
fn about_hero(image: Option<Arc<RenderImage>>, ambience: Ambience, palette: &Palette) -> gpui::Div {
    let height = ICON_SIZE + 2.0 * (FLIGHT_REACH.1 - ICON_SIZE / 2.0).max(8.0);
    let centre_y = height / 2.0;
    let glow_side = ICON_SIZE * 0.9;
    let mut front = Vec::new();
    let mut back = Vec::new();
    for (share, brightness, size, trail) in SPECKS {
        for step in 0..=trail {
            let (x, y, in_front) = ambience.speck(share, step as f32 * TRAIL_STEP);
            let fade = 1.0 - step as f32 / (trail as f32 + 1.0);
            let side = size * (0.45 + 0.55 * fade);
            // Behind the icon a speck is dimmer, as if further away; the music brightens it.
            let depth = if in_front { 1.0 } else { 0.55 };
            let alpha = brightness * fade * fade * depth * (0.75 + 0.25 * ambience.beat);
            let dot = Dot { x, y, radius: side / 2.0, alpha, glows: step == 0 };
            if in_front { front.push(dot) } else { back.push(dot) }
        }
    }
    let (light, glow) = (palette.light, palette.accent_soft);
    div()
        .relative()
        .w_full()
        .h(px(height))
        .flex()
        .items_center()
        .justify_center()
        .child(
            icon_glow(glow_side, ambience.glow(), 1.0, palette)
                .top(px(centre_y - glow_side / 2.0))
                .left(gpui::relative(0.5))
                .ml(px(-glow_side / 2.0)),
        )
        .child(specks(back, light, glow).absolute().inset_0())
        .child(app_icon(image, ICON_SIZE, 22.0, ambience.lift()))
        .child(specks(front, light, glow).absolute().inset_0())
}

/// The app icon `side` wide, with a soft shadow under its rounded square that softens
/// and fades as the icon lifts (`lift`, from 0 to 1). Only the shadow's blur and
/// strength change, never its place or size, which GPUI would snap to whole pixels.
fn app_icon(image: Option<Arc<RenderImage>>, side: f32, shadow: f32, lift: f32) -> gpui::Div {
    let inset = side * ICON_INSET;
    let square = side - 2.0 * inset;
    // Around the shadow of before (a blur of `shadow`, 0.45 strong) on the average.
    let blur = shadow * (0.8 + 0.4 * lift);
    let strength = 0.5 - 0.1 * lift;
    div()
        .size(px(side))
        .flex_none()
        .relative()
        .child(
            div()
                .absolute()
                .top(px(inset))
                .left(px(inset))
                .size(px(square))
                .rounded(px(square * ICON_CORNER))
                .shadow(theme::drop_shadow(shadow * 0.5, blur, -shadow * 0.2, strength)),
        )
        .when_some(image, |frame, image| frame.child(img(image).absolute().inset_0().size(px(side))))
}

/// Only the fill and text fade independently. Each page has one outline
/// that follows its destination through layout changes and scrolling.
struct CardCursor<'a> {
    selected: Option<usize>,
    outline: &'a Outline<usize>,
    fades: &'a [Tween],
    now: Time,
}

impl CardCursor<'_> {
    fn strength(&self, index: usize) -> f32 {
        self.fades[index].value(self.now)
    }

    fn overlay(&self, radius: f32, palette: &Palette) -> Option<gpui::Canvas<()>> {
        self.selected.map(|index| self.outline.overlay(index, radius, 1., Rgba { a: 0.9, ..palette.accent_soft }))
    }
}

/// The About card with the current highlight of each link.
fn about_card(
    image: Option<Arc<RenderImage>>,
    links: (CardCursor<'_>, &UpdateMotion, f32),
    ambience: Ambience,
    palette: &Palette,
    display: &SharedString,
    (height, above): (f32, f32),
    entity: gpui::Entity<MainWindow>,
) -> gpui::Div {
    let (cursor, update, check_width) = links;
    let now = cursor.now;
    let busy = update.checking.value(now);
    let short = height < SHORT_HEIGHT;
    let compact = height < 320.;
    let inset = px(if short { 10.0 } else { 20.0 });
    let button = |link: AboutLink, label: SharedString| {
        let enabled = match link {
            AboutLink::Check => update.checking.target() == 0.0,
            AboutLink::Release => update.release.visible(now),
            _ => true,
        };
        let index = link as usize;
        let entity = entity.clone();
        let ink = match link {
            AboutLink::Check => honeyamp_ui::tint::mix(palette.text_2, palette.text_3, busy),
            AboutLink::Release => palette.accent_soft,
            _ => palette.text_2,
        };
        let accent = link == AboutLink::Release;
        let edge = if accent { Rgba { a: 0.27, ..palette.accent_soft } } else { palette.white(0.11) };
        let button = div()
            .id(("about-link", index))
            .relative()
            .border_1()
            .border_color(edge)
            .when(cursor.selected == Some(index), |button| button.child(cursor.outline.marker()))
            .min_h(px(28.0))
            .max_w_full()
            .px(px(if short { 7.0 } else { 10.0 }))
            .flex()
            .items_center()
            .text_center()
            .rounded(px(8.0))
            .text_size(px(13.0))
            .line_height(px(18.0))
            .font_weight(FontWeight::MEDIUM)
            .text_color(if accent { ink } else { honeyamp_ui::tint::mix(ink, palette.text, cursor.strength(index)) })
            .when(enabled, |button| {
                button.cursor_pointer().on_click(move |_, _, cx| {
                    entity.update(cx, |this, cx| {
                        if !this.about || !this.about_state.accepts_links(Page::About, Clock::global(cx).now()) {
                            return;
                        }
                        this.about_state.link = Some(link);
                        this.open_about_link(link, cx);
                    });
                })
            });
        let button = if link == AboutLink::Check {
            let opacity = Easing::InOutCubic.apply((2.0 * busy - 1.0).abs());
            button.child(div().min_w_0().w(px(check_width)).opacity(opacity).child(label))
        } else {
            button.child(label)
        };
        let (rest, hover) = if accent {
            (Rgba { a: 0.10, ..palette.accent_soft }, Rgba { a: 0.19, ..palette.accent_soft })
        } else {
            (palette.white(0.045), palette.white(0.105))
        };
        HoverTint::new(button, rest, if enabled { hover } else { rest })
    };
    let row = || div().flex().flex_wrap().justify_center().gap(px(6.0));
    let check = tr(if busy < 0.5 { "update-check" } else { "update-checking" });
    let links = div()
        .relative()
        .px(inset)
        .mt(px(if short { 8.0 } else { 18.0 }))
        .flex()
        .flex_none()
        .flex_col()
        .child(row().child(button(AboutLink::Check, check.into())))
        .children(update.release.element(now, |version| {
            let label = honeyamp_i18n::format("update-open", &[("version", version.as_str().into())]);
            row().child(button(AboutLink::Release, label.into()))
        }))
        .children(update.feedback.element(now, |message| {
            div().text_size(px(12.0)).line_height(px(16.0)).text_center().text_color(palette.text_2).child(*message)
        }))
        .child(
            row()
                .mt(px(6.0))
                .child(button(AboutLink::GitHub, tr("card-github").into()))
                .child(button(AboutLink::License, tr("card-license").into()))
                .child(button(AboutLink::Thanks, tr("card-thanks").into())),
        )
        .children(cursor.overlay(8., palette));
    let icon = if short {
        let side = if compact { 32. } else { 60. };
        div()
            .relative()
            .size(px(side))
            .flex_none()
            .child(icon_glow(side, ambience.glow(), 0.7, palette))
            .child(app_icon(image, side, side * 0.2, ambience.lift()))
    } else {
        about_hero(image, ambience, palette)
    };
    let title = div()
        .font_family(display.clone())
        .font_weight(FontWeight::BOLD)
        .text_size(px(if compact { 19. } else { 26. }))
        .line_height(px(if compact { 24. } else { 32. }))
        .child("honeyamp");
    let heading =
        div().flex().items_center().gap(px(4.)).when(!compact, |heading| heading.flex_col()).child(icon).child(title);
    // Keep the version visible above the actions even in a short window.
    let details = div()
        .pt(px(above
            + if compact {
                4.
            } else if short {
                8.
            } else {
                20.
            }))
        .px(inset)
        .flex()
        .flex_none()
        .flex_col()
        .items_center()
        .child(heading)
        .child(
            div()
                .mt(px(2.0))
                .text_size(px(12.0))
                .line_height(px(16.0))
                .font_features(tabular())
                .text_color(palette.text_3)
                .child(SharedString::from(honeyamp_i18n::format(
                    "card-version",
                    &[("version", build_info::CRATE_VERSION.into())],
                ))),
        )
        // A build that will still change says what it is, as the title strip's badge does.
        .children(build_info::Mark::current().map(|mark| {
            super::views::mark_pill(mark.label(), palette)
                .mt(px(if compact { 4. } else { 8. }))
                .font_features(tabular())
        }))
        .child(
            div()
                .mt(px(14.0))
                .text_center()
                .text_size(px(13.0))
                .line_height(px(18.0))
                .text_color(palette.text_2)
                .child("a damn good music player for nerds"),
        );
    div()
        .flex()
        .flex_col()
        .max_h(px((height - 22.0).max(64.0)))
        .pb(px(if short { 8.0 } else { 15.0 }))
        .text_color(palette.text)
        .child(div().id("about-details").mt(px(-above)).min_h_0().overflow_y_scroll().child(details))
        .child(links)
}

const THANKS_FOOTER: f32 = 34.0;

/// One shaped line keeps the spacing and punctuation of each translation.
/// Asterisks mark the listener's part, wherever it falls in the sentence.
fn listener_thanks(text: &str, time: f32) -> gpui::StyledText {
    let Some((before, rest)) = text.split_once('*') else {
        return gpui::StyledText::new(text.to_owned());
    };
    let (word, after) = rest.split_once('*').unwrap_or((rest, ""));
    color_cycle(before, word, after, time * 0.16)
}

/// One pass through the same five colours on the card and the update badge.
pub(super) fn color_cycle(before: &str, word: &str, after: &str, turns: f32) -> gpui::StyledText {
    let stops = [0xffa5cf, 0xffcb78, 0x82e0bc, 0x83d8ff, 0xc3b9ff];
    let highlights = word.char_indices().enumerate().map(|(index, (offset, ch))| {
        let phase = turns.fract() * stops.len() as f32 + index as f32 * 0.75;
        let at = phase as usize % stops.len();
        let color =
            honeyamp_ui::tint::mix(gpui::rgb(stops[at]), gpui::rgb(stops[(at + 1) % stops.len()]), phase.fract());
        let start = before.len() + offset;
        let style = gpui::HighlightStyle {
            color: Some(color.into()),
            font_weight: Some(FontWeight::BOLD),
            ..Default::default()
        };
        (start..start + ch.len_utf8(), style)
    });
    gpui::StyledText::new(format!("{before}{word}{after}")).with_highlights(highlights)
}

/// The Thanks card: `list` is the row chosen by the keys and the scroll of the list,
/// `body` the tallest the list gets. Also gives, for each row the cursor stops at, its
/// place among the children of the list.
fn thanks_card(
    image: Option<Arc<RenderImage>>,
    list: (CardCursor<'_>, &ScrollHandle, &ScrollHandle),
    (width, body): (f32, f32),
    ambience: Ambience,
    palette: &Palette,
    display: &SharedString,
    entity: gpui::Entity<MainWindow>,
) -> (gpui::Div, Vec<usize>) {
    let (cursor, scroll, friends) = list;
    let rows = ThanksRow::all();
    let selected = cursor.selected.and_then(|i| rows.get(i)).copied();
    let strength = |target| rows.iter().position(|row| *row == target).map_or(0.0, |i| cursor.strength(i));
    let hover = palette.white(0.05);
    let pill_hover = Rgba { a: 0.26, ..palette.accent_soft };
    // Opens a row's page and puts the cursor on it.
    let opener = |target: ThanksRow| {
        let entity = entity.clone();
        let at = rows.iter().position(|row| *row == target);
        move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut App| {
            entity.update(cx, |this, cx| {
                if !this.about || !this.about_state.accepts_links(Page::Thanks, Clock::global(cx).now()) {
                    return;
                }
                this.about_state.thanks_focus = at.map(ThanksFocus::Link);
                this.about_state.glide = None;
                this.about_state.pending_follow = false;
                if let Some(url) = target.url() {
                    cx.open_url(&url);
                }
                cx.notify();
            });
        }
    };
    let heading = |text: &'static str| {
        div()
            .pt(px(16.0))
            .pb(px(8.0))
            .px(px(8.0))
            .text_size(px(10.5))
            .line_height(px(14.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(palette.accent_soft)
            .child(text.to_uppercase())
    };
    let mut children: Vec<gpui::AnyElement> = Vec::new();
    let mut row_children = vec![0; rows.len()];
    let mut place = |row: ThanksRow, children: &Vec<gpui::AnyElement>| {
        if let Some(at) = rows.iter().position(|known| *known == row) {
            row_children[at] = children.len();
        }
    };

    if !FRIENDS.is_empty() {
        children.push(heading(tr("card-friends")).into_any_element());
        // The pills wrap; the cursor finds the row of pills they are in.
        let mut pills = div().id("thanks-friends").track_scroll(friends).flex().flex_wrap().gap(px(6.0)).px(px(8.0));
        for (index, friend) in FRIENDS.iter().enumerate() {
            let target = ThanksRow::Friend(index);
            let linked = friend.url.is_some();
            if linked {
                place(target, &children);
            }
            let fill = Rgba { a: 0.16 + 0.14 * strength(target), ..palette.accent_soft };
            let pill = div()
                .id(("friend", index))
                .relative()
                .border_1()
                .border_color(palette.white(0.))
                .when(selected == Some(target), |pill| pill.child(cursor.outline.marker()))
                .h(px(26.0))
                .px(px(11.0))
                .flex()
                .items_center()
                .rounded_full()
                .bg(fill)
                .text_size(px(12.5))
                .line_height(px(16.0))
                .text_color(palette.text)
                .when(linked, |pill| pill.cursor_pointer().on_click(opener(target)))
                .child(SharedString::from(friend.name.clone()));
            pills = if linked {
                pills.child(HoverTint::new(pill, fill, Rgba { a: fill.a.max(pill_hover.a), ..pill_hover }))
            } else {
                pills.child(pill)
            };
        }
        children.push(pills.into_any_element());
    }

    let row_frame = |id: (&'static str, usize), target: ThanksRow| {
        div()
            .id(id)
            .relative()
            .min_h(px(32.0))
            .py(px(6.0))
            .px(px(8.0))
            .flex()
            .items_center()
            .gap(px(8.0))
            .rounded(px(8.0))
            .border_1()
            .border_color(palette.white(0.))
            .cursor_pointer()
            .on_click(opener(target))
            .when(selected == Some(target), |row| row.child(cursor.outline.marker()))
    };

    let link_row = |row: gpui::Stateful<gpui::Div>, target| {
        let rest = palette.white(0.06 * strength(target));
        HoverTint::new(row, rest, Rgba { a: rest.a.max(hover.a), ..hover }).into_any_element()
    };
    children.push(heading(tr("card-inspired")).into_any_element());
    for (index, (name, what, _)) in INSPIRED.iter().enumerate() {
        let target = ThanksRow::Inspired(index);
        place(target, &children);
        children.push(link_row(
            row_frame(("inspired", index), target)
                .child(div().flex_none().text_size(px(13.0)).text_color(palette.text).child(*name))
                .child(div().flex_none().text_size(px(12.0)).text_color(palette.accent_soft).child("↗"))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_right()
                        .text_size(px(11.5))
                        .line_height(px(16.0))
                        .text_color(palette.text_3)
                        .child(tr(what)),
                ),
            target,
        ));
    }

    children.push(heading(tr("card-built")).into_any_element());
    for (index, library) in BUILT_WITH.iter().enumerate() {
        let target = ThanksRow::Library(index);
        place(target, &children);
        children.push(link_row(
            row_frame(("library", index), target)
                .child(div().flex_1().min_w_0().truncate().text_size(px(12.5)).text_color(palette.text_3).child(
                    highlighted(
                        format!("{} — {}", library.name, tr(library.role)),
                        std::slice::from_ref(&(0..library.name.len())),
                        palette.text,
                    ),
                ))
                .child(
                    div()
                        .flex_none()
                        .text_size(px(11.0))
                        .font_features(tabular())
                        .text_color(palette.text_4)
                        .child(honeyamp_i18n::lookup(library.license).unwrap_or(library.license)),
                ),
            target,
        ));
    }
    let more = more_crates();
    if more > 0 {
        children.push(
            div()
                .pt(px(12.0))
                .pb(px(8.0))
                .text_center()
                .text_size(px(11.5))
                .text_color(palette.text_4)
                .child(SharedString::from(honeyamp_i18n::format("card-dependencies", &[("count", more.into())])))
                .into_any_element(),
        );
    }

    // Both clipped edges fade. A wheel gesture takes over from the
    // keyboard glide immediately, even before its spring has settled.
    let scrolling = entity.clone();
    let above = (-f32::from(scroll.offset().y) / 20.0).clamp(0.0, 1.0);
    let left = f32::from(scroll.max_offset().y) + f32::from(scroll.offset().y);
    let fade = (left / 24.0).clamp(0.0, 1.0);
    let radius = if matches!(selected, Some(ThanksRow::Friend(_))) { 13. } else { 8. };
    let list = div()
        .relative()
        .overflow_hidden()
        .mt(px(10.0))
        .child(
            div()
                .id("thanks-list")
                .max_h(px(body))
                .overflow_y_scroll()
                .track_scroll(scroll)
                .on_scroll(move |_, _, cx| {
                    scrolling.update(cx, |this, _| {
                        this.about_state.glide = None;
                        this.about_state.pending_follow = false;
                    });
                })
                .pb(px(6.0))
                .children(children),
        )
        .child(div().absolute().left_0().right_0().top_0().h(px(20.0)).opacity(above).bg(linear_gradient(
            180.0,
            linear_color_stop(ground(palette), 0.0),
            linear_color_stop(Rgba { a: 0.0, ..ground(palette) }, 1.0),
        )))
        .child(div().absolute().left_0().right_0().bottom_0().h(px(28.0)).opacity(fade).bg(linear_gradient(
            180.0,
            linear_color_stop(Rgba { a: 0.0, ..ground(palette) }, 0.0),
            linear_color_stop(ground(palette), 1.0),
        )));

    // The list fades in 45 px below the icon's centre. Keep the shadow within
    // that gap even at a peak, or the top of the list cuts a line across it.
    let glow = ambience.glow();
    let small_icon = div()
        .relative()
        .size(px(SMALL_ICON))
        .flex_none()
        .rounded_full()
        .shadow(theme::glow(icon_light(glow, 0.7, palette), 7.0, 2.0 + 2.0 * glow))
        .child(app_icon(image, SMALL_ICON, 8.0, ambience.lift()).absolute().top_0().left_0());
    let back_slot = ThanksFocus::Back.slot();
    let back_fill = palette.white(0.045 + 0.06 * cursor.strength(back_slot));
    let back = div()
        .id("thanks-back")
        .relative()
        .when(cursor.selected == Some(back_slot), |d| d.child(cursor.outline.marker()))
        .size(px(30.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(8.))
        .border_1()
        .border_color(palette.white(0.11))
        .cursor_pointer()
        .child(
            icon(Icon::ArrowUp, 16., palette.text)
                .with_transformation(gpui::Transformation::rotate(gpui::radians(-std::f32::consts::FRAC_PI_2))),
        )
        .tooltip(|_, cx| Tooltip::view(tr("platform-back"), cx))
        .on_click(move |_, _, cx| {
            entity.update(cx, |this, cx| {
                if this.about && this.about_state.accepts_links(Page::Thanks, Clock::global(cx).now()) {
                    this.about_state.turn_to(Page::About, cx);
                    cx.notify();
                }
            });
        });
    let narrow = width < 330.;
    let header = div()
        .flex()
        .items_center()
        .gap(px(if narrow { 6. } else { 12. }))
        .px(px(8.0))
        .child(HoverTint::new(back, back_fill, palette.white(0.105)))
        .when(!narrow, |header| header.child(small_icon))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .child(
                    div()
                        .font_family(display.clone())
                        .font_weight(FontWeight::BOLD)
                        .text_size(px(if narrow { 15. } else { 17. }))
                        .line_height(px(22.0))
                        .child(tr("card-thanks")),
                )
                .child(
                    div()
                        .text_size(px(12.0))
                        .line_height(px(16.0))
                        .text_color(palette.text_3)
                        .child(tr("card-credits")),
                ),
        );
    let card = div()
        .relative()
        .flex()
        .flex_col()
        .px(px(14.0))
        .pt(px(18.0))
        .pb(px(10.0))
        .text_color(palette.text)
        .child(header)
        .child(div().mt(px(14.0)).mx(px(8.0)).h(px(1.0)).bg(palette.white(0.08)))
        .child(list)
        .children(cursor.overlay(radius, palette))
        .child(
            div()
                .h(px(THANKS_FOOTER))
                .mx(px(8.0))
                .border_t_1()
                .border_color(palette.white(0.08))
                .pt(px(10.0))
                .text_center()
                .text_size(px(13.0))
                .line_height(px(18.0))
                .text_color(palette.text_2)
                .child(listener_thanks(tr("card-thank-you"), ambience.t)),
        );
    (card, row_children)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_quick_reply_reverses_the_check_label_and_opens_only_the_result() {
        let clock = Clock::new();
        let mut update = UpdateMotion::new(false, None, None);
        assert!(update.update(true, None, None, &clock, Time(0.0)));
        assert!(update.feedback.height.is_none());
        let reply = Time(0.05);
        let busy = update.checking.value(reply);
        assert!(busy > 0.0 && busy < 0.5);
        assert!(update.update(false, None, Some("current"), &clock, reply));
        assert_eq!(update.checking.value(reply), busy);
        assert_eq!(update.feedback.height.unwrap().value(reply), 0.0);
        update.feedback.measured.set(22.0);
        assert!(update.update(false, None, Some("current"), &clock, Time(0.06)));
        let interrupted = Time(0.12);
        let height = update.feedback.height.unwrap().value(interrupted);
        assert!(height > 0.0 && height < 22.0);
        assert_eq!(update.feedback.opacity.value(interrupted), 0.0);
        assert!(update.update(false, None, Some("offline"), &clock, interrupted));
        assert_eq!(update.feedback.height.unwrap().value(interrupted), height);
        update.feedback.measured.set(38.0);
        assert!(update.update(false, None, Some("offline"), &clock, Time(0.13)));
        assert_eq!(update.feedback.height.unwrap().target(), 38.0);
        assert!(!update.update(false, None, Some("offline"), &clock, Time(0.5)));
        assert!(update.feedback.visible(Time(0.5)));
        assert!(update.feedback.height.is_none());
    }

    #[test]
    fn retry_holds_the_space_until_a_result_and_never_activates_an_outgoing_link() {
        let clock = Clock::new();
        let mut row = UpdateRow::new(Some("previous"));
        row.measured.set(38.0);
        assert!(row.update(None, true, &clock, Time(0.0)));
        let retry = Time(0.06);
        let alpha = row.opacity.value(retry);
        assert!(alpha > 0.0 && alpha < 1.0);
        assert!(!row.visible(retry));
        assert!(row.update(Some("previous"), false, &clock, retry));
        assert_eq!(row.opacity.value(retry), alpha);
        assert!(row.update(None, true, &clock, Time(0.3)));
        assert!(!row.update(None, true, &clock, Time(0.5)));
        assert_eq!(row.label, None);
        assert_eq!(row.height.unwrap().value(Time(0.5)), 38.0);
        assert!(row.update(None, false, &clock, Time(0.6)));
        let height = row.height.unwrap().value(Time(0.7));
        assert!(height > 0.0 && height < 38.0);
        assert!(!row.update(None, true, &clock, Time(0.7)));
        assert_eq!(row.height.unwrap().value(Time(0.9)), height);
        assert!(row.update(None, false, &clock, Time(1.0)));
        assert!(!row.update(None, false, &clock, Time(1.3)));
        assert!(row.height.is_none());
    }

    #[test]
    fn reduced_motion_keeps_the_update_fade_without_resizing() {
        let mut clock = Clock::new();
        clock.set_reduce_motion(true);
        let mut row = UpdateRow::new(None);
        assert!(row.update(Some("release"), false, &clock, Time(0.0)));
        assert!(row.height.is_none());
        assert!(!row.visible(Time(0.0)));
        assert!(row.opacity.value(Time(0.1)) > 0.0);
        assert!(!row.update(Some("release"), false, &clock, Time(0.3)));
        assert!(row.visible(Time(0.3)));
        assert!(row.update(None, false, &clock, Time(0.4)));
        assert!(!row.visible(Time(0.4)));
        assert!(!row.update(None, false, &clock, Time(0.6)));
        assert!(row.height.is_none());
    }

    #[test]
    fn about_checks_first_and_still_reaches_thanks_in_one_reverse_step() {
        use AboutLink::*;
        for has_release in [false, true] {
            assert_eq!(AboutLink::step(None, true, has_release), Check);
            assert_eq!(AboutLink::step(None, false, has_release), Thanks);
            let mut selected = Some(Check);
            let mut order = vec![GitHub, License, Thanks, Check];
            if has_release {
                order.insert(0, Release);
            }
            for next in order {
                assert_eq!(AboutLink::step(selected, true, has_release), next);
                assert_eq!(Some(AboutLink::step(Some(next), false, has_release)), selected);
                selected = Some(next);
            }
        }
    }

    #[test]
    fn signature_keeps_the_frame_rate_and_loops_without_an_extra_frame() {
        let frames = Signature::decode().unwrap();
        assert_eq!(frames.0.len(), 15);
        for (index, frame) in frames.0.iter().enumerate() {
            for delta in [0.0, 0.099] {
                assert!(Arc::ptr_eq(frame, &frames.frame(index as f32 * 0.1 + delta).unwrap()));
            }
        }
        assert!(Arc::ptr_eq(&frames.0[0], &frames.frame(1.5).unwrap()));
    }

    #[test]
    fn reversing_a_page_turn_keeps_the_visible_card_and_disables_outgoing_links() {
        let mut clock = Clock::new();
        for reduced in [false, true] {
            clock.set_reduce_motion(reduced);
            let mut state = AboutState::default();
            state.turn_at(Page::Thanks, &clock, Time(0.0));
            let early = Time(0.08);
            let about = state.visible_page(early);
            assert_eq!(about.0, Page::About);
            assert!(about.1 > 0.0 && about.1 < 1.0);
            assert!(!state.accepts_links(Page::About, early));
            state.turn_at(Page::About, &clock, early);
            assert_eq!(state.link, Some(AboutLink::Thanks));
            assert_eq!(state.visible_page(early), about);
            assert!(state.accepts_links(Page::About, early));
            assert_eq!(state.visible_page(Time(0.17)), (Page::About, 1.0));

            state.turn_at(Page::Thanks, &clock, Time(1.0));
            let late = Time(1.25);
            let thanks = state.visible_page(late);
            assert_eq!(thanks.0, Page::Thanks);
            assert!(thanks.1 > 0.0 && thanks.1 < 1.0);
            state.thanks_focus = Some(ThanksFocus::Link(3));
            state.turn_at(Page::About, &clock, late);
            assert_eq!(state.visible_page(late), thanks);
            assert!(!state.accepts_links(Page::Thanks, late));
            assert!(!state.accepts_links(Page::About, late));
            state.turn_at(Page::Thanks, &clock, Time(1.27));
            assert_eq!(state.thanks_focus, Some(ThanksFocus::Link(3)));
            assert_eq!(state.visible_page(Time(1.4)), (Page::Thanks, 1.0));
        }
    }

    #[test]
    fn page_turns_can_reverse_at_any_frame() {
        let clock = Clock::new();
        for ms in 0..=340 {
            let at = Time(ms as f64 / 1000.0);
            let mut state = AboutState::default();
            state.turn_at(Page::Thanks, &clock, Time(0.0));
            let amount = state.frame_amount(at, false);
            let page = state.visible_page(at);
            assert!(matches!(state.frame_amount(at, true), 0.0 | 1.0));
            assert!(!state.accepts_links(Page::About, at));
            state.turn_at(Page::About, &clock, at);
            assert_eq!(state.visible_page(at), page);
            assert_eq!(state.frame_amount(at, false), amount);
            assert!(!state.accepts_links(Page::Thanks, at));
            assert_eq!(state.frame_amount(Time(0.8), false), 0.0);
        }
    }

    #[test]
    fn only_a_visible_link_can_open() {
        assert!(row_visible(0.0, 32.0, 100.0));
        assert!(row_visible(68.0, 100.0, 100.0));
        assert!(!row_visible(-8.0, 24.0, 100.0));
        assert!(!row_visible(69.0, 101.0, 100.0));
        assert!(!row_visible(0.0, 0.0, 0.0));
        assert!(row_visible(0.0, 92.0, 68.0));
        assert!(!row_visible(-9.0, 83.0, 68.0));
        assert!(!row_visible(9.0, 101.0, 68.0));
    }

    #[test]
    fn the_glow_yields_to_the_music_at_a_peak() {
        let still = Ambience { t: 0.0, beat: 0.0 };
        assert!(still.glow() < 0.4, "a low resting glow: {}", still.glow());
        let breath = Ambience { t: BREATH / 2.0, ..still };
        assert!(breath.glow() < 0.4);
        assert_eq!(Ambience { beat: 1.0, ..still }.glow(), 1.0);
        assert_eq!(Ambience { beat: 1.0, ..breath }.glow(), 1.0);
    }

    #[test]
    fn the_friends_file_lists_names_with_optional_pages() {
        let friends = read_friends(
            "# a comment\n[[friends]]\nname = \"one\"\nurl = \"https://example.org/one\"\n\n[[friends]]\nname = \"two\"\n",
        );
        assert_eq!(friends.len(), 2);
        assert_eq!(friends[0].url.as_deref(), Some("https://example.org/one"));
        assert_eq!(friends[1].url, None);
        // Empty (the section is hidden), or broken: no friends, no failure.
        assert!(read_friends("# nobody yet\n").is_empty());
        assert!(read_friends("[[friends]]\nname = 3\n").is_empty());
        // The file in the repository reads.
        let shipped = read_friends(include_str!("../../assets/thanks.toml"));
        assert!(shipped.iter().all(|friend| !friend.name.is_empty()));
    }

    #[test]
    fn back_is_one_step_above_the_first_link_and_never_scrolls_with_it() {
        use ThanksFocus::{Back, Link};

        let last = Link(ThanksRow::all().len() - 1);
        assert_eq!(ThanksFocus::step(None, true), Link(0));
        assert_eq!(ThanksFocus::step(None, false), Back);
        assert_eq!(ThanksFocus::step(Some(Link(0)), false), Back);
        assert_eq!(ThanksFocus::step(Some(Back), false), Back);
        assert_eq!(ThanksFocus::step(Some(Back), true), Link(0));
        assert_eq!(ThanksFocus::step(Some(last), true), last);
        assert_ne!(Back.slot(), last.slot());

        let mut state = AboutState { page: Page::Thanks, thanks_focus: Some(Back), ..Default::default() };
        assert!(state.selected_row_visible());
        assert_eq!(state.row_range(), None);
        state.turn_at(Page::About, &Clock::new(), Time(1.));
        assert_eq!(state.link, Some(AboutLink::Thanks));
    }

    #[test]
    fn the_cursor_stops_at_every_link_and_the_rest_is_counted() {
        let rows = ThanksRow::all();
        assert!(rows.iter().all(|row| row.url().is_some()), "every row opens a page");
        assert_eq!(rows.iter().filter(|row| matches!(row, ThanksRow::Library(_))).count(), BUILT_WITH.len());
        // The crates the card names are not counted again.
        for name in ["gpui", "gpui-macros", "gpui_platform", "gpui_renderer_wgpu"] {
            assert!((BUILT_WITH[0].includes)(name));
        }
        assert!(
            (BUILT_WITH[1].includes)("symphonia-codec-vorbis")
                && !(BUILT_WITH[1].includes)("symphonia-adapter-libopus")
        );
        let total = LOCKED_CRATES.lines().filter(|name| !name.is_empty()).count();
        assert!(more_crates() < total);
        assert!(more_crates() > 100, "the lock file lists hundreds of crates");
    }
}
