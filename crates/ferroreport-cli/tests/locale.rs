use std::process::Command;

#[test]
fn report_locale_parameter_overrides_the_cli_locale() {
    let dir = std::env::temp_dir().join(format!("ferroreport-locale-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let template = dir.join("report.jrxml");
    let params = dir.join("params.json");
    let out = dir.join("report.csv");
    std::fs::write(&template, r##"<jasperReport name="locale" pageWidth="300" pageHeight="100" columnWidth="300" leftMargin="0" rightMargin="0" topMargin="0" bottomMargin="0" whenNoDataType="AllSectionsNoDetail">
      <title><band height="40">
        <textField pattern="#,##0.00"><reportElement x="0" y="0" width="300" height="20"/><textFieldExpression>1234.5</textFieldExpression></textField>
        <textField pattern="MMMM"><reportElement x="0" y="20" width="300" height="20"/><textFieldExpression>new java.util.Date(0L)</textFieldExpression></textField>
      </band></title>
    </jasperReport>"##).unwrap();
    std::fs::write(&params, r#"{"REPORT_LOCALE":"de_DE"}"#).unwrap();
    for locale in [None, Some("fr_FR")] {
        let mut command = Command::new(env!("CARGO_BIN_EXE_ferroreport"));
        command.arg("render").arg(&template).arg("-p").arg(&params).arg("-o").arg(&out).arg("-q");
        if let Some(locale) = locale {
            command.args(["--locale", locale]);
        }
        let result = command.output().unwrap();
        assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
        assert_eq!(std::fs::read_to_string(&out).unwrap(), "\"1.234,50\"\nJanuar\n");
    }
    std::fs::remove_dir_all(dir).unwrap();
}
