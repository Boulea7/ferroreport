//! Subreports with several columns, and subreports filled across (`printOrder="Horizontal"`),
//! are filled a page at a time with the room the report they are in has for them there, as
//! JasperReports 6.20.6 and 7.1.1 fill them: columns side by side on each page, each with its
//! header and footer and its Column totals, the footers right below the content; across, the
//! detail bands keep their designed height, and one that does not fit goes on at the top of the
//! next page. The texts below are what both print (fixtures 89 and 90).

use ferroreport::print::PrintItem;
use ferroreport::Renderer;
use std::path::{Path, PathBuf};

/// A printed line: its text, its left edge and its baseline.
type Line = (String, f32, f32);

fn lines(items: &[PrintItem], out: &mut Vec<Line>) {
    for item in items {
        match item {
            PrintItem::Text(t) => out.extend(t.lines.iter().map(|l| (l.text.clone(), l.x, l.baseline))),
            PrintItem::Cell(_, inner) => lines(std::slice::from_ref(inner), out),
            PrintItem::Group(inner) => lines(inner, out),
            _ => {}
        }
    }
}

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures").join(name)
}

/// The lines of each page of a fixture, its template given (`spacer`: a band that tall first).
fn pages(dir: &Path, spacer: Option<u32>) -> Vec<Vec<Line>> {
    // Git may check the template out with CRLF line endings (Windows).
    let mut template = std::fs::read_to_string(dir.join("report.jrxml")).unwrap().replace("\r\n", "\n");
    if let Some(h) = spacer {
        let band = format!(
            "<detail>\n\t\t<band height=\"{h}\"><staticText><reportElement x=\"0\" y=\"0\" width=\"380\" height=\"14\"/><text><![CDATA[Spacer]]></text></staticText></band>\n"
        );
        template = template.replacen("<detail>\n", &band, 1);
    }
    let data: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(dir.join("data.json")).unwrap()).unwrap();
    let mut renderer = Renderer::new().resource_dir(dir);
    let report = renderer.parse(&template).unwrap();
    let records = ferroreport::data::records_from_json(&report, &data).unwrap();
    let doc = renderer.fill(&report, &records, Default::default()).unwrap();
    doc.pages
        .iter()
        .map(|p| {
            let mut out = Vec::new();
            lines(&p.items, &mut out);
            out
        })
        .collect()
}

fn find<'a>(page: &'a [Line], text: &str) -> &'a Line {
    page.iter().find(|l| l.0 == text).unwrap_or_else(|| panic!("no {text:?} in {:?}", texts(page)))
}

fn texts(page: &[Line]) -> Vec<&str> {
    page.iter().map(|l| l.0.as_str()).collect()
}

#[test]
fn columns_of_a_subreport_go_side_by_side_with_their_own_footers() {
    let pages = pages(&fixture("89-subreport-columns"), None);
    assert_eq!(pages.len(), 6);
    let first = &pages[0];
    // The first column holds what fits, the second takes the rest, its Column total starting
    // again; both footers level, right under the first column, the page footer under them.
    let (col1, col2) = (find(first, "Col 1 total 64 page 64"), find(first, "Col 2 total 55 page 119"));
    assert!((col1.2 - col2.2).abs() < 0.01 && col2.1 - col1.1 > 199.0, "{col1:?} {col2:?}");
    let item6 = find(first, "Item 06");
    assert!((item6.1 - find(first, "Item 01").1 - 200.0).abs() < 0.01, "{item6:?}");
    let footer = find(first, "Sub page footer 119");
    assert!((footer.2 - col1.2 - 14.0).abs() < 0.01, "{footer:?}");
    // On the next page, with more room, more rows in each column.
    let second = &pages[1];
    let (col1, col2) = (find(second, "Col 1 total 241 page 241"), find(second, "Col 2 total 130 page 371"));
    assert!((col1.2 - col2.2).abs() < 0.01);
    // The summary does not go in the last column: it starts a page of its own, without
    // headers or footers.
    assert_eq!(
        &texts(&pages[2])[..3],
        ["Subreports with several columns", "Sub summary 490", "Three columns, floating column footer"]
    );
}

#[test]
fn a_subreport_with_columns_prints_its_footers_where_no_row_fits() {
    let dir = fixture("89-subreport-columns");
    // Room for the page header, the column headers and the footers, not for a row: the page
    // has them, and the rows go on on the next one.
    let first = &pages(&dir, Some(210))[0];
    let sub = texts(first).into_iter().skip_while(|t| *t != "Two columns, a few rows").collect::<Vec<_>>();
    assert_eq!(
        sub,
        [
            "Two columns, a few rows",
            "Sub page header 1",
            "Item",
            "Amt",
            "Col 1",
            "Col 1 total null page null",
            "Item",
            "Amt",
            "Col 2",
            "Col 2 total null page null",
            "Sub page footer null",
            "Page 1"
        ]
    );
    // No room for the column header: the page footer right under the page header.
    let first = &pages(&dir, Some(220))[0];
    let sub = texts(first).into_iter().skip_while(|t| *t != "Two columns, a few rows").collect::<Vec<_>>();
    assert_eq!(sub, ["Two columns, a few rows", "Sub page header 1", "Sub page footer null", "Page 1"]);
    // No room for the page header: nothing on this page, its second page on the next one.
    let pages = pages(&dir, Some(234));
    assert_eq!(texts(&pages[0]), ["Subreports with several columns", "Spacer", "Two columns, a few rows", "Page 1"]);
    assert_eq!(&texts(&pages[1])[..2], ["Subreports with several columns", "Sub page header 2"]);
}

#[test]
fn a_subreport_filled_across_keeps_its_bands_designed_height() {
    let pages = pages(&fixture("90-subreport-horizontal"), None);
    assert_eq!(pages.len(), 3);
    let first = &pages[0];
    // A stretching text is cut at its band's bottom; the rows of cells stay level.
    let item6 = find(first, "Item 06 A longer name that");
    assert!(!texts(first).iter().any(|t| t.contains("wraps onto")));
    let (amt5, amt6) = (find(first, "Amt 13"), find(first, "Amt 20"));
    assert!((amt5.2 - amt6.2).abs() < 0.01 && (amt6.2 - item6.2 - 12.0).abs() < 0.01, "{amt5:?} {amt6:?} {item6:?}");
    // A column footer under each column, with the page's totals.
    for column in 1..=3 {
        find(first, &format!("Col {column} total 258"));
    }
    find(first, "Sub page footer 258");
}

#[test]
fn a_band_across_that_does_not_fit_goes_on_at_the_top_of_the_next_page() {
    let pages = pages(&fixture("90-subreport-horizontal"), Some(170));
    // Item 28's first band ends page 2; its second starts page 3 in the same column, its
    // record counted on page 2 (the page and column totals start again without it).
    let second = texts(&pages[1]);
    let at = second.iter().position(|t| *t == "Item 28").unwrap();
    assert_eq!(&second[at..at + 2], ["Item 28", "Col 1 total 340"]);
    assert!(second.contains(&"Sub page footer 340"));
    let third = texts(&pages[2]);
    let at = third.iter().position(|t| *t == "Sub page header 3").unwrap();
    assert_eq!(&third[at..at + 6], ["Sub page header 3", "Column 1", "Column 2", "Column 3", "Amt 13", "col null"]);
}
