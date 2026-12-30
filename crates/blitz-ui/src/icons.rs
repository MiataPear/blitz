//! Icons exported from Figma, parsed once from their SVG source and drawn as native paths.
//!
//! Supports `<path>`, `<rect>` (with optional `rx`), and `<circle>` elements while ignoring
//! `<defs>` blocks so clip paths are never rendered.

use std::cell::OnceCell;

use femtovg::{Canvas, Color, LineCap, LineJoin, Paint, Path, Renderer};

use crate::geometry::{Rect, line_reach, path_bounds};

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
    ShieldPaused => "shield-paused",
    SparkleMain => "sparkle-main",
    SparkleSecondary => "sparkle-secondary",
    Search => "magnifying-glass",
    SearchSmall => "search-16",
    Tune => "tune",
    Folder => "folder",
    Document => "document",
    Moon => "moon",
    Loading => "loading",
    Close => "close",
    More => "more",
    Plus => "plus",
    ArrowUp => "arrow-up",
    Stop => "stop",
    Copy => "copy",
    Retry => "retry",
    CheckSmall => "check-16",
    Check => "check",
    SharedBadge => "shared-badge",
    SharedBadgeSelected => "shared-badge-selected",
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
    Attach => "attach",
    Mic => "mic",
    Flag => "flag",
}

#[derive(Debug)]
struct Shape {
    path: Path,
    fill: Option<Color>,
    stroke: Option<(Color, f32)>,
    round: bool,
}

impl Shape {
    const fn join(&self) -> LineJoin {
        if self.round {
            LineJoin::Round
        } else {
            LineJoin::Miter
        }
    }

    /// Everything the shape can cover.
    fn ink(&self) -> Option<Rect> {
        let reach = self
            .stroke
            .map_or(0.0, |(_, width)| line_reach(width, self.join()));
        path_bounds(&self.path).map(|bounds| bounds.inset(-reach))
    }
}

#[derive(Debug)]
struct Drawing {
    width: f32,
    height: f32,
    shapes: Vec<Shape>,
    /// Everything the shapes can cover.
    ink: Rect,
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

    /// Everything `icon` can cover when it is stretched to `rect`.
    pub(crate) fn ink(&self, icon: Icon, rect: Rect) -> Rect {
        let drawing = self.drawing(icon);
        let (sx, sy) = (rect.w / drawing.width, rect.h / drawing.height);
        let ink = drawing.ink;
        rect.child(ink.x * sx, ink.y * sy, ink.w * sx, ink.h * sy)
    }

    /// Draw `icon` stretched to `rect`. `tint` replaces every colour in the icon.
    pub(crate) fn draw<R: Renderer>(
        &self,
        canvas: &mut Canvas<R>,
        icon: Icon,
        rect: Rect,
        tint: Option<Color>,
    ) {
        for shape in self.stretched(canvas, icon, rect) {
            if let Some(color) = shape.fill {
                canvas.fill_path(&shape.path, &Paint::color(tint.unwrap_or(color)));
            }
            if let Some((color, width)) = shape.stroke {
                let mut paint = Paint::color(tint.unwrap_or(color))
                    .with_line_width(width)
                    .with_line_join(shape.join());
                if shape.round {
                    paint.set_line_cap(LineCap::Round);
                }
                canvas.stroke_path(&shape.path, &paint);
            }
        }
    }

    /// Fill the outline of `icon` with one colour.
    pub(crate) fn draw_solid<R: Renderer>(
        &self,
        canvas: &mut Canvas<R>,
        icon: Icon,
        rect: Rect,
        color: Color,
    ) {
        for shape in self.stretched(canvas, icon, rect) {
            canvas.fill_path(&shape.path, &Paint::color(color));
        }
    }

    /// The shapes of `icon`, after moving `canvas` so that they fill `rect`.
    fn stretched<R: Renderer>(&self, canvas: &mut Canvas<R>, icon: Icon, rect: Rect) -> &[Shape] {
        let drawing = self.drawing(icon);
        canvas.translate(rect.x, rect.y);
        canvas.scale(rect.w / drawing.width, rect.h / drawing.height);
        &drawing.shapes
    }
}

fn strip_defs(svg: &str) -> String {
    let mut out = String::with_capacity(svg.len());
    let mut rest = svg;
    while let Some(start) = rest.find("<defs") {
        out.push_str(&rest[..start]);
        if let Some(end) = rest[start..].find("</defs>") {
            rest = &rest[start + end + "</defs>".len()..];
        } else {
            return out;
        }
    }
    out.push_str(rest);
    out
}

fn attribute<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let start = tag.find(&format!(" {name}=\""))? + name.len() + 3;
    let len = tag[start..].find('"')?;
    Some(&tag[start..start + len])
}

fn number(tag: &str, name: &str) -> Option<f32> {
    attribute(tag, name)?.parse().ok()
}

fn color(value: &str, opacity: f32) -> Option<Color> {
    let raw = value.trim();
    let resolved = if let Some(inner) = raw.strip_prefix("var(").and_then(|s| s.strip_suffix(')')) {
        inner.rsplit(',').next()?.trim()
    } else {
        raw
    };
    let mut c = match resolved {
        "none" => return None,
        "white" => Color::white(),
        "black" => Color::black(),
        hex if hex.starts_with('#') => Color::hex(hex),
        _ => return None,
    };
    c.a *= opacity;
    Some(c)
}

fn root_dimensions(svg: &str) -> (f32, f32) {
    let root = svg.find('>').map_or(svg, |end| &svg[..end]);
    let w = number(root, "width");
    let h = number(root, "height");
    if let (Some(w), Some(h)) = (w, h)
        && w > 0.0
        && h > 0.0
    {
        return (w, h);
    }
    if let Some(vb) = attribute(root, "viewBox") {
        let vals: Vec<f32> = vb
            .split([' ', ','])
            .filter_map(|s| s.parse().ok())
            .collect();
        if vals.len() == 4 && vals[2] > 0.0 && vals[3] > 0.0 {
            return (vals[2], vals[3]);
        }
    }
    (16.0, 16.0)
}

fn parse(svg: &str) -> Drawing {
    let clean = strip_defs(svg);
    let (width, height) = root_dimensions(&clean);
    let mut drawing = Drawing {
        width,
        height,
        shapes: Vec::new(),
        ink: Rect::default(),
    };

    let mut rest = clean.as_str();
    while let Some(lt) = rest.find('<') {
        rest = &rest[lt + 1..];
        let Some(end) = rest.find("/>") else {
            continue;
        };
        let Some(gt) = rest.find('>') else {
            break;
        };
        if gt < end {
            // Opening/closing tag rather than self-closing element.
            rest = &rest[gt + 1..];
            continue;
        }
        let tag = &rest[..end];
        rest = &rest[end + 2..];

        let fill_opacity = number(tag, "fill-opacity").unwrap_or(1.0);
        let stroke_opacity = number(tag, "stroke-opacity").unwrap_or(1.0);
        let stroke = attribute(tag, "stroke").and_then(|v| color(v, stroke_opacity));
        let stroke_width = number(tag, "stroke-width").unwrap_or(1.0);
        let round = attribute(tag, "stroke-linecap") == Some("round");

        if tag.starts_with("path ") {
            let Some(data) = attribute(tag, "d") else {
                continue;
            };
            let (path, has_area) = parse_path(data);
            drawing.shapes.push(Shape {
                path,
                // Figma emits zero-area fills under some stroked lines; painting them adds a dark halo.
                fill: attribute(tag, "fill")
                    .and_then(|v| color(v, fill_opacity))
                    .filter(|_| has_area),
                stroke: stroke.map(|c| (c, stroke_width)),
                round,
            });
        } else if tag.starts_with("rect ") {
            let x = number(tag, "x").unwrap_or(0.0);
            let y = number(tag, "y").unwrap_or(0.0);
            let w = number(tag, "width").unwrap_or(0.0);
            let h = number(tag, "height").unwrap_or(0.0);
            if w <= 0.0 || h <= 0.0 {
                continue;
            }
            let rx = number(tag, "rx")
                .or_else(|| number(tag, "ry"))
                .unwrap_or(0.0);
            let mut path = Path::new();
            if rx > 0.0 {
                path.rounded_rect(x, y, w, h, rx);
            } else {
                path.rect(x, y, w, h);
            }
            drawing.shapes.push(Shape {
                path,
                fill: attribute(tag, "fill").and_then(|v| color(v, fill_opacity)),
                stroke: stroke.map(|c| (c, stroke_width)),
                round,
            });
        } else if tag.starts_with("circle ") {
            let cx = number(tag, "cx").unwrap_or(0.0);
            let cy = number(tag, "cy").unwrap_or(0.0);
            let r = number(tag, "r").unwrap_or(0.0);
            if r <= 0.0 {
                continue;
            }
            let mut path = Path::new();
            path.circle(cx, cy, r);
            drawing.shapes.push(Shape {
                path,
                fill: attribute(tag, "fill").and_then(|v| color(v, fill_opacity)),
                stroke: stroke.map(|c| (c, stroke_width)),
                round,
            });
        }
    }
    let ink = drawing.shapes.iter().filter_map(Shape::ink);
    drawing.ink = ink.reduce(|all, ink| all.union(ink)).unwrap_or_default();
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
    fn zero_area_fills_are_dropped() {
        assert!(!parse_path("M3 8H12ZM3 10H12Z").1);
        assert!(parse_path("M0 0H4V4H0Z").1);
    }

    #[test]
    fn defs_clip_rects_are_stripped_and_rounded_rects_are_kept() {
        let svg = r##"<svg width="14" height="14" viewBox="0 0 14 14"><g><rect width="14" height="14" rx="7" fill="#16171B"/><path d="M7 2L12 7L7 12L2 7Z" fill="#F6F5F2"/></g><defs><clipPath id="c"><rect width="14" height="14" fill="white"/></clipPath></defs></svg>"##;
        let drawing = parse(svg);
        assert_eq!(drawing.shapes.len(), 2);
        assert!(drawing.shapes[0].fill.is_some());
        assert!(drawing.shapes[1].fill.is_some());
    }
}
