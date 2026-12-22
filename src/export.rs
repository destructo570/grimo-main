//! Pure export serializers for the loaded grid (current browse page or active query results).

use std::fs;
use std::io;
use std::path::Path;

use rust_xlsxwriter::{Format, Workbook};

use crate::model::{QueryResult, SqlValue};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportFormat {
    Csv,
    Json,
    Sql,
    Excel,
}

impl ExportFormat {
    pub fn extension(self) -> &'static str {
        match self {
            ExportFormat::Csv => "csv",
            ExportFormat::Json => "json",
            ExportFormat::Sql => "sql",
            ExportFormat::Excel => "xlsx",
        }
    }

    pub fn from_extension(value: &str) -> Option<Self> {
        match value {
            "csv" => Some(ExportFormat::Csv),
            "json" => Some(ExportFormat::Json),
            "sql" => Some(ExportFormat::Sql),
            "xlsx" => Some(ExportFormat::Excel),
            _ => None,
        }
    }
}

fn bytes_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(2 + bytes.len() * 2);
    out.push_str("\\x");
    for byte in bytes {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

fn hex_body(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

fn csv_field(field: &str) -> String {
    if !field.contains([',', '"', '\n', '\r']) {
        return field.to_string();
    }
    let mut out = String::with_capacity(field.len() + 2);
    out.push('"');
    for ch in field.chars() {
        if ch == '"' {
            out.push('"');
        }
        out.push(ch);
    }
    out.push('"');
    out
}

fn csv_value(value: &SqlValue) -> String {
    match value {
        SqlValue::Null => String::new(),
        SqlValue::Bool(value) => value.to_string(),
        SqlValue::Int(value) => value.to_string(),
        SqlValue::Float(value) => value.to_string(),
        SqlValue::Text(value) | SqlValue::Other(value) => value.clone(),
        SqlValue::Bytes(bytes) => bytes_hex(bytes),
    }
}

/// RFC 4180 CSV with CRLF line endings. Null and empty text both render as an empty field.
pub fn to_csv(result: &QueryResult) -> String {
    let mut out = String::new();
    let header = result
        .columns
        .iter()
        .map(|column| csv_field(&column.name))
        .collect::<Vec<_>>()
        .join(",");
    out.push_str(&header);
    out.push_str("\r\n");
    let null = SqlValue::Null;
    for row in &result.rows {
        for index in 0..result.columns.len() {
            if index > 0 {
                out.push(',');
            }
            let value = row.get(index).unwrap_or(&null);
            out.push_str(&csv_field(&csv_value(value)));
        }
        out.push_str("\r\n");
    }
    out
}

fn json_string(value: &str) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| String::from("\"\""))
}

fn json_value(value: &SqlValue) -> String {
    match value {
        SqlValue::Null => String::from("null"),
        SqlValue::Bool(value) => value.to_string(),
        SqlValue::Int(value) => value.to_string(),
        SqlValue::Float(value) => {
            serde_json::to_string(value).unwrap_or_else(|_| String::from("null"))
        }
        SqlValue::Text(value) | SqlValue::Other(value) => json_string(value),
        SqlValue::Bytes(bytes) => json_string(&bytes_hex(bytes)),
    }
}

/// Pretty JSON array of objects keyed by column name.
pub fn to_json(result: &QueryResult) -> String {
    if result.rows.is_empty() {
        return String::from("[]");
    }
    let mut out = String::from("[\n");
    let last_row = result.rows.len() - 1;
    let last_col = result.columns.len().saturating_sub(1);
    let null = SqlValue::Null;
    for (row_index, row) in result.rows.iter().enumerate() {
        out.push_str("  {\n");
        for (col_index, column) in result.columns.iter().enumerate() {
            out.push_str("    ");
            out.push_str(&json_string(&column.name));
            out.push_str(": ");
            let value = row.get(col_index).unwrap_or(&null);
            out.push_str(&json_value(value));
            if col_index != last_col {
                out.push(',');
            }
            out.push('\n');
        }
        out.push_str("  }");
        if row_index != last_row {
            out.push(',');
        }
        out.push('\n');
    }
    out.push(']');
    out
}

fn quote_ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

fn sql_value(value: &SqlValue) -> String {
    match value {
        SqlValue::Null => String::from("NULL"),
        SqlValue::Bool(value) => value.to_string(),
        SqlValue::Int(value) => value.to_string(),
        SqlValue::Float(value) => value.to_string(),
        SqlValue::Text(value) | SqlValue::Other(value) => {
            format!("'{}'", value.replace('\'', "''"))
        }
        SqlValue::Bytes(bytes) => format!("E'\\\\x{}'", hex_body(bytes)),
    }
}

/// One INSERT statement per row, against the quoted table identifier.
pub fn to_sql(result: &QueryResult, table: Option<&str>) -> String {
    let table = table
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .unwrap_or("exported_data");
    if result.columns.is_empty() || result.rows.is_empty() {
        return String::new();
    }
    let table_ident = quote_ident(table);
    let columns = result
        .columns
        .iter()
        .map(|column| quote_ident(&column.name))
        .collect::<Vec<_>>()
        .join(", ");
    let mut out = String::new();
    let null = SqlValue::Null;
    for row in &result.rows {
        let values = result
            .columns
            .iter()
            .enumerate()
            .map(|(index, _)| sql_value(row.get(index).unwrap_or(&null)))
            .collect::<Vec<_>>()
            .join(", ");
        out.push_str(&format!(
            "INSERT INTO {table_ident} ({columns}) VALUES ({values});\n"
        ));
    }
    out
}

/// Excel workbook with a bold header row; Null cells stay blank.
pub fn to_xlsx(result: &QueryResult) -> Vec<u8> {
    let mut workbook = Workbook::new();
    let worksheet = workbook.add_worksheet();
    let bold = Format::new().set_bold();
    for (col, column) in result.columns.iter().enumerate() {
        let _ = worksheet.write_string_with_format(0, col as u16, column.name.as_str(), &bold);
    }
    let null = SqlValue::Null;
    for (row_index, row) in result.rows.iter().enumerate() {
        let out_row = (row_index + 1) as u32;
        for col_index in 0..result.columns.len() {
            let out_col = col_index as u16;
            match row.get(col_index).unwrap_or(&null) {
                SqlValue::Null => {}
                SqlValue::Bool(value) => {
                    let _ = worksheet.write_boolean(out_row, out_col, *value);
                }
                SqlValue::Int(value) => {
                    let _ = worksheet.write_number(out_row, out_col, *value as f64);
                }
                SqlValue::Float(value) => {
                    let _ = worksheet.write_number(out_row, out_col, *value);
                }
                SqlValue::Text(value) | SqlValue::Other(value) => {
                    let _ = worksheet.write_string(out_row, out_col, value.as_str());
                }
                SqlValue::Bytes(bytes) => {
                    let _ = worksheet.write_string(out_row, out_col, bytes_hex(bytes));
                }
            }
        }
    }
    workbook.save_to_buffer().unwrap_or_default()
}

pub fn write_file(
    path: &Path,
    result: &QueryResult,
    format: ExportFormat,
    table: Option<&str>,
) -> io::Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    match format {
        ExportFormat::Csv => fs::write(path, to_csv(result)),
        ExportFormat::Json => fs::write(path, to_json(result)),
        ExportFormat::Sql => fs::write(path, to_sql(result, table)),
        ExportFormat::Excel => fs::write(path, to_xlsx(result)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{QueryResult, ResultColumn, SqlValue};

    fn result(columns: &[&str], rows: Vec<Vec<SqlValue>>) -> QueryResult {
        QueryResult::from_parts(
            columns
                .iter()
                .map(|name| ResultColumn {
                    name: (*name).to_string(),
                    type_name: "text".into(),
                })
                .collect(),
            rows,
            0,
            0.0,
        )
    }

    #[test]
    fn csv_quotes_commas_quotes_and_newlines_with_crlf() {
        let result = result(
            &["id", "val"],
            vec![
                vec![SqlValue::Int(1), SqlValue::Text("a,b".into())],
                vec![SqlValue::Int(2), SqlValue::Text("say \"hi\"".into())],
                vec![SqlValue::Int(3), SqlValue::Text("line1\nline2".into())],
                vec![SqlValue::Int(4), SqlValue::Null],
                vec![SqlValue::Int(5), SqlValue::Text(String::new())],
            ],
        );
        let expected = "id,val\r\n1,\"a,b\"\r\n2,\"say \"\"hi\"\"\"\r\n3,\"line1\nline2\"\r\n4,\r\n5,\r\n";
        assert_eq!(to_csv(&result), expected);
    }

    #[test]
    fn json_round_trips_typed_values() {
        let result = result(
            &["i", "f", "b", "t", "n", "bytes"],
            vec![vec![
                SqlValue::Int(1),
                SqlValue::Float(1.5),
                SqlValue::Bool(true),
                SqlValue::Text("a\"b".into()),
                SqlValue::Null,
                SqlValue::Bytes(vec![1, 2]),
            ]],
        );
        let text = to_json(&result);
        let parsed: serde_json::Value = serde_json::from_str(&text).expect("valid json");
        assert_eq!(
            parsed,
            serde_json::json!([{
                "i": 1,
                "f": 1.5,
                "b": true,
                "t": "a\"b",
                "n": null,
                "bytes": "\\x0102",
            }])
        );
    }

    #[test]
    fn sql_escapes_quotes_backslashes_bytes_and_identifiers() {
        let result = result(
            &["name"],
            vec![
                vec![SqlValue::Text("O'Brien \\ path".into())],
                vec![SqlValue::Bytes(vec![1, 2])],
                vec![SqlValue::Null],
                vec![SqlValue::Bool(true)],
            ],
        );
        let expected = r#"INSERT INTO "items" ("name") VALUES ('O''Brien \ path');
INSERT INTO "items" ("name") VALUES (E'\\x0102');
INSERT INTO "items" ("name") VALUES (NULL);
INSERT INTO "items" ("name") VALUES (true);
"#;
        assert_eq!(to_sql(&result, Some("items")), expected);
        let quoted = to_sql(
            &self::result(&["v"], vec![vec![SqlValue::Int(1)]]),
            Some("weird\"table"),
        );
        assert_eq!(
            quoted,
            "INSERT INTO \"weird\"\"table\" (\"v\") VALUES (1);\n"
        );
    }

    #[test]
    fn xlsx_starts_with_zip_signature() {
        let result = result(
            &["id", "label"],
            vec![vec![SqlValue::Int(1), SqlValue::Null]],
        );
        let bytes = to_xlsx(&result);
        assert!(!bytes.is_empty());
        assert_eq!(&bytes[..2], &[0x50, 0x4B]);
    }
}
