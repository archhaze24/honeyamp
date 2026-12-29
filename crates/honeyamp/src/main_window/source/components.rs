//! A component styles an existing section. Selection and actions still address page items.
use super::{
    Clock, GridMetrics, Kind, Location, Motion, Page, Request, SECTION_HEADER, Tween, artwork, page, section_metrics,
    station,
};
use gpui::{Bounds, Pixels, Rgba};
use honeyamp_ui::tint::{BACKDROP_MAX_LUMINANCE, CoverColors, Palette, Rgb, contrast, grey_of_luminance};
use page::{Component, Size, Style};

impl Location {
    pub(super) fn component(&self, section: usize) -> Option<&Component> {
        let components = self.page.components.as_ref()?;
        // The player inserts history just after the station. A continuation
        // can also add sections beyond the original composition.
        let index = match (self.native.recent_count, section) {
            (0, _) | (_, 0) => section,
            (_, 1) => return None,
            _ => section - 1,
        };
        components.section(index)
    }

    pub(super) fn row_size(&self, item: usize) -> Size {
        if self.page.components.is_none() {
            return Size::Regular;
        }
        let section = self.page.sections.partition_point(|s| s.start <= item).saturating_sub(1);
        self.component(section).map_or(Size::Regular, |c| c.style().size)
    }

    // Keep a heading and a notice together above the first section, even
    // when it is a grid. Neither takes an item index or a section shortcut.
    pub(super) fn scrolling_intro(&self) -> bool {
        !self.page.sections.is_empty()
            && self.page.components.as_ref().is_some_and(|c| self.page.heading.is_some() || c.notice().is_some())
    }

    pub(super) fn section_bounds(&self, section: usize) -> Option<Bounds<Pixels>> {
        self.native.scroll.bounds_for_item(section + usize::from(self.scrolling_intro()))
    }

    pub(super) fn single_station(&self, start: usize, end: usize) -> bool {
        end == start + 1 && self.page.items[start].kind == Kind::Station
    }

    // Grids load their own covers. On pages made entirely of rows the
    // thumbnail window must include the same items that the list paints.
    pub(super) fn component_rows(&self, offset: f32, height: f32) -> Option<std::ops::Range<usize>> {
        self.page.components.as_ref()?;
        let scroll = &self.native.scroll;
        let top = f32::from(self.section_bounds(0)?.top() - scroll.bounds().top());
        let offset = offset.clamp(0., f32::from(scroll.max_offset().y).max(0.));
        Some(self.rows_in_view(top, offset, height))
    }

    fn rows_in_view(&self, mut y: f32, offset: f32, height: f32) -> std::ops::Range<usize> {
        let count = self.page.items.len();
        let mut first = 0_usize;
        for (index, section) in self.page.sections.iter().enumerate() {
            let end = self.page.sections.get(index + 1).map_or(count, |s| s.start);
            if !self.single_station(section.start, end) {
                y += SECTION_HEADER;
            }
            for row in section.start..end {
                if y >= offset + height {
                    return first.saturating_sub(2)..(row + 2).min(count);
                }
                y += self.row_height(row);
                if y <= offset {
                    first = row + 1;
                }
            }
        }
        first.saturating_sub(2)..count
    }
}

pub(super) fn accent(style: Style) -> Option<Rgba> {
    let [r, g, b] = style.accent?;
    let color = Rgb::new(r, g, b);
    Some(if contrast(color.opaque(), grey_of_luminance(BACKDROP_MAX_LUMINANCE)) >= 4.5 {
        color.opaque()
    } else {
        Palette::tinted(CoverColors::single(color)).accent_soft
    })
}

pub(super) fn row_height(size: Size) -> f32 {
    match size {
        Size::Compact => 40.,
        Size::Regular => artwork::ROW_HEIGHT,
        Size::Large => 60.,
    }
}

pub(super) fn station_height(size: Size) -> f32 {
    match size {
        Size::Compact => 112.,
        Size::Regular => station::HEIGHT,
        Size::Large => 168.,
    }
}

pub(super) fn scale(size: Size) -> f32 {
    match size {
        Size::Compact => 0.8,
        Size::Regular => 1.,
        Size::Large => 1.2,
    }
}

pub(super) fn grid_metrics(
    mut base: GridMetrics,
    width: f32,
    height: f32,
    size: Size,
    columns: Option<usize>,
) -> GridMetrics {
    let zoom = base.cover / GridMetrics::default().cover;
    base.cover *= scale(size);
    if let Some(columns) = columns {
        // A wider window can fit the preferred count. Reserve enough space
        // for the caption on a narrow one, and keep the listener's zoom.
        base.cover = (base.cover_for(width, columns) * zoom).max(base.cover * 0.75);
    }
    section_metrics(base, width, height)
}

pub(super) fn entrance(page: &Page, request: &Request, clock: &Clock) -> Option<Tween> {
    let fades = page.components.as_ref().map_or_else(
        || !matches!(request, Request::Browse { .. }),
        |c| c.0.iter().any(|c| !matches!(c, Component::Notice { .. }) && c.style().motion == page::Motion::Fade),
    );
    fades.then(|| clock.tween(0.65, 1., Motion::REFLOW))
}

pub(super) fn opacity(style: Option<Style>, reveal: Option<f32>) -> Option<f32> {
    reveal.filter(|_| style.is_some_and(|s| s.motion == page::Motion::Fade))
}

#[cfg(test)]
mod tests {
    use super::super::{Reply, Spring, Time, Vertical, stream_likes};
    use super::*;
    use serde_json::json;

    fn location(request: Request, value: serde_json::Value) -> Location {
        let Reply::Page(page) = request.reply(value).unwrap() else { unreachable!() };
        Location { request, page: *page, cursor: 0, native: Default::default() }
    }

    #[test]
    fn native_history_does_not_take_a_grid_component_or_reorder_the_focus() {
        let mut loc = location(
            Request::Browse { tab: "home".into(), cursor: None },
            json!({
                "recent_title":"Recent",
                "links":[{"id":"new","title":"Recent"}],
                "items":[
                    {"kind":"station","id":"mix","title":"Mix","radio_cursor":"start","play":true},
                    {"kind":"album","id":"a","title":"Album","open":true}
                ],
                "sections":[
                    {"start":0,"title":"Mix","layout":"rows"},
                    {"start":1,"title":"Recent","layout":"grid"}
                ],
                "components":[
                    {"type":"rows","id":"wave","style":{"size":"compact","motion":"none"},
                     "items":[{"kind":"station","id":"mix"}]},
                    {"type":"grid","id":"albums","columns":4,"style":{"size":"large"},
                     "items":[{"kind":"album","id":"a"}]}
                ]
            }),
        );
        assert_eq!(loc.component(1).unwrap().columns(), Some(4));
        let song = serde_json::from_value(json!({"kind":"track","id":"t","title":"Song","play":true})).unwrap();
        loc.native.recent_count = stream_likes::add_recent(&mut loc.page, &vec![song; 6]);
        assert_eq!(loc.component(0).unwrap().id(), "wave");
        assert!(loc.row_height(0) < station::HEIGHT);
        assert_eq!(loc.adjacent_section(Vertical::Down), Some(1));
        loc.cursor = 1;
        assert!(loc.component(loc.scroll_index()).is_none());
        assert_eq!(loc.section_link(1), Some(super::super::history::ALL));
        assert_eq!(loc.row_height(1), artwork::ROW_HEIGHT);
        assert_eq!(loc.adjacent_section(Vertical::Down), Some(6));
        loc.cursor = 6;
        assert_eq!(loc.component(loc.scroll_index()).unwrap().columns(), Some(4));
        assert_eq!(loc.section_link(2), Some("new"));
        assert_eq!(loc.row_size(6), Size::Large);
        assert!(loc.component(3).is_none());
    }

    #[test]
    fn artist_intro_and_row_sizes_match_the_thumbnail_window_and_cursor_pitch() {
        let row = json!({"kind":"track","id":"t","title":"Song","play":true});
        let key = json!({"kind":"track","id":"t"});
        let mut loc = location(
            Request::Detail { id: "artist".into(), cursor: None },
            json!({
                "heading":{"title":"Artist"},
                "subject":{"kind":"artist","id":"artist","title":"Artist"},
                "items":vec![row;20],
                "sections":[
                    {"start":0,"title":"Popular","layout":"rows"},
                    {"start":10,"title":"More","layout":"rows"}
                ],
                "components":[
                    {"type":"heading","id":"profile","style":{"motion":"none"}},
                    {"type":"notice","id":"message","state":"partial","text":"Albums unavailable"},
                    {"type":"rows","id":"popular","items":vec![key.clone();10],"style":{"size":"compact"}},
                    {"type":"rows","id":"more","items":vec![key;10],"style":{"size":"large"}}
                ]
            }),
        );
        assert!(loc.scrolling_intro());
        assert_eq!(loc.adjacent_section(Vertical::Down), Some(10));
        assert_eq!(loc.rows_in_view(160., 160. + SECTION_HEADER, 80.), 0..4);
        let second = 160. + 2. * SECTION_HEADER + 10. * row_height(Size::Compact);
        assert_eq!(loc.rows_in_view(160., second + 3. * row_height(Size::Large), 120.), 11..17);
        let clock = Clock::new();
        loc.cursor = 13;
        let ring = loc.row_spring(&clock, Time(0.), Spring::RING);
        loc.cursor += 1;
        let next = loc.row_spring(&clock, Time(0.), Spring::RING);
        assert_eq!(next.target() - ring.target(), loc.row_height(loc.cursor));
        assert_eq!(loc.adjacent_section(Vertical::Up), Some(0));
    }

    #[test]
    fn column_preference_follows_zoom_and_keeps_captions_visible() {
        let base = GridMetrics::default();
        let cols = |width, size, columns| grid_metrics(base, width, 640., size, columns).columns_for(width);
        assert_eq!(cols(1080., Size::Regular, Some(4)), 4);
        assert!(cols(380., Size::Regular, Some(4)) < 4);
        assert!(cols(780., Size::Compact, None) > cols(780., Size::Large, None));
        assert_eq!(grid_metrics(base, 640., 610., Size::Regular, None), base);
        let zoom = GridMetrics { cover: base.cover * 1.5, ..base };
        assert!(grid_metrics(zoom, 1080., 640., Size::Regular, Some(4)).columns_for(1080.) < 4);
        let short = grid_metrics(base, 540., 222., Size::Large, Some(2));
        let cover = short.cover_for(540., short.columns_for(540.));
        assert!(SECTION_HEADER + short.pad_top + cover + short.caption <= 222.);
    }

    #[test]
    fn accents_remain_readable_and_components_can_skip_the_entrance() {
        let ground = grey_of_luminance(BACKDROP_MAX_LUMINANCE);
        for rgb in [[0; 3], [0, 0, 255], [16, 8, 24], [255; 3]] {
            let ink = accent(Style { accent: Some(rgb), ..Default::default() }).unwrap();
            assert!(contrast(ink, ground) >= 4.5);
        }
        assert!(accent(Style::default()).is_none());
        let style = Style::default();
        assert_eq!(opacity(Some(style), Some(0.65)), Some(0.65));
        assert_eq!(opacity(Some(Style { motion: page::Motion::None, ..style }), Some(0.65)), None);
        assert_eq!(opacity(None, Some(0.65)), None);
        let mut loc = location(
            Request::Browse { tab: "home".into(), cursor: None },
            json!({
                "heading":{"title":"Home"}, "items":[],
                "components":[
                    {"type":"heading","id":"home"},
                    {"type":"notice","id":"msg","state":"empty","text":"No releases"}
                ]
            }),
        );
        assert!(!loc.scrolling_intro());
        let mut clock = Clock::new();
        clock.set_reduce_motion(true);
        assert!(entrance(&loc.page, &loc.request, &clock).unwrap().done(clock.now()));
        loc.page.components = None;
        assert!(entrance(&loc.page, &loc.request, &clock).is_none());
    }
}
