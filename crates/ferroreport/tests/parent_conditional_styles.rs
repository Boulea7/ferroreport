//! Conditional styles of a style's parents apply as JasperReports consolidates them (#263).

use ferroreport::model::Color;
use ferroreport::print::{CellInfo, PrintItem};
use ferroreport::Renderer;

fn template(v7: bool, style: &str) -> String {
    let conditional = |condition: &str, attrs: &str| {
        if v7 {
            format!(
                "<conditionalStyle {attrs}><conditionExpression><![CDATA[{condition}]]></conditionExpression></conditionalStyle>"
            )
        } else {
            format!("<conditionalStyle><conditionExpression><![CDATA[{condition}]]></conditionExpression><style {attrs}/></conditionalStyle>")
        }
    };
    let styles = format!(
        r##"<style name="Default" isDefault="true" fontName="DejaVu Sans" fontSize="9"/>
        <style name="Base" forecolor="#000000">{}{}</style>
        <style name="Mid" style="Base" isBold="true">{}{}</style>
        <style name="Leaf" style="Mid" fontSize="12">{}</style>"##,
        conditional("$F{n} > 2", r##"forecolor="#CC0000" isItalic="true" fontSize="7""##),
        conditional("$F{n} == 3", r#"isBold="false" isUnderline="true""#),
        conditional("$F{n} % 2 == 0", r##"mode="Opaque" backcolor="#FFF2A0""##),
        conditional("$F{n} >= 4", r##"mode="Opaque" backcolor="#A0F0FF" forecolor="#008000""##),
        conditional("$F{n} == 5", r##"forecolor="#0000FF""##),
    );
    let element = if v7 {
        format!(
            r#"<element kind="textField" x="0" y="0" width="200" height="20" style="{style}"><expression><![CDATA["row " + $F{{n}}]]></expression></element>"#
        )
    } else {
        format!(
            r#"<textField><reportElement x="0" y="0" width="200" height="20" style="{style}"/><textFieldExpression><![CDATA["row " + $F{{n}}]]></textFieldExpression></textField>"#
        )
    };
    format!(
        r#"<jasperReport name="parent-conditional-styles" pageWidth="240" pageHeight="400" columnWidth="200" leftMargin="20" rightMargin="20" topMargin="20" bottomMargin="20">
        {styles}
        <field name="n" class="java.lang.Integer"/>
        <detail><band height="20">{element}</band></detail></jasperReport>"#
    )
}

fn cells(items: &[PrintItem], out: &mut Vec<CellInfo>) {
    for item in items {
        match item {
            PrintItem::Cell(info, _) => out.push((**info).clone()),
            PrintItem::Group(items) | PrintItem::Transform(_, items) | PrintItem::Paragraphs(_, items) => cells(items, out),
            _ => {}
        }
    }
}

/// Per row: forecolor, background, bold, italic, underline, font size.
fn filled(source: &str) -> Vec<(Color, Option<Color>, bool, bool, bool, f32)> {
    let report = ferroreport::parse(source).unwrap();
    let rows = serde_json::json!([{"n":1}, {"n":2}, {"n":3}, {"n":4}, {"n":5}]);
    let records = ferroreport::data::records_from_json(&report, &rows).unwrap();
    let doc = Renderer::new().fill(&report, &records, Default::default()).unwrap();
    let mut out = Vec::new();
    for page in &doc.pages {
        cells(&page.items, &mut out);
    }
    out.into_iter().map(|c| (c.color, c.back, c.font.bold, c.font.italic, c.font.underline, c.font.size)).collect()
}

const BLACK: Color = Color::BLACK;
const RED: Color = Color { r: 0xCC, g: 0, b: 0 };
const GREEN: Color = Color { r: 0, g: 0x80, b: 0 };
const BLUE: Color = Color { r: 0, g: 0, b: 0xFF };
const YELLOW: Color = Color { r: 0xFF, g: 0xF2, b: 0xA0 };
const CYAN: Color = Color { r: 0xA0, g: 0xF0, b: 0xFF };

#[test]
fn conditional_styles_of_parent_styles_apply_in_jasperreports_order() {
    for v7 in [false, true] {
        // The style's own conditional styles only.
        assert_eq!(
            filled(&template(v7, "Base")),
            vec![
                (BLACK, None, false, false, false, 9.0),
                (BLACK, None, false, false, false, 9.0),
                (RED, None, false, true, true, 7.0),
                (RED, None, false, true, false, 7.0),
                (RED, None, false, true, false, 7.0),
            ],
            "v7={v7}, Base"
        );
        // A parent's conditional styles apply, under the style's own attributes (bold) and its
        // own conditional styles (green); of two that apply, the first one declared wins (yellow).
        assert_eq!(
            filled(&template(v7, "Mid")),
            vec![
                (BLACK, None, true, false, false, 9.0),
                (BLACK, Some(YELLOW), true, false, false, 9.0),
                (RED, None, true, true, true, 7.0),
                (GREEN, Some(YELLOW), true, true, false, 7.0),
                (GREEN, Some(CYAN), true, true, false, 7.0),
            ],
            "v7={v7}, Mid"
        );
        // Two levels up: the font size of the style itself wins over its grandparent's.
        assert_eq!(
            filled(&template(v7, "Leaf")),
            vec![
                (BLACK, None, true, false, false, 12.0),
                (BLACK, Some(YELLOW), true, false, false, 12.0),
                (RED, None, true, true, true, 12.0),
                (GREEN, Some(YELLOW), true, true, false, 12.0),
                (BLUE, Some(CYAN), true, true, false, 12.0),
            ],
            "v7={v7}, Leaf"
        );
    }
}
