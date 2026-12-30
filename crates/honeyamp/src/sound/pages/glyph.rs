use gpui::{Rgba, Styled, Svg, px, svg};

pub(in crate::sound) enum Glyph {
    Headphones,
    Save,
    Reset,
    Power,
    Sliders,
    Curve,
    Link,
    Moon,
    Sun,
    Delete,
}

impl Glyph {
    pub fn draw(self, color: Rgba) -> Svg {
        macro_rules! path {
            ($path:literal) => {
                concat!(
                    r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="white" "#,
                    r#"stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d=""#,
                    $path,
                    r#""/></svg>"#
                )
                .as_bytes()
            };
        }
        let data = match self {
            Self::Headphones => path!(
                "M3 15v-3a9 9 0 0 1 18 0v3M5 13h2v8H5a2 2 0 0 1-2-2v-4a2 2 0 0 1 2-2Zm14 0h-2v8h2a2 2 0 0 0 2-2v-4a2 2 0 0 0-2-2Z"
            ),
            Self::Save => path!("M5 3h11l5 5v11q0 2-2 2H5q-2 0-2-2V5q0-2 2-2ZM8 3v6h8V3M7 21v-8h10v8"),
            Self::Reset => path!("M4 5v6h6M4 11a8 8 0 1 1 2 7"),
            Self::Power => path!("M12 2v10m-5-7a9 9 0 1 0 10 0"),
            Self::Sliders => path!("M4 3v7m0 4v7m8-18v12m0 4v2m8-18v3m0 4v11M1 12h6m2 5h6m2-9h6"),
            Self::Curve => path!("M2 17c5 0 5-11 10-11s5 11 10 11M10 6a2 2 0 1 0 4 0 2 2 0 1 0-4 0"),
            Self::Link => path!("M9 15l6-6m-5-2 3-3a5 5 0 0 1 7 7l-3 3m-3 3-3 3a5 5 0 1 1-7-7l3-3"),
            Self::Moon => path!("M20 14A9 9 0 0 1 10 4a8.8 8.8 0 1 0 10 10ZM17 3v6m-3-3h6"),
            Self::Sun => path!(
                "M7 12a5 5 0 1 1 10 0 5 5 0 1 1-10 0M12 2v2m0 16v2M2 12h2m16 0h2M5 5l1.5 1.5m11 11L19 19M5 19l1.5-1.5m11-11L19 5"
            ),
            Self::Delete => path!("M3 6h18M9 3h6M6 6l1 15h10l1-15M10 10v7m4-7v7"),
        };
        svg().data(data).size(px(16.)).flex_none().text_color(color)
    }
}
