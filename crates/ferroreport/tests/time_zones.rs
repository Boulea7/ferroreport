//! `REPORT_TIME_ZONE`: dates written in the report's time zone, its names in the report's
//! locale, as Java 21 writes them (tests/data/time_zones.tsv, made by tools/zones/ZoneCases.java).

use ferroreport::{Format, Renderer};
use serde_json::json;

const DATA: &str = include_str!("data/time_zones.tsv");

/// The patterns of ZoneCases.PATTERNS, one text field each.
const PATTERNS: [&str; 9] = ["yyyy-MM-dd HH:mm:ss z", "zzzz", "Z", "X", "XX", "XXX", "full", "long", "hide,long"];

fn template(patterns: &[&str], expression: &str) -> String {
    let fields: String = patterns
        .iter()
        .enumerate()
        .map(|(i, p)| {
            format!(
                r#"<textField pattern="{p}"><reportElement x="0" y="{}" width="555" height="20"/><textFieldExpression><![CDATA[{expression}]]></textFieldExpression></textField>"#,
                i * 20
            )
        })
        .collect();
    format!(
        r#"<jasperReport name="zones" pageWidth="595" pageHeight="842" columnWidth="555" leftMargin="20" rightMargin="20" topMargin="20" bottomMargin="20">
  <field name="when" class="java.util.Date"/>
  <detail><band height="{}">{fields}</band></detail>
</jasperReport>"#,
        patterns.len() * 20
    )
}

fn render(template: &str, tag: &str, rows: serde_json::Value, params: serde_json::Value) -> Vec<String> {
    let csv = Renderer::new().locale(tag).render_json_as(template, &rows, &params, Format::Csv).unwrap();
    String::from_utf8(csv).unwrap().lines().map(|l| l.trim_matches('"').to_string()).collect()
}

/// Instants (milliseconds since 1970 in the rows) written in each zone and locale.
#[test]
fn instants_are_written_in_the_report_time_zone() {
    let template = template(&PATTERNS, "$F{when}");
    let mut cases = std::collections::BTreeMap::<(&str, &str), Vec<Vec<&str>>>::new();
    for line in DATA.lines().filter(|l| l.starts_with("I\t")) {
        let cols: Vec<&str> = line.split('\t').collect();
        cases.entry((cols[1], cols[2])).or_default().push(cols[3..].to_vec());
    }
    assert!(cases.len() > 300);
    for ((zone, tag), rows) in cases {
        let data: Vec<_> = rows.iter().map(|r| json!({ "when": r[0].parse::<i64>().unwrap() })).collect();
        let got = render(&template, tag, json!(data), json!({ "REPORT_TIME_ZONE": zone }));
        let want: Vec<&str> = rows.iter().flat_map(|r| r[2..].iter().copied()).collect();
        assert_eq!(got, want, "{zone} {tag}");
    }
}

/// Dates in the rows are times on the report's clock, as written; a time the clock skips is
/// written as Java writes it, a time it repeats is standard time.
#[test]
fn dates_in_the_rows_are_on_the_report_clock() {
    let template = template(&["yyyy-MM-dd HH:mm:ss z Z"], "$F{when}");
    let mut cases = std::collections::BTreeMap::<&str, Vec<(&str, &str)>>::new();
    for line in DATA.lines().filter(|l| l.starts_with("L\t")) {
        let cols: Vec<&str> = line.split('\t').collect();
        cases.entry(cols[1]).or_default().push((cols[2], cols[3]));
    }
    for (zone, rows) in cases {
        let data: Vec<_> = rows.iter().map(|(when, _)| json!({ "when": when })).collect();
        let got = render(&template, "en_US", json!(data), json!({ "REPORT_TIME_ZONE": zone }));
        let want: Vec<&str> = rows.iter().map(|(_, text)| *text).collect();
        assert_eq!(got, want, "{zone}");
    }
}

/// `new Date()`, `new Date(long)`, `getTime()` and `Date.toString()` in a time zone, and the
/// zone handed to subreports' parameters. Java 21: `TimeZone.setDefault` and REPORT_TIME_ZONE
/// America/Santo_Domingo, `new Date(1772719629000L)` (2026-03-05T14:07:09Z).
#[test]
fn instants_in_expressions() {
    let template = r#"<jasperReport name="t" pageWidth="595" pageHeight="842" columnWidth="555" leftMargin="20" rightMargin="20" topMargin="20" bottomMargin="20" whenNoDataType="AllSectionsNoDetail">
  <title><band height="100">
    <textField pattern="yyyy-MM-dd HH:mm z"><reportElement x="0" y="0" width="555" height="20"/><textFieldExpression><![CDATA[new java.util.Date(1772719629000L)]]></textFieldExpression></textField>
    <textField><reportElement x="0" y="20" width="555" height="20"/><textFieldExpression><![CDATA[new java.util.Date(1772719629000L).getTime()]]></textFieldExpression></textField>
    <textField><reportElement x="0" y="40" width="555" height="20"/><textFieldExpression><![CDATA[new java.util.Date(1772719629000L).toString()]]></textFieldExpression></textField>
    <textField pattern="HH:mm"><reportElement x="0" y="60" width="555" height="20"/><textFieldExpression><![CDATA[new java.util.Date()]]></textFieldExpression></textField>
    <textField><reportElement x="0" y="80" width="555" height="20"/><textFieldExpression><![CDATA[$P{REPORT_TIME_ZONE}]]></textFieldExpression></textField>
  </band></title>
</jasperReport>"#;
    let now = chrono::NaiveDate::from_ymd_opt(2026, 7, 1).unwrap().and_hms_opt(12, 0, 0).unwrap();
    let csv = |r: Renderer, params| {
        let out = r.now(now).render_json_as(template, &json!([]), &params, Format::Csv).unwrap();
        String::from_utf8(out).unwrap().lines().map(str::to_string).collect::<Vec<_>>()
    };
    let santo_domingo =
        ["2026-03-05 10:07 AST", "1772719629000", "Thu Mar 05 10:07:09 AST 2026", "08:00", "America/Santo_Domingo"];
    assert_eq!(csv(Renderer::new(), json!({ "REPORT_TIME_ZONE": "America/Santo_Domingo" })), santo_domingo);
    assert_eq!(csv(Renderer::new().time_zone("America/Santo_Domingo"), json!({})), santo_domingo);
    // The parameter wins over the renderer's zone.
    assert_eq!(
        csv(Renderer::new().time_zone("Asia/Tokyo"), json!({ "REPORT_TIME_ZONE": "America/Santo_Domingo" })),
        santo_domingo
    );
    // UTC, the default, as before.
    assert_eq!(
        csv(Renderer::new(), json!({})),
        ["2026-03-05 14:07 UTC", "1772719629000", "Thu Mar 05 14:07:09 UTC 2026", "12:00", "UTC"]
    );
}

#[test]
fn report_time_zone_get_id() {
    let report = template(&[""], "$P{REPORT_TIME_ZONE}.getID()");
    for (zone, expected) in [
        (" America/Santo_Domingo ", "America/Santo_Domingo"),
        ("UTC", "UTC"),
        ("PST", "PST"),
        ("EST", "EST"),
        ("GMT-04:00", "GMT-04:00"),
        ("GMT+5:30", "GMT+05:30"),
        ("GMT+0530", "GMT+05:30"),
        ("GMT-00:00", "GMT-00:00"),
        ("GMT+0", "GMT+00:00"),
        ("GMT-0", "GMT-00:00"),
    ] {
        assert_eq!(render(&report, "en_US", json!([{}]), json!({ "REPORT_TIME_ZONE": zone })), [expected], "{zone}");
    }
    let groovy = report.replace("<jasperReport ", r#"<jasperReport language="groovy" "#);
    assert_eq!(render(&groovy, "en_US", json!([{}]), json!({})), ["UTC"]);
}

#[test]
fn an_unknown_zone_is_an_error() {
    let template = template(&["z"], "$F{when}");
    let err = Renderer::new()
        .render_json_as(&template, &json!([]), &json!({ "REPORT_TIME_ZONE": "Mars/Olympus" }), Format::Csv)
        .unwrap_err();
    assert!(err.to_string().contains("unknown time zone `Mars/Olympus`"), "{err}");
}

/// `net.sf.jasperreports.default.timezone`: the zone a report fills in when it is given no
/// REPORT_TIME_ZONE, from the template or a jasperreports.properties among the resources, over
/// the renderer's zone (the machine's in JasperReports). Java 21, JasperReports 6.20.6 and
/// 7.1.1 (JRFillDataset.defaultTimeZone): `new Date(1768473000000L)` (2026-01-15T10:30:00Z).
#[test]
fn the_default_time_zone_property() {
    let template = |property: Option<&str>| {
        let property = property
            .map(|v| format!(r#"<property name="net.sf.jasperreports.default.timezone" value="{v}"/>"#))
            .unwrap_or_default();
        format!(
            r#"<jasperReport name="t" pageWidth="595" pageHeight="842" columnWidth="555" leftMargin="20" rightMargin="20" topMargin="20" bottomMargin="20" whenNoDataType="AllSectionsNoDetail">
  {property}
  <title><band height="40">
    <textField pattern="yyyy-MM-dd HH:mm zzzz Z"><reportElement x="0" y="0" width="555" height="20"/><textFieldExpression><![CDATA[new java.util.Date(1768473000000L)]]></textFieldExpression></textField>
    <textField><reportElement x="0" y="20" width="555" height="20"/><textFieldExpression><![CDATA[$P{{REPORT_TIME_ZONE}}]]></textFieldExpression></textField>
  </band></title>
</jasperReport>"#
        )
    };
    let csv = |mut r: Renderer, template: &str, params| {
        let out = r.render_json_as(template, &json!([]), &params, Format::Csv).unwrap();
        String::from_utf8(out).unwrap().lines().map(str::to_string).collect::<Vec<_>>()
    };
    let santo_domingo = ["2026-01-15 06:30 Atlantic Standard Time -0400", "America/Santo_Domingo"];
    let tokyo = ["2026-01-15 19:30 Japan Standard Time +0900", "Asia/Tokyo"];
    let madrid = ["2026-01-15 11:30 Central European Standard Time +0100", "Europe/Madrid"];
    let kolkata = ["2026-01-15 16:00 India Standard Time +0530", "Asia/Kolkata"];
    let with = template(Some("America/Santo_Domingo"));
    assert_eq!(csv(Renderer::new(), &with, json!({})), santo_domingo);
    // Over the renderer's zone (--time-zone), under REPORT_TIME_ZONE.
    assert_eq!(csv(Renderer::new().time_zone("Europe/Madrid"), &with, json!({})), santo_domingo);
    assert_eq!(csv(Renderer::new().time_zone("Europe/Madrid"), &with, json!({ "REPORT_TIME_ZONE": "Asia/Tokyo" })), tokyo);
    // Empty, it names none.
    assert_eq!(csv(Renderer::new().time_zone("Europe/Madrid"), &template(Some("")), json!({})), madrid);
    // From jasperreports.properties among the resources, unless the template has the property.
    let dir = std::env::temp_dir().join(format!("ferroreport-default-zone-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("jasperreports.properties"), "net.sf.jasperreports.default.timezone=Asia/Kolkata\n").unwrap();
    let resources = || Renderer::new().time_zone("Europe/Madrid").resource_dir(&dir);
    assert_eq!(csv(resources(), &template(None), json!({})), kolkata);
    assert_eq!(csv(resources(), &with, json!({})), santo_domingo);
    assert_eq!(csv(resources(), &template(Some("")), json!({})), madrid);
    std::fs::remove_dir_all(&dir).unwrap();
    // A zone Java does not know is GMT.
    let unknown = template(Some("Mars/Olympus"));
    assert_eq!(csv(Renderer::new(), &unknown, json!({})), ["2026-01-15 10:30 Greenwich Mean Time +0000", "GMT"]);
    let report = ferroreport::parse(&unknown).unwrap();
    assert!(report.warnings.iter().any(|w| w.contains("unknown time zone `Mars/Olympus`")), "{:?}", report.warnings);
}
