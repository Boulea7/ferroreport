//! The page footer of a table, list or subreport on the pages it continues past: filled when
//! the page ends, with the values of that moment (running totals so far), as JasperReports
//! 6.20.6 and 7.1.1 fill it. The numbers below are what both print.

use ferroreport::print::PrintItem;
use ferroreport::Renderer;
use std::path::{Path, PathBuf};

fn texts(items: &[PrintItem], out: &mut Vec<String>) {
    for item in items {
        match item {
            PrintItem::Text(t) => out.extend(t.lines.iter().map(|l| l.text.clone())),
            PrintItem::Cell(_, inner) => texts(std::slice::from_ref(inner), out),
            PrintItem::Group(inner) => texts(inner, out),
            _ => {}
        }
    }
}

/// The texts of each page, in the order they were printed.
fn pages(dir: &Path, template: &str, data: &serde_json::Value) -> Vec<Vec<String>> {
    let mut renderer = Renderer::new().resource_dir(dir);
    let report = renderer.parse(template).unwrap();
    let records = ferroreport::data::records_from_json(&report, data).unwrap();
    let doc = renderer.fill(&report, &records, Default::default()).unwrap();
    doc.pages
        .iter()
        .map(|p| {
            let mut out = Vec::new();
            texts(&p.items, &mut out);
            out
        })
        .collect()
}

fn fixture() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/70-table-footer-totals")
}

/// The texts that follow `label` on a page: the cells of that row of the table.
fn row(page: &[String], label: &str) -> Vec<String> {
    let at = page.iter().position(|t| t == label).unwrap_or_else(|| panic!("no {label:?} in {page:?}"));
    page[at + 1..].iter().take_while(|t| t.len() <= 5 && !t.starts_with("Page")).cloned().collect()
}

#[test]
fn table_column_footers_show_the_running_totals_of_each_page() {
    let dir = fixture();
    let template = std::fs::read_to_string(dir.join("report.jrxml")).unwrap();
    let data: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(dir.join("data.json")).unwrap()).unwrap();
    let pages = pages(&dir, &template, &data);
    assert_eq!(pages.len(), 3);
    // Sum and Count as the page ends ("Now"), evaluationTime Auto and Report (the table's
    // final values), Page (as the page ends) and Group (when the group running at the page
    // break ends).
    let footers: Vec<Vec<String>> = pages.iter().map(|p| row(p, "Column footer")).collect();
    assert_eq!(
        footers,
        [
            ["S126", "C10", "A389", "R389", "T126", "K116"],
            ["S302", "C24", "A389", "R389", "T302", "K147"],
            ["S389", "C30", "A389", "R389", "T389", "K147"],
        ]
    );
    assert_eq!(row(&pages[2], "Table footer"), ["S389", "C30", "A389", "R389"]);
    // The group footers, and the total in the table header (evaluationTime="Report").
    assert_eq!(row(&pages[0], "Subtotal Hardware"), ["G126", "S126"]);
    assert_eq!(row(&pages[1], "Subtotal Software"), ["G116", "S242"]);
    assert_eq!(row(&pages[2], "Subtotal Services"), ["G147", "S389"]);
    assert_eq!(row(&pages[0], "Grand total (Report)")[0], "389");
}

const MASTER: &str = r#"<jasperReport xmlns="http://jasperreports.sourceforge.net/jasperreports" name="master" pageWidth="420" pageHeight="320" columnWidth="380" leftMargin="20" rightMargin="20" topMargin="20" bottomMargin="20">
	<style name="Base" isDefault="true" fontName="DejaVu Sans" fontSize="8"/>
	<field name="items" class="java.util.List"/>
	<title><band height="24"><staticText><reportElement x="0" y="0" width="380" height="20"/><text><![CDATA[Title]]></text></staticText></band></title>
	<detail><band height="80">
		<subreport><reportElement x="0" y="0" width="380" height="80"/>
			<dataSourceExpression><![CDATA[new net.sf.jasperreports.engine.data.JRMapCollectionDataSource($F{items})]]></dataSourceExpression>
			<subreportExpression><![CDATA["sub.jasper"]]></subreportExpression>
		</subreport>
	</band></detail>
	<pageFooter><band height="14"><textField><reportElement x="0" y="0" width="380" height="14"/><textFieldExpression><![CDATA["Page " + $V{PAGE_NUMBER}]]></textFieldExpression></textField></band></pageFooter>
</jasperReport>"#;

const SUB: &str = r#"<jasperReport xmlns="http://jasperreports.sourceforge.net/jasperreports" name="sub" pageWidth="380" pageHeight="800" columnWidth="380" leftMargin="0" rightMargin="0" topMargin="0" bottomMargin="0">
	<style name="Base" isDefault="true" fontName="DejaVu Sans" fontSize="8"/>
	<field name="name" class="java.lang.String"/>
	<field name="amount" class="java.lang.Integer"/>
	<variable name="total" class="java.lang.Integer" calculation="Sum"><variableExpression><![CDATA[$F{amount}]]></variableExpression></variable>
	<columnHeader><band height="14"><staticText><reportElement x="0" y="0" width="200" height="14"/><text><![CDATA[Sub header]]></text></staticText></band></columnHeader>
	<detail><band height="14">
		<textField><reportElement x="0" y="0" width="200" height="14"/><textFieldExpression><![CDATA[$F{name}]]></textFieldExpression></textField>
		<textField><reportElement x="200" y="0" width="60" height="14"/><textFieldExpression><![CDATA[$V{total}]]></textFieldExpression></textField>
	</band></detail>
	<pageFooter><band height="14"><textField><reportElement x="0" y="0" width="200" height="14"/><textFieldExpression><![CDATA["Sub footer " + $V{total} + " / " + $V{REPORT_COUNT}]]></textFieldExpression></textField></band></pageFooter>
	<summary><band height="14"><textField><reportElement x="0" y="0" width="200" height="14"/><textFieldExpression><![CDATA["Sub summary " + $V{total}]]></textFieldExpression></textField></band></summary>
</jasperReport>"#;

#[test]
fn subreport_page_footer_shows_the_running_totals_of_each_page() {
    let dir = std::env::temp_dir().join(format!("ferroreport-footer-totals-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("sub.jrxml"), SUB).unwrap();
    let data: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(fixture().join("data.json")).unwrap()).unwrap();
    let pages = pages(&dir, MASTER, &data);
    let footers: Vec<Vec<&String>> = pages
        .iter()
        .map(|p| p.iter().filter(|t| t.starts_with("Sub footer") || t.starts_with("Sub summary")).collect())
        .collect();
    assert_eq!(footers, [vec!["Sub footer 178 / 15"], vec!["Sub summary 389", "Sub footer 389 / 30"]]);
    std::fs::remove_dir_all(&dir).ok();
}

/// The texts of each page of a fixture.
fn fixture_pages(dir: &Path, template: &str) -> Vec<Vec<String>> {
    let data: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(dir.join("data.json")).unwrap()).unwrap();
    pages(dir, template, &data)
}

/// The `n` texts that follow `label` on a page.
fn after(page: &[String], label: &str, n: usize) -> Vec<String> {
    let at = page.iter().position(|t| t == label).unwrap_or_else(|| panic!("no {label:?} in {page:?}"));
    page[at + 1..at + 1 + n].to_vec()
}

// Variables with resetType="Page" or "Column" in a table, list or subreport start again where
// the report they are in breaks the page or the column, in their cells and footers alike, as
// JasperReports 6.20.6 and 7.1.1 print them.

#[test]
fn table_page_variables_start_again_on_each_page() {
    let dir = fixture();
    let template = std::fs::read_to_string(dir.join("report.jrxml")).unwrap().replace(
        r#"<variable name="total" class="java.lang.Integer" calculation="Sum">"#,
        r#"<variable name="total" class="java.lang.Integer" resetType="Page" calculation="Sum">"#,
    );
    let pages = fixture_pages(&dir, &template);
    assert_eq!(pages.len(), 3);
    // Sum, Count, Auto, Page and Group, as the page ends; Report, the last page's total on
    // every page (#214).
    let footers: Vec<Vec<String>> = pages.iter().map(|p| row(p, "Column footer")).collect();
    assert_eq!(
        footers,
        [
            ["S126", "C10", "A126", "R87", "T126", "K116"],
            ["S176", "C24", "A176", "R87", "T176", "K147"],
            ["S87", "C30", "A87", "R87", "T87", "K147"],
        ]
    );
    assert_eq!(row(&pages[0], "Grand total (Report)")[0], "87");
    // The running total in the detail cells and the group footers starts again on each page.
    assert_eq!(after(&pages[0], "Item 10", 2), ["11", "126"]);
    assert_eq!(after(&pages[1], "Item 11", 2), ["5", "5"]);
    assert_eq!(after(&pages[1], "Item 24", 2), ["20", "176"]);
    assert_eq!(after(&pages[2], "Item 25", 2), ["9", "9"]);
    assert_eq!(row(&pages[1], "Subtotal Software"), ["G116", "S116"]);
    assert_eq!(row(&pages[2], "Subtotal Services"), ["G147", "S87"]);
    assert_eq!(row(&pages[2], "Table footer"), ["S87", "C30", "A87", "R87"]);
}

#[test]
fn table_and_subreport_page_and_column_variables_start_again_on_each_page() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/73-page-reset-totals");
    let pages = fixture_pages(&dir, &std::fs::read_to_string(dir.join("report.jrxml")).unwrap());
    assert_eq!(pages.len(), 4);
    // The table: amount, page total, page row count, column total.
    assert_eq!(after(&pages[0], "Item 15", 4), ["4", "178", "15", "178"]);
    assert_eq!(after(&pages[0], "Column footer", 4), ["S178", "P178", "N15", "C178"]);
    assert_eq!(after(&pages[1], "Item 16", 4), ["13", "13", "1", "13"]);
    assert_eq!(after(&pages[1], "Column footer", 4), ["S389", "P211", "N15", "C211"]);
    assert_eq!(after(&pages[1], "Table footer", 4), ["S389", "P211", "N15", "C211"]);
    // The subreport: amount, running total, page total, column total; its page footer and
    // summary.
    assert_eq!(after(&pages[2], "Item 16", 4), ["13", "191", "191", "191"]);
    assert!(pages[2].contains(&"Sub page footer: page 191, column 191, running 191".to_string()));
    assert_eq!(after(&pages[3], "Item 17", 4), ["22", "213", "22", "22"]);
    assert_eq!(after(&pages[3], "Item 30", 4), ["30", "389", "198", "198"]);
    assert!(pages[3].contains(&"Sub summary: page 198, column 198, total 389".to_string()));
    assert!(pages[3].contains(&"Sub page footer: page 198, column 198, running 389".to_string()));
}

const TWO_COLUMNS: &str = r#"<jasperReport xmlns="http://jasperreports.sourceforge.net/jasperreports" name="cols" columnCount="2" pageWidth="420" pageHeight="320" columnWidth="185" columnSpacing="10" leftMargin="20" rightMargin="20" topMargin="20" bottomMargin="20">
	<style name="Base" isDefault="true" fontName="DejaVu Sans" fontSize="8"/>
	<field name="items" class="java.util.List"/>
	<detail>
		<band height="40"><subreport><reportElement x="0" y="0" width="185" height="40"/>
			<dataSourceExpression><![CDATA[new net.sf.jasperreports.engine.data.JRMapCollectionDataSource($F{items})]]></dataSourceExpression>
			<subreportExpression><![CDATA["sub.jasper"]]></subreportExpression></subreport></band>
		<band height="40"><subreport><reportElement x="0" y="0" width="185" height="40"/>
			<dataSourceExpression><![CDATA[new net.sf.jasperreports.engine.data.JRMapCollectionDataSource($F{items})]]></dataSourceExpression>
			<subreportExpression><![CDATA["sub.jasper"]]></subreportExpression></subreport></band>
	</detail>
	<pageFooter><band height="14"><textField><reportElement x="0" y="0" width="380" height="14"/><textElement textAlignment="Right"/><textFieldExpression><![CDATA["Page " + $V{PAGE_NUMBER}]]></textFieldExpression></textField></band></pageFooter>
</jasperReport>"#;

const NARROW_SUB: &str = r#"<jasperReport xmlns="http://jasperreports.sourceforge.net/jasperreports" name="sub" pageWidth="185" pageHeight="800" columnWidth="185" leftMargin="0" rightMargin="0" topMargin="0" bottomMargin="0">
	<style name="Base" isDefault="true" fontName="DejaVu Sans" fontSize="8"/>
	<field name="name" class="java.lang.String"/>
	<field name="amount" class="java.lang.Integer"/>
	<variable name="total" class="java.lang.Integer" calculation="Sum"><variableExpression><![CDATA[$F{amount}]]></variableExpression></variable>
	<variable name="pageTotal" class="java.lang.Integer" resetType="Page" calculation="Sum"><variableExpression><![CDATA[$F{amount}]]></variableExpression></variable>
	<variable name="columnTotal" class="java.lang.Integer" resetType="Column" calculation="Sum"><variableExpression><![CDATA[$F{amount}]]></variableExpression></variable>
	<detail><band height="14">
		<textField><reportElement x="0" y="0" width="50" height="14"/><textFieldExpression><![CDATA[$F{name}]]></textFieldExpression></textField>
		<textField><reportElement x="50" y="0" width="30" height="14"/><textElement textAlignment="Right"/><textFieldExpression><![CDATA[$F{amount}]]></textFieldExpression></textField>
		<textField><reportElement x="80" y="0" width="35" height="14"/><textElement textAlignment="Right"/><textFieldExpression><![CDATA["r" + $V{total}]]></textFieldExpression></textField>
		<textField><reportElement x="115" y="0" width="35" height="14"/><textElement textAlignment="Right"/><textFieldExpression><![CDATA["p" + $V{pageTotal}]]></textFieldExpression></textField>
		<textField><reportElement x="150" y="0" width="35" height="14"/><textElement textAlignment="Right"/><textFieldExpression><![CDATA["c" + $V{columnTotal}]]></textFieldExpression></textField>
	</band></detail>
</jasperReport>"#;

/// In a report with columns, a subreport's page and column variables both start again at each
/// column break as well (JasperReports fills the subreport a page at a time, and each column of
/// the master is a page of it).
#[test]
fn subreport_page_and_column_variables_start_again_in_each_column() {
    let dir = std::env::temp_dir().join(format!("ferroreport-page-reset-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("sub.jrxml"), NARROW_SUB).unwrap();
    let data: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(fixture().join("../73-page-reset-totals/data.json")).unwrap()).unwrap();
    let pages = pages(&dir, TWO_COLUMNS, &data);
    std::fs::remove_dir_all(&dir).ok();
    assert_eq!(pages.len(), 2);
    // Each row: amount, running, page and column totals; the second subreport repeats the rows.
    let rows = |page: &[String], name: &str| -> Vec<Vec<String>> {
        page.iter().enumerate().filter(|(_, t)| *t == name).map(|(i, _)| page[i + 1..i + 5].to_vec()).collect()
    };
    assert_eq!(rows(&pages[0], "Item 19"), [["2", "r225", "p225", "c225"]]);
    assert_eq!(rows(&pages[0], "Item 20"), [["17", "r242", "p17", "c17"]]);
    assert_eq!(rows(&pages[0], "Item 30"), [["30", "r389", "p164", "c164"]]);
    assert_eq!(rows(&pages[0], "Item 01"), [["12", "r12", "p12", "c12"], ["12", "r12", "p12", "c12"]]);
    assert_eq!(rows(&pages[0], "Item 08"), [["6", "r94", "p94", "c94"], ["6", "r94", "p94", "c94"]]);
    assert_eq!(rows(&pages[1], "Item 09"), [["21", "r115", "p21", "c21"]]);
    assert_eq!(rows(&pages[1], "Item 27"), [["23", "r340", "p246", "c246"]]);
    assert_eq!(rows(&pages[1], "Item 28"), [["12", "r352", "p12", "c12"]]);
    assert_eq!(rows(&pages[1], "Item 30"), [["30", "r389", "p49", "c49"]]);
}

/// Page totals stay right however many pages a table runs over, and when its pages hold
/// different numbers of rows: the first rows of a page start its totals, and its column
/// footer shows them. (The table's later page breaks are foreseen when it is filled again:
/// this covers pages with more room or less than foreseen, and a last page that holds the
/// rest only without the room kept for the column footer.)
#[test]
fn table_page_totals_start_again_on_every_page() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/73-page-reset-totals");
    // Git may check the fixture out with CRLF line ends (Windows).
    let fixture = std::fs::read_to_string(dir.join("report.jrxml")).unwrap().replace("\r\n", "\n");
    // The table alone, with a page header on one page only.
    let (from, to) = (fixture.find("<band height=\"40\">\n\t\t\t<subreport>").unwrap(), fixture.find("</detail>").unwrap());
    let table_only = format!("{}{}", &fixture[..from], &fixture[to..]);
    let template = |header_page: i32| {
        table_only.replace(
            "\t<detail>",
            &format!(
                "\t<pageHeader><band height=\"60\"><printWhenExpression><![CDATA[$V{{PAGE_NUMBER}} == {header_page}]]></printWhenExpression><staticText><reportElement x=\"0\" y=\"0\" width=\"380\" height=\"20\"/><text><![CDATA[Header]]></text></staticText></band></pageHeader>\n\t<detail>"
            ),
        )
    };
    let mut checked = 0;
    for header_page in [0, 2, 3] {
        for rows in (40..=75).step_by(5) {
            let items: Vec<serde_json::Value> =
                (1..=rows).map(|i| serde_json::json!({"name": format!("Item {i:02}"), "amount": (i * 7) % 31})).collect();
            let data = serde_json::json!([{"title": "Page totals", "items": items}]);
            let pages = pages(&dir, &template(header_page), &data);
            let mut seen = 0;
            for (n, page) in pages.iter().enumerate() {
                let (mut sum, mut count) = (0, 0);
                for (i, text) in page.iter().enumerate() {
                    if text.starts_with("Item ") {
                        let v: Vec<i64> = page[i + 1..i + 5].iter().map(|t| t.parse().unwrap()).collect();
                        sum += v[0];
                        count += 1;
                        assert_eq!(
                            v[1..],
                            [sum, count, sum],
                            "header on page {header_page}, {rows} rows: page {}, {text}",
                            n + 1
                        );
                    }
                }
                seen += count;
                if count > 0 {
                    let footer = after(page, "Column footer", 4);
                    assert_eq!(footer[1..], [format!("P{sum}"), format!("N{count}"), format!("C{sum}")], "page {}", n + 1);
                }
            }
            assert_eq!(seen, rows as i64);
            checked += pages.len();
        }
    }
    assert!(checked > 100, "{checked} pages");
}

const LIST: &str = r#"<jasperReport xmlns="http://jasperreports.sourceforge.net/jasperreports" xmlns:jr="http://jasperreports.sourceforge.net/jasperreports/components" name="list" pageWidth="420" pageHeight="320" columnWidth="380" leftMargin="20" rightMargin="20" topMargin="20" bottomMargin="20">
	<style name="Base" isDefault="true" fontName="DejaVu Sans" fontSize="8"/>
	<subDataset name="items">
		<field name="name" class="java.lang.String"/>
		<field name="amount" class="java.lang.Integer"/>
		<variable name="pageTotal" class="java.lang.Integer" resetType="Page" calculation="Sum"><variableExpression><![CDATA[$F{amount}]]></variableExpression></variable>
	</subDataset>
	<field name="items" class="java.util.List"/>
	<title><band height="30"><staticText><reportElement x="0" y="0" width="380" height="20"/><text><![CDATA[List]]></text></staticText></band></title>
	<detail><band height="20">
		<componentElement><reportElement x="0" y="0" width="380" height="20"/>
			<jr:list printOrder="Vertical">
				<datasetRun subDataset="items"><dataSourceExpression><![CDATA[new net.sf.jasperreports.engine.data.JRMapCollectionDataSource($F{items})]]></dataSourceExpression></datasetRun>
				<jr:listContents height="20">
					<textField><reportElement x="0" y="0" width="100" height="20"/><textFieldExpression><![CDATA[$F{name}]]></textFieldExpression></textField>
					<textField><reportElement x="100" y="0" width="60" height="20"/><textFieldExpression><![CDATA["p" + $V{pageTotal}]]></textFieldExpression></textField>
				</jr:listContents>
			</jr:list>
		</componentElement>
	</band></detail>
	<pageFooter><band height="14"><textField><reportElement x="0" y="0" width="380" height="14"/><textElement textAlignment="Right"/><textFieldExpression><![CDATA["Page " + $V{PAGE_NUMBER}]]></textFieldExpression></textField></band></pageFooter>
</jasperReport>"#;

/// A list is not filled as a subreport: its page variables run on over the page breaks, as
/// JasperReports 6.20.6 prints them.
#[test]
fn list_page_variables_run_on_over_the_pages() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/73-page-reset-totals");
    let pages = fixture_pages(&dir, LIST);
    assert_eq!(pages.len(), 3);
    assert_eq!(after(&pages[0], "Item 11", 1), ["p131"]);
    assert_eq!(after(&pages[1], "Item 12", 1), ["p147"]);
    assert_eq!(after(&pages[2], "Item 30", 1), ["p389"]);
}

/// Texts evaluated later (`evaluationTime` Report, Page, Column, Group and Auto) in a table and a
/// subreport whose page variables start again on each of the pages they go on over: evaluated
/// when the table or subreport ends, on every page it printed, with the values of the page, the
/// group or the report they wait for, as JasperReports 6.20.6 and 7.1.1 print fixture 81.
#[test]
fn delayed_values_of_a_split_table_and_subreport_are_those_of_their_moment() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/81-deferred-split-content");
    let template = std::fs::read_to_string(dir.join("report.jrxml")).unwrap();
    let pages = fixture_pages(&dir, &template);
    assert_eq!(pages.len(), 6);
    // Amount, page total; then Report, Page, Group, Auto and Column.
    let cells = |page: usize, item: &str| after(&pages[page], item, 7);
    // The table: its last page's total is 162, its pages' 131, 209 and 162; the group Software
    // ends on page 2 with a page total of 111, Services on page 2 with 49.
    assert!(pages[0].iter().any(|t| t == "Last page 162"));
    assert_eq!(cells(0, "Item 01"), ["12", "12", "R162", "T131", "K126", "A131/126", "C131"]);
    assert_eq!(cells(0, "Item 11"), ["5", "131", "R162", "T131", "K111", "A131/116", "C131"]);
    assert_eq!(cells(1, "Item 12"), ["16", "16", "R162", "T209", "K111", "A209/116", "C209"]);
    assert_eq!(cells(1, "Item 21"), ["15", "126", "R162", "T209", "K49", "A209/147", "C209"]);
    assert_eq!(after(&pages[0], "Page", 7), ["P131", "S131", "R162", "T131", "K116", "A131", "C131"]);
    assert_eq!(after(&pages[1], "Page", 7), ["P209", "S340", "R162", "T209", "K147", "A209", "C209"]);
    // The subreport, from page 4 on: its last page's total is 143, its pages' 155, 204 and 143.
    assert!(pages[3].iter().any(|t| t == "Subreport, last page 143, total 502"));
    assert_eq!(cells(3, "Item 01"), ["12", "12", "R143", "T155", "K126", "A155/126", "C155"]);
    assert_eq!(cells(3, "Item 13"), ["8", "155", "R143", "T155", "K87", "A155/116", "C155"]);
    assert_eq!(cells(4, "Item 14"), ["19", "19", "R143", "T204", "K87", "A204/116", "C204"]);
    assert_eq!(cells(4, "Item 21"), ["15", "102", "R143", "T204", "K30", "A204/147", "C204"]);
    assert_eq!(after(&pages[3], "Sub page", 7), ["P155", "S155", "R143", "T155", "K116", "A155", "C155"]);
    assert_eq!(after(&pages[4], "Sub page", 7), ["P204", "S359", "R143", "T204", "K147", "A204", "C204"]);
}

/// A table without page variables, its running total printed in the rows with
/// `evaluationTime="Page"`: each page's rows show the total where that page ends, as
/// JasperReports 6.20.6 prints it (not the table's final total on every page).
#[test]
fn page_evaluated_rows_of_a_split_table_show_the_total_where_their_page_ends() {
    let dir = fixture();
    let cell = r#"<jr:detailCell height="14"><textField><reportElement x="0" y="0" width="45" height="14"/><box rightPadding="3"/><textElement textAlignment="Right"/><textFieldExpression><![CDATA[$V{total}]]>"#;
    let template = std::fs::read_to_string(dir.join("report.jrxml")).unwrap();
    assert!(template.contains(cell));
    let template = template.replace(cell, &cell.replace("<textField>", r#"<textField evaluationTime="Page">"#));
    let pages = fixture_pages(&dir, &template);
    assert_eq!(pages.len(), 3);
    assert_eq!(after(&pages[0], "Item 01", 2), ["12", "126"]);
    assert_eq!(after(&pages[0], "Item 10", 2), ["11", "126"]);
    assert_eq!(after(&pages[1], "Item 11", 2), ["5", "302"]);
    assert_eq!(after(&pages[1], "Item 24", 2), ["20", "302"]);
    assert_eq!(after(&pages[2], "Item 30", 2), ["30", "389"]);
}

/// A report whose pages end between a group's footer and the next group's header (#197): its
/// page footer's texts with `evaluationTime="Group"` show the group that ended on the page, and
/// its other texts the values where that group ended, as JasperReports 6.20.6 and 7.1.1 print
/// them. Page 1 ends before the header of the next category, page 2 before the region's
/// footer (after the category's), page 3 in the middle of a category.
#[test]
fn page_footer_group_texts_show_the_group_that_ended_on_the_page() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/94-group-time-page-footer");
    let pages = fixture_pages(&dir, &std::fs::read_to_string(dir.join("report.jrxml")).unwrap());
    let footers: Vec<Vec<&String>> = pages
        .iter()
        .map(|p| p.iter().filter(|t| t.contains("ends with") || t.starts_with("At the page end")).collect())
        .collect();
    assert_eq!(
        footers,
        [
            ["Category Tools ends with 126", "Region North ends with 243", "At the page end: Tools 126"],
            ["Category Paint ends with 21", "Region North ends with 243", "At the page end: Paint 21"],
            ["Category Lights ends with 92", "Region South ends with 110", "At the page end: Lights 17"],
            ["Category Lights ends with 92", "Region South ends with 110", "At the page end: Lights 92"],
        ]
    );
}
