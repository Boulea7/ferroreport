//! Where the summary goes, and which footers the pages around it take, in a report with a last
//! page footer (issue #201), and with `isSummaryWithPageHeaderAndFooter`. The template is
//! fixtures/92-summary-last-page-footer (a last page footer of 40 points, a page footer of 18, a
//! column header and footer), with the number of rows, the summary, the report's attributes
//! and the footers changed. Every expectation below is what JasperReports 6.20.6 and 7.1.1 print
//! for it (pixel for pixel; one case where they differ says so).

use ferroreport::print::{PrintItem, PrintText};
use ferroreport::Renderer;
use std::path::PathBuf;

fn fixture() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/92-summary-last-page-footer")
}

/// What each page holds, in short: the page header and footer ("header", "footer"), the last
/// page footer ("last"), the column header and footer ("colhead", "colfoot"), the summary's
/// title and end ("summary", "end"), and the rows of the detail and of the summary's table as
/// ranges ("Row 01-05", "Item 01-04").
fn pages(template: &str, rows: usize, items: usize) -> Vec<String> {
    let mut renderer = Renderer::new();
    let report = renderer.parse(template).unwrap();
    let mut records: Vec<serde_json::Value> = (1..=rows).map(|i| serde_json::json!({ "row": format!("Row {i:02}") })).collect();
    let list: Vec<serde_json::Value> =
        (1..=items).map(|i| serde_json::json!({ "name": format!("Item {i:02}"), "qty": (i * 7) % 23 + 3 })).collect();
    records.last_mut().unwrap()["items"] = list.into();
    let records = ferroreport::data::records_from_json(&report, &serde_json::Value::Array(records)).unwrap();
    let doc = renderer.fill(&report, &records, Default::default()).unwrap();
    fn walk(item: &PrintItem, out: &mut Vec<(f32, String)>) {
        match item {
            PrintItem::Text(PrintText { lines, .. }) => out.extend(lines.iter().map(|l| (l.baseline, l.text.clone()))),
            PrintItem::Cell(_, inner) => walk(inner, out),
            PrintItem::Group(items) | PrintItem::Paragraphs(_, items) => items.iter().for_each(|i| walk(i, out)),
            _ => {}
        }
    }
    doc.pages
        .iter()
        .map(|page| {
            let mut lines = Vec::new();
            page.items.iter().for_each(|i| walk(i, &mut lines));
            lines.sort_by(|a, b| a.0.total_cmp(&b.0));
            let mut parts: Vec<String> = Vec::new();
            let mut run: Option<(String, String, String)> = None;
            for (_, text) in &lines {
                let row = text
                    .split_once(' ')
                    .filter(|(kind, n)| matches!(*kind, "Row" | "Item") && n.len() == 2 && n.bytes().all(|b| b.is_ascii_digit()));
                if let Some((kind, n)) = row {
                    match &mut run {
                        Some((k, _, last)) if k == kind => *last = n.to_string(),
                        _ => {
                            parts.extend(run.take().map(|(k, a, b)| format!("{k} {a}-{b}")));
                            run = Some((kind.to_string(), n.to_string(), n.to_string()));
                        }
                    }
                    continue;
                }
                let label = match text.as_str() {
                    t if t.starts_with("Page header") => "header",
                    t if t.starts_with("Column header") => "colhead",
                    t if t.starts_with("Summary") => "summary",
                    t if t.starts_with("The end") => "end",
                    t if t.starts_with("Column footer") => "colfoot",
                    t if t.starts_with("Page footer") => "footer",
                    t if t.starts_with("Last page footer") => "last",
                    _ => continue,
                };
                parts.extend(run.take().map(|(k, a, b)| format!("{k} {a}-{b}")));
                parts.push(label.to_string());
            }
            parts.extend(run.take().map(|(k, a, b)| format!("{k} {a}-{b}")));
            parts.join(", ")
        })
        .collect()
}

fn template() -> String {
    std::fs::read_to_string(fixture().join("report.jrxml")).unwrap()
}

/// The template with its section `tag` (`<tag>...</tag>`) replaced by `with`.
fn section(t: &str, tag: &str, with: &str) -> String {
    let (open, close) = (format!("<{tag}>"), format!("</{tag}>"));
    let (start, end) = (t.find(&open).unwrap(), t.find(&close).unwrap() + close.len());
    format!("{}{with}{}", &t[..start], &t[end..])
}

/// A summary 40 points tall, with nothing that splits.
fn short(t: &str) -> String {
    section(
        t,
        "summary",
        r#"<summary><band height="40"><textField><reportElement x="0" y="4" width="380" height="30"/><box><pen lineWidth="0.5"/></box><textFieldExpression><![CDATA["Summary on page " + $V{PAGE_NUMBER}]]></textFieldExpression></textField></band></summary>"#,
    )
}

fn attrs(t: &str, attrs: &str) -> String {
    t.replacen(r#"name="summary_last_page_footer""#, &format!(r#"name="summary_last_page_footer" {attrs}"#), 1)
}

const NEW_PAGE: &str = r#"isSummaryNewPage="true""#;
const BANDS: &str = r#"isSummaryWithPageHeaderAndFooter="true""#;

#[test]
fn a_summary_that_fits_above_the_last_page_footer_stays_with_it() {
    let t = template();
    assert_eq!(pages(&short(&t), 5, 30), ["header, colhead, Row 01-05, summary, colfoot, last"]);
    // The fixture: the summary starts there and its table goes on over pages of their own.
    assert_eq!(
        pages(&t, 5, 30),
        ["header, colhead, Row 01-05, summary, Item 01-04, colfoot, last", "Item 05-24", "Item 25-30, end"]
    );
    // splitType="Immediate": only its first element has to fit.
    let immediate = t.replacen(r#"<band height="100">"#, r#"<band height="100" splitType="Immediate">"#, 1);
    assert_eq!(pages(&immediate, 8, 30), ["header, colhead, Row 01-08, summary, colfoot, last", "Item 01-20", "Item 21-30, end"]);
    // splitType="Prevent": it does not fit whole, and moves to the next page.
    let prevent = t.replacen(r#"<band height="100">"#, r#"<band height="100" splitType="Prevent">"#, 1);
    assert_eq!(pages(&prevent, 5, 30), ["header, colhead, Row 01-05, colfoot, last", "summary, Item 01-18", "Item 19-30, end"]);
    // A last page footer shorter than the page footer leaves more room for it.
    let shorter = section(
        &short(&t),
        "lastPageFooter",
        r#"<lastPageFooter><band height="10"><textField><reportElement x="0" y="0" width="380" height="10"/><textElement><font size="7"/></textElement><textFieldExpression><![CDATA["Last page footer " + $V{PAGE_NUMBER}]]></textFieldExpression></textField></band></lastPageFooter>"#,
    );
    assert_eq!(pages(&shorter, 10, 30), ["header, colhead, Row 01-10, summary, colfoot, last"]);
}

#[test]
fn a_summary_that_only_fits_above_the_page_footer_leaves_the_last_page_footer_a_page_of_its_own() {
    let t = template();
    assert_eq!(
        pages(&short(&t), 9, 30),
        ["header, colhead, Row 01-09, summary, colfoot, footer", "header, colhead, colfoot, last"]
    );
    // Split, it goes on on that page above the last page footer, then alone.
    assert_eq!(
        pages(&t, 6, 30),
        [
            "header, colhead, Row 01-06, summary, Item 01-04, colfoot, footer",
            "header, colhead, Item 05-18, colfoot, last",
            "Item 19-30, end",
        ]
    );
}

#[test]
fn a_summary_that_does_not_fit_starts_the_next_page() {
    let t = template();
    assert_eq!(pages(&short(&t), 10, 30), ["header, colhead, Row 01-10, colfoot, last", "summary"]);
    let taller = t.replacen(r#"<band height="100">"#, r#"<band height="120">"#, 1);
    assert_eq!(pages(&taller, 10, 30), ["header, colhead, Row 01-10, colfoot, last", "summary, Item 01-18", "Item 19-30, end"]);
    assert_eq!(
        pages(&attrs(&t, NEW_PAGE), 5, 30),
        ["header, colhead, Row 01-05, colfoot, last", "summary, Item 01-18", "Item 19-30, end"]
    );
}

#[test]
fn where_the_last_page_footer_does_not_fit_under_the_body_the_next_page_takes_it() {
    let t = template();
    // The page footer ends the body's page; the summary goes on the next, with the page header
    // and the last page footer, and no column header or footer.
    assert_eq!(pages(&short(&t), 11, 30), ["header, colhead, Row 01-11, colfoot, footer", "header, summary, last"]);
    assert_eq!(
        pages(&t, 11, 30),
        ["header, colhead, Row 01-11, colfoot, footer", "header, summary, Item 01-14, last", "Item 15-30, end"]
    );
    // With isSummaryNewPage, that page has only the page header and the last page footer.
    assert_eq!(
        pages(&attrs(&short(&t), NEW_PAGE), 11, 30),
        ["header, colhead, Row 01-11, colfoot, footer", "header, last", "summary"]
    );
    // Without a summary, a page with the page and column headers takes the footers.
    let none = section(&t, "summary", "");
    assert_eq!(pages(&none, 9, 30), ["header, colhead, Row 01-09, colfoot, last"]);
    assert_eq!(pages(&none, 11, 30), ["header, colhead, Row 01-11, colfoot, footer", "header, colhead, colfoot, last"]);
}

#[test]
fn a_summary_with_page_header_and_footer_ends_with_the_last_page_footer() {
    let t = attrs(&template(), BANDS);
    assert_eq!(pages(&short(&t), 5, 30), ["header, colhead, Row 01-05, summary, colfoot, last"]);
    assert_eq!(pages(&short(&t), 9, 30), ["header, colhead, Row 01-09, summary, colfoot, footer", "header, last"]);
    assert_eq!(pages(&short(&t), 11, 30), ["header, colhead, Row 01-11, colfoot, footer", "header, summary, last"]);
    // Split: page footers on the pages before its last, which has the last page footer, on a
    // page of its own when the summary ends too low for it. No column header or footer on them.
    assert_eq!(
        pages(&t, 5, 30),
        [
            "header, colhead, Row 01-05, summary, Item 01-06, colfoot, footer",
            "header, Item 07-23, footer",
            "header, Item 24-30, end, last",
        ]
    );
    assert_eq!(
        pages(&t, 5, 38),
        [
            "header, colhead, Row 01-05, summary, Item 01-06, colfoot, footer",
            "header, Item 07-23, footer",
            "header, Item 24-38, end, footer",
            "header, last",
        ]
    );
    let prevent = t.replacen(r#"<band height="100">"#, r#"<band height="100" splitType="Prevent">"#, 1);
    assert_eq!(
        pages(&prevent, 5, 30),
        ["header, colhead, Row 01-05, colfoot, footer", "header, summary, Item 01-16, footer", "header, Item 17-30, end, last"]
    );
    let new_page = short(&attrs(&template(), &format!("{NEW_PAGE} {BANDS}")));
    assert_eq!(pages(&new_page, 5, 30), ["header, colhead, Row 01-05, colfoot, footer", "header, summary, last"]);
    // No summary and no room for the last page footer under the body: JasperReports 7.1.1
    // gives it a page of its own (6.20.6 prints it over the last row).
    let none = section(&t, "summary", "");
    assert_eq!(pages(&none, 11, 30), ["header, colhead, Row 01-11, colfoot, footer", "header, colhead, colfoot, last"]);
}

#[test]
fn without_a_last_page_footer_the_summary_pages_have_no_column_header_or_footer() {
    let t = section(&template(), "lastPageFooter", "");
    assert_eq!(
        pages(&attrs(&t, BANDS), 5, 30),
        [
            "header, colhead, Row 01-05, summary, Item 01-06, colfoot, footer",
            "header, Item 07-23, footer",
            "header, Item 24-30, end, footer",
        ]
    );
    assert_eq!(
        pages(&attrs(&t, &format!("{NEW_PAGE} {BANDS}")), 5, 30),
        ["header, colhead, Row 01-05, colfoot, footer", "header, summary, Item 01-16, footer", "header, Item 17-30, end, footer"]
    );
    // A summary that does not print leaves no page behind, even with isSummaryNewPage.
    let hidden = short(&t).replacen(
        r#"<band height="40">"#,
        r#"<band height="40"><printWhenExpression><![CDATA[false]]></printWhenExpression>"#,
        1,
    );
    assert_eq!(pages(&attrs(&hidden, NEW_PAGE), 5, 30), ["header, colhead, Row 01-05, colfoot, footer"]);
}
