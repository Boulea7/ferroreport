//! The sides of a box as JasperReports 6.20.6 and 7.1.1 resolve them (#223): each attribute of
//! a side from the element's side pen, the element's box pen, its style's side pen, its style's
//! box pen, then the style's parent; a line without a color in the style's forecolor before the
//! element's. Fixture 87 draws these cells; the expected pens are what both versions draw.

use ferroreport::model::{Color, LineStyle, Pen};
use ferroreport::print::PrintItem;
use ferroreport::Renderer;

const BLACK: Color = Color { r: 0, g: 0, b: 0 };
const RED: Color = Color { r: 255, g: 0, b: 0 };
const GREEN: Color = Color { r: 0, g: 192, b: 0 };
const BLUE: Color = Color { r: 0, g: 0, b: 255 };
const ORANGE: Color = Color { r: 255, g: 153, b: 0 };
const MAGENTA: Color = Color { r: 255, g: 0, b: 255 };

fn page() -> Vec<PrintItem> {
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/87-box-side-pens/report.jrxml");
    let report = ferroreport::parse(&std::fs::read_to_string(root).unwrap()).unwrap();
    let records = ferroreport::data::records_from_json(&report, &serde_json::json!([])).unwrap();
    let doc = Renderer::new().fill(&report, &records, Default::default()).unwrap();
    assert_eq!(doc.pages.len(), 1);
    doc.pages.into_iter().next().unwrap().items
}

fn all_lines(items: &[PrintItem], out: &mut Vec<(f32, f32, f32, f32, Pen)>) {
    for item in items {
        match item {
            PrintItem::Line { x1, y1, x2, y2, pen } => out.push((*x1, *y1, *x2, *y2, *pen)),
            PrintItem::Group(inner) => all_lines(inner, out),
            _ => {}
        }
    }
}

/// The pens of the top, left, bottom and right sides drawn around the cell at `col`, `row`
/// (125 by 44 points, 143 and 70 apart, from the page's margins); `None` for a side not drawn.
fn sides(lines: &[(f32, f32, f32, f32, Pen)], col: usize, row: usize) -> [Option<Pen>; 4] {
    let (x, y, w, h) = (20.0 + 143.0 * col as f32, 20.0 + 70.0 * row as f32, 125.0, 44.0);
    let mut out = [None; 4];
    for &(x1, y1, x2, y2, pen) in lines {
        let (mx, my) = ((x1 + x2) / 2.0, (y1 + y2) / 2.0);
        if mx < x - 3.0 || mx > x + w + 3.0 || my < y - 3.0 || my > y + h + 3.0 {
            continue;
        }
        let side = if (y1 - y2).abs() < 0.01 {
            if my < y + h / 2.0 {
                0
            } else {
                2
            }
        } else if mx < x + w / 2.0 {
            1
        } else {
            3
        };
        assert!(out[side].is_none(), "two lines on side {side} of cell {col},{row}");
        out[side] = Some(pen);
    }
    out
}

fn pen(width: f32, color: Color, style: LineStyle) -> Option<Pen> {
    Some(Pen { width, color, style })
}

#[test]
fn side_pens_resolve_as_in_jasperreports() {
    use LineStyle::*;
    let mut lines = Vec::new();
    all_lines(&page(), &mut lines);
    let solid = |w, c| pen(w, c, Solid);
    // A: the element's box pen comes before its style's top pen; the style's line style stays.
    let red1 = solid(1.0, RED);
    assert_eq!(sides(&lines, 0, 0), [pen(1.0, RED, Dashed), red1, red1, red1]);
    // B: the element's width, the style's color and line style on top.
    let black2 = solid(2.0, BLACK);
    assert_eq!(sides(&lines, 1, 0), [pen(2.0, BLUE, Dashed), black2, black2, black2]);
    // C: the element's line style alone.
    assert_eq!(sides(&lines, 2, 0), [pen(4.0, BLUE, Dotted), None, None, None]);
    // F: the style's box pen before its parent's top pen.
    let orange = solid(1.5, ORANGE);
    assert_eq!(sides(&lines, 1, 1), [orange; 4]);
    // H: as F with a conditional style that applies: the parent's top pen, side by side.
    assert_eq!(sides(&lines, 3, 1), [solid(4.0, MAGENTA), orange, orange, orange]);
    // I: the style's forecolor before the element's.
    assert_eq!(sides(&lines, 0, 2), [solid(2.0, RED); 4]);
    // M: a style property's box pen goes into the element's own box.
    assert_eq!(sides(&lines, 0, 3), [pen(2.0, BLUE, Dashed), red1, black2, black2]);
    // N: the same from an expression.
    assert_eq!(sides(&lines, 1, 3), [pen(4.0, RED, Dashed), solid(3.0, RED), None, None]);
    // Q: the parent's forecolor before the style's own.
    assert_eq!(sides(&lines, 0, 4), [solid(2.0, GREEN); 4]);
    // S: the forecolor of the conditional style.
    assert_eq!(sides(&lines, 2, 4), [solid(2.0, GREEN); 4]);
}

#[test]
fn a_split_frame_keeps_its_pens_only_for_draw_borders() {
    // In fixture 67 the third frame spans all three pages. With DrawBorders (fixture 97),
    // JasperReports adds the four horizontal lines at the two breaks, at y = 280 and 20.
    let fixtures = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures");
    let default = std::fs::read_to_string(fixtures.join("67-frame-padding-split/report.jrxml")).unwrap();
    let draw = std::fs::read_to_string(fixtures.join("97-frame-draw-borders/report.jrxml")).unwrap();
    let no = draw.replace("DrawBorders", "NoBorders");
    let data: serde_json::Value =
        serde_json::from_str(include_str!("../../../fixtures/97-frame-draw-borders/data.json")).unwrap();
    let mut renderer = Renderer::new();
    for (source, borders) in [(&default, false), (&no, false), (&draw, true)] {
        let expected = if borders { [6, 2, 4] } else { [5, 0, 3] };
        for xml in [source.clone(), ferroreport::convert::jrxml_to_v7(source).unwrap()] {
            let report = ferroreport::parse(&xml).unwrap();
            let records = ferroreport::data::records_from_json(&report, &data).unwrap();
            let doc = renderer.fill(&report, &records, Default::default()).unwrap();
            assert_eq!(doc.pages.len(), 3);
            for (i, page) in doc.pages.iter().enumerate() {
                let mut lines = Vec::new();
                all_lines(&page.items, &mut lines);
                lines.retain(|(x1, y1, x2, y2, _)| x2 - x1 > 300.0 && y1 == y2);
                assert_eq!(lines.len(), expected[i], "page {}: {lines:?}", i + 1);
                for y in [20.0, 280.0] {
                    let edge = lines.iter().find(|line| (line.1 - y).abs() < 0.01).map(|line| line.4);
                    let split = if y == 20.0 { i > 0 } else { i < 2 };
                    assert_eq!(edge, if split && borders { pen(1.0, BLACK, LineStyle::Solid) } else { None });
                }
            }
        }
    }
}
