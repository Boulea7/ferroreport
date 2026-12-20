// @author Cristian Encarnacion
//! Cross-format regressions. Exercise the real ZIP stream, without an Office installation.
use crate::{Format, Renderer};
use serde_json::{json, Value};
use std::collections::HashMap;

type Parts = HashMap<String, String>;

fn package(xml: &str, data: &Value, format: Format, main: &str) -> Parts {
    let bytes = Renderer::new().render_json_as(xml, data, &json!({}), format).unwrap();
    let mut parts = Parts::new();
    for (name, bytes) in crate::zip::tests::read(&bytes) {
        let body = String::from_utf8(bytes).unwrap();
        let mut reader = quick_xml::Reader::from_str(&body);
        while reader.read_event().unwrap() != quick_xml::events::Event::Eof {}
        assert!(parts.insert(name, body).is_none());
    }
    assert!(parts["_rels/.rels"].contains(&format!("Target=\"{main}\"")));
    assert!(parts["[Content_Types].xml"].contains(&format!("PartName=\"/{main}\"")));
    assert!(parts.contains_key(main));
    parts
}

const WORD: &str = "word/document.xml";
const SLIDES: &str = "ppt/presentation.xml";

#[test]
fn reused_images_have_distinct_word_drawing_ids() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/15-images");
    let xml = std::fs::read_to_string(dir.join("report.jrxml")).unwrap();
    let rows = serde_json::from_slice(&std::fs::read(dir.join("data.json")).unwrap()).unwrap();
    let doc = Renderer::new().resource_dir(&dir).render_json_as(&xml, &rows, &json!({}), Format::Docx).unwrap();
    let parts = crate::zip::tests::read(&doc);
    let media = parts.iter().filter(|(name, _)| name.starts_with("word/media/")).count();
    let text = std::str::from_utf8(&parts.iter().find(|(name, _)| name == WORD).unwrap().1).unwrap();
    let mut ids = std::collections::HashSet::new();
    for drawing in text.split("<wp:docPr id=\"").skip(1) {
        assert!(ids.insert(drawing.split_once('"').unwrap().0));
    }
    assert_eq!(media, 4);
    assert!(ids.len() > media);
}

const REPORT: &str = r#"<jasperReport name="ventas" pageWidth="612" pageHeight="792" columnWidth="540"
    leftMargin="36" rightMargin="36" topMargin="36" bottomMargin="48">
    <field name="fila" class="java.lang.String"/>
    <pageHeader><band height="48"><staticText>
      <reportElement x="0" y="0" width="540" height="24">
        <property name="net.sf.jasperreports.export.accessibility.tag" value="h1"/>
      </reportElement><text>Ingresos del año</text>
    </staticText></band></pageHeader>
    <columnHeader><band height="24"><staticText>
      <reportElement x="0" y="0" width="540" height="24"/><text>Descripción e importe</text>
    </staticText></band></columnHeader>
    <detail><band height="24"><textField>
      <reportElement x="0" y="0" width="540" height="24"/>
      <textFieldExpression>$F{fila}</textFieldExpression>
    </textField></band></detail>
    <pageFooter><band height="24"><staticText>
      <reportElement x="0" y="0" width="540" height="24"/><text>República Dominicana</text>
    </staticText></band></pageFooter>
</jasperReport>"#;

#[test]
fn long_report_keeps_every_row_on_its_page_in_both_formats() {
    const ROWS: usize = 1000;
    const PER_PAGE: usize = 25;
    const PAGES: usize = ROWS / PER_PAGE;
    let rows = (1..=ROWS).map(|i| json!({"fila": format!("R{i:04} Muñoz, café, piña y ají RD$ {i}.00")})).collect();
    let data = Value::Array(rows);
    let doc = package(REPORT, &data, Format::Docx, WORD);
    let ppt = package(REPORT, &data, Format::Pptx, SLIDES);
    let word = &doc[WORD];
    assert_eq!(word.matches("<w:tr>").count(), word.matches("<w:cantSplit/>").count());
    assert_eq!(word.matches("<w:br w:type=\"page\"/>").count(), PAGES - 1);
    assert_eq!(word.matches("<w:tbl>").count(), PAGES);
    assert!(!doc["word/styles.xml"].contains("<w:sz w:val=\"1\""));
    assert_eq!(ppt[SLIDES].matches("<p:sldId ").count(), PAGES);
    for (page, table) in word.split("<w:tbl>").skip(1).enumerate() {
        let slide = &ppt[&format!("ppt/slides/slide{}.xml", page + 1)];
        assert!(table.contains("<w:outlineLvl w:val=\"0\"/>"));
        assert_eq!(slide.matches("<p:ph type=\"title\"/>").count(), 1);
        for xml in [table, slide] {
            assert!(xml.contains("Ingresos del año"));
            assert!(xml.contains("Descripción e importe"));
            assert!(xml.contains("República Dominicana"));
            assert_eq!(xml.matches("RD$").count(), PER_PAGE);
            let mut rest = xml;
            for i in page * PER_PAGE..(page + 1) * PER_PAGE {
                rest = rest.split_once(data[i]["fila"].as_str().unwrap()).unwrap().1;
            }
        }
    }
}

#[test]
fn list_labels_stay_with_their_runs_and_cell_borders_precede_shading() {
    const TEMPLATE: &str = r##"<jasperReport name="listas"><detail><band height="160">
      <staticText><reportElement x="0" y="0" width="400" height="160" mode="Opaque" backcolor="#abcdef"/>
        <box><pen lineWidth="1"/></box>
        <textElement markup="html"><paragraph lineSpacing="Double"/></textElement>
        <text><![CDATA[<ul><li><b>Ñandú</b> y té</li></ul><ol><li>Árbol</li><li>Ü &amp; ó</li></ol>]]></text>
      </staticText></band></detail></jasperReport>"##;
    let data = json!([{}]);
    let doc = package(TEMPLATE, &data, Format::Docx, WORD);
    let ppt = package(TEMPLATE, &data, Format::Pptx, SLIDES);
    let word = &doc[WORD];
    let slide = &ppt["ppt/slides/slide1.xml"];
    assert!(word.split_once("</w:tcBorders>").unwrap().1.starts_with("<w:shd"));
    assert!(slide.contains("<a:spcPct val=\"200000\"/>"));
    for xml in [word, slide] {
        for label in ["    • Ñandú", "    1. Árbol", "    2. Ü &amp; ó"] {
            assert_eq!(xml.matches(label).count(), 1, "{label}: {xml}");
        }
    }
}
