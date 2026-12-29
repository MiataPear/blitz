//! Icons exported from Figma, parsed once from their SVG source and drawn as native paths.
//!
//! Figma's exports only use absolute `M L H V C Z` commands, so the parser supports exactly that.

use std::cell::OnceCell;

use femtovg::{Canvas, Color, LineCap, LineJoin, Paint, Path, Renderer};

use crate::geometry::Rect;

macro_rules! icons {
    ($($name:ident => $file:literal),+ $(,)?) => {
        /// Every icon in the Blitz component library.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum Icon { $($name),+ }

        impl Icon {
            /// All icons, in declaration order.
            pub const ALL: &[Self] = &[$(Self::$name),+];

            const fn source(self) -> &'static str {
                match self {
                    $(Self::$name => include_str!(concat!("../assets/icons/", $file, ".svg"))),+
                }
            }
        }
    };
}

icons! {
    Back => "back",
    Forward => "forward",
    Reload => "reload",
    Star => "star",
    Download => "down",
    Shield => "shield-check",
    SparkleMain => "sparkle-main",
    SparkleSecondary => "sparkle-secondary",
    Search => "magnifying-glass",
    Tune => "tune",
    Folder => "folder",
    Web => "web-16",
    GitHub => "github-16",
    GitHubLarge => "github-28",
    Figma => "figma-16",
    FigmaLarge => "figma-28",
    Canvas => "canvas-16",
    CanvasLarge => "canvas-28",
    Mail => "mail-16",
    MailLarge => "mail-28",
    Notes => "notes-16",
    NotesLarge => "notes-28",
    Type => "type-16",
}

#[derive(Debug)]
struct Shape {
    path: Path,
    fill: Option<Color>,
    stroke: Option<(Color, f32)>,
    round: bool,
}

#[derive(Debug)]
struct Drawing {
    width: f32,
    height: f32,
    shapes: Vec<Shape>,
}

/// Lazily parsed icon paths.
#[derive(Debug)]
pub struct IconSet {
    drawings: Vec<OnceCell<Drawing>>,
}

impl Default for IconSet {
    fn default() -> Self {
        Self {
            drawings: Icon::ALL.iter().map(|_| OnceCell::new()).collect(),
        }
    }
}

impl IconSet {
    fn drawing(&self, icon: Icon) -> &Drawing {
        self.drawings[icon as usize].get_or_init(|| parse(icon.source()))
    }

    /// Draw `icon` stretched to `rect`. `tint` replaces every colour in the icon.
    pub fn draw<R: Renderer>(
        &self,
        canvas: &mut Canvas<R>,
        icon: Icon,
        rect: Rect,
        tint: Option<Color>,
    ) {
        let drawing = self.drawing(icon);
        canvas.save();
        canvas.translate(rect.x, rect.y);
        canvas.scale(rect.w / drawing.width, rect.h / drawing.height);
        for shape in &drawing.shapes {
            if let Some(color) = shape.fill {
                canvas.fill_path(&shape.path, &Paint::color(tint.unwrap_or(color)));
            }
            if let Some((color, width)) = shape.stroke {
                let mut paint = Paint::color(tint.unwrap_or(color)).with_line_width(width);
                if shape.round {
                    paint.set_line_cap(LineCap::Round);
                    paint.set_line_join(LineJoin::Round);
                }
                canvas.stroke_path(&shape.path, &paint);
            }
        }
        canvas.restore();
    }
}

fn attribute<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let start = tag.find(&format!(" {name}=\""))? + name.len() + 3;
    let len = tag[start..].find('"')?;
    Some(&tag[start..start + len])
}

fn number(tag: &str, name: &str) -> Option<f32> {
    attribute(tag, name)?.parse().ok()
}

fn color(value: &str) -> Option<Color> {
    match value {
        "none" => None,
        "white" => Some(Color::white()),
        "black" => Some(Color::black()),
        hex => Some(muted(Color::hex(hex))),
    }
}

/// Site marks lose their colour to fit the monochrome interface. Dark brand colours are lifted so
/// they still show on dark surfaces; neutral greys stay as exported.
fn muted(color: Color) -> Color {
    const DARKEST: f32 = 115.0 / 255.0;
    let high = color.r.max(color.g).max(color.b);
    let low = color.r.min(color.g).min(color.b);
    if high - low < 0.06 {
        return color;
    }
    let luma = 0.2126 * color.r + 0.7152 * color.g + 0.0722 * color.b;
    let grey = luma.max(DARKEST);
    Color::rgbaf(grey, grey, grey, color.a)
}

fn parse(svg: &str) -> Drawing {
    let mut drawing = Drawing {
        width: number(svg, "width").unwrap_or(1.0),
        height: number(svg, "height").unwrap_or(1.0),
        shapes: Vec::new(),
    };
    for tag in svg.split("<path").skip(1) {
        let tag = &tag[..tag.find("/>").unwrap_or(tag.len())];
        let Some(data) = attribute(tag, "d") else {
            continue;
        };
        let (path, has_area) = parse_path(data);
        let stroke = attribute(tag, "stroke").and_then(color);
        drawing.shapes.push(Shape {
            path,
            // Figma emits zero-area fills under some stroked lines; painting them adds a dark halo.
            fill: attribute(tag, "fill").and_then(color).filter(|_| has_area),
            stroke: stroke.map(|c| (c, number(tag, "stroke-width").unwrap_or(1.0))),
            round: attribute(tag, "stroke-linecap") == Some("round"),
        });
    }
    drawing
}

/// Parse absolute SVG path data, also reporting whether any subpath can enclose an area.
fn parse_path(data: &str) -> (Path, bool) {
    let mut path = Path::new();
    let mut has_area = false;
    let mut segments = 0;
    let (mut x, mut y) = (0.0, 0.0);
    let mut rest = data;
    while let Some(command) = rest.chars().next() {
        rest = &rest[command.len_utf8()..];
        let end = rest
            .find(|c: char| c.is_ascii_alphabetic() && c != 'e')
            .unwrap_or(rest.len());
        let args: Vec<f32> = rest[..end]
            .split([' ', ','])
            .filter_map(|n| n.parse().ok())
            .collect();
        rest = &rest[end..];
        match (command, args.as_slice()) {
            ('M', &[nx, ny]) => {
                (x, y) = (nx, ny);
                segments = 0;
                path.move_to(x, y);
            }
            ('L', points) => {
                for pair in points.chunks_exact(2) {
                    (x, y) = (pair[0], pair[1]);
                    path.line_to(x, y);
                    segments += 1;
                }
            }
            ('H', xs) => {
                for nx in xs {
                    x = *nx;
                    path.line_to(x, y);
                    segments += 1;
                }
            }
            ('V', ys) => {
                for ny in ys {
                    y = *ny;
                    path.line_to(x, y);
                    segments += 1;
                }
            }
            ('C', points) => {
                for c in points.chunks_exact(6) {
                    path.bezier_to(c[0], c[1], c[2], c[3], c[4], c[5]);
                    (x, y) = (c[4], c[5]);
                    has_area = true;
                }
            }
            ('Z', _) => path.close(),
            _ => debug_assert!(
                command.is_whitespace(),
                "unsupported path command {command}"
            ),
        }
        has_area |= segments >= 2;
    }
    (path, has_area)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_icon_parses_to_visible_shapes() {
        let set = IconSet::default();
        for &icon in Icon::ALL {
            let drawing = set.drawing(icon);
            assert!(drawing.width > 1.0 && drawing.height > 1.0, "{icon:?} size");
            assert!(
                drawing
                    .shapes
                    .iter()
                    .any(|s| !s.path.is_empty() && (s.fill.is_some() || s.stroke.is_some())),
                "{icon:?} draws nothing"
            );
        }
    }

    #[test]
    fn icons_have_no_colour() {
        let set = IconSet::default();
        for &icon in Icon::ALL {
            for shape in &set.drawing(icon).shapes {
                for c in shape.fill.iter().chain(shape.stroke.iter().map(|(c, _)| c)) {
                    let spread = c.r.max(c.g).max(c.b) - c.r.min(c.g).min(c.b);
                    assert!(spread < 0.06, "{icon:?} is coloured");
                }
            }
        }
    }

    #[test]
    fn zero_area_fills_are_dropped() {
        assert!(!parse_path("M3 8H12ZM3 10H12Z").1);
        assert!(parse_path("M0 0H4V4H0Z").1);
    }
}
