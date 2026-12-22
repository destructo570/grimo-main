//! CSV preview, reading, and column mapping for the import wizard.

use std::path::Path;

use crate::model::SqlValue;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CsvPreview {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<Option<String>>>,
    pub total_data_rows: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ColumnMapping {
    pub csv_column: String,
    pub target_column: Option<String>,
}

fn build_reader(
    path: &Path,
    delimiter: Option<u8>,
) -> Result<csv::Reader<std::fs::File>, String> {
    let mut builder = csv::ReaderBuilder::new();
    builder
        .delimiter(delimiter.unwrap_or(b','))
        .has_headers(true);
    builder
        .from_path(path)
        .map_err(|err| format!("could not open {}: {err}", path.display()))
}

fn field_to_option(field: &str) -> Option<String> {
    if field.is_empty() {
        None
    } else {
        Some(field.to_string())
    }
}

fn record_to_row(record: &csv::StringRecord) -> Vec<Option<String>> {
    record.iter().map(field_to_option).collect()
}

pub fn read_csv(path: &Path, delimiter: Option<u8>) -> Result<CsvPreview, String> {
    let mut reader = build_reader(path, delimiter)?;
    let headers = reader
        .headers()
        .map_err(|err| format!("could not read header of {}: {err}", path.display()))?;
    let columns: Vec<String> = headers.iter().map(str::to_string).collect();
    if columns.is_empty() {
        return Err(format!("{} has no header row", path.display()));
    }
    let mut rows = Vec::new();
    let mut total_data_rows = 0usize;
    for record in reader.records() {
        let record =
            record.map_err(|err| format!("could not read row in {}: {err}", path.display()))?;
        total_data_rows += 1;
        if rows.len() < 5 {
            rows.push(record_to_row(&record));
        }
    }
    Ok(CsvPreview {
        columns,
        rows,
        total_data_rows,
    })
}

pub fn csv_rows(
    path: &Path,
    delimiter: Option<u8>,
) -> Result<Vec<Vec<Option<String>>>, String> {
    let mut reader = build_reader(path, delimiter)?;
    reader
        .headers()
        .map_err(|err| format!("could not read header of {}: {err}", path.display()))?;
    let mut rows = Vec::new();
    for record in reader.records() {
        let record =
            record.map_err(|err| format!("could not read row in {}: {err}", path.display()))?;
        rows.push(record_to_row(&record));
    }
    Ok(rows)
}

pub fn to_sql_values(row: &[Option<String>]) -> Vec<SqlValue> {
    row.iter()
        .map(|value| match value {
            Some(text) => SqlValue::Text(text.clone()),
            None => SqlValue::Null,
        })
        .collect()
}

pub fn map_columns(csv_columns: &[String], table_columns: &[String]) -> Vec<ColumnMapping> {
    csv_columns
        .iter()
        .map(|csv_column| {
            let target_column = table_columns
                .iter()
                .find(|column| column.eq_ignore_ascii_case(csv_column))
                .cloned();
            ColumnMapping {
                csv_column: csv_column.clone(),
                target_column,
            }
        })
        .collect()
}

/// Converts a text CSV value into the SqlValue the target column type expects.
pub fn coerce_value(value: SqlValue, data_type: &str) -> SqlValue {
    let SqlValue::Text(text) = &value else {
        return value;
    };
    let normalized = data_type.trim().to_ascii_lowercase();
    match normalized.as_str() {
        "smallint" | "integer" | "bigint" | "int2" | "int4" | "int8" => {
            if let Ok(parsed) = text.trim().parse::<i64>() {
                return SqlValue::Int(parsed);
            }
        }
        "real" | "double precision" | "float4" | "float8" => {
            if let Ok(parsed) = text.trim().parse::<f64>() {
                return SqlValue::Float(parsed);
            }
        }
        "boolean" | "bool" => match text.trim().to_ascii_lowercase().as_str() {
            "true" | "t" | "1" => return SqlValue::Bool(true),
            "false" | "f" | "0" => return SqlValue::Bool(false),
            _ => {}
        },
        _ => {}
    }
    value
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;

    fn temp_csv(name: &str, content: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "grimo-import-test-{}-{name}.csv",
            std::process::id()
        ));
        fs::write(&path, content).expect("write temp csv");
        path
    }

    #[test]
    fn parses_quoted_fields_with_commas_quotes_and_newlines() {
        let path = temp_csv(
            "quoted",
            "id,label,note\n1,\"hello, world\",\"say \"\"hi\"\"\"\n2,\"line1\nline2\",\n",
        );
        let preview = read_csv(&path, None).expect("read quoted csv");
        assert_eq!(preview.columns, vec!["id", "label", "note"]);
        assert_eq!(preview.total_data_rows, 2);
        assert_eq!(
            preview.rows,
            vec![
                vec![
                    Some("1".into()),
                    Some("hello, world".into()),
                    Some("say \"hi\"".into()),
                ],
                vec![Some("2".into()), Some("line1\nline2".into()), None],
            ]
        );
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn parses_semicolon_delimited_file() {
        let path = temp_csv("semicolon", "id;label\n1;alpha\n2;\"a;b\"\n");
        let preview = read_csv(&path, Some(b';')).expect("read semicolon csv");
        assert_eq!(preview.columns, vec!["id", "label"]);
        assert_eq!(preview.total_data_rows, 2);
        assert_eq!(
            preview.rows,
            vec![
                vec![Some("1".into()), Some("alpha".into())],
                vec![Some("2".into()), Some("a;b".into())],
            ]
        );
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn parses_tab_delimited_file() {
        let path = temp_csv("tab", "id\tlabel\n1\talpha\n2\tbeta\n");
        let preview = read_csv(&path, Some(b'\t')).expect("read tab csv");
        assert_eq!(preview.columns, vec!["id", "label"]);
        assert_eq!(preview.total_data_rows, 2);
        assert_eq!(
            preview.rows,
            vec![
                vec![Some("1".into()), Some("alpha".into())],
                vec![Some("2".into()), Some("beta".into())],
            ]
        );
        let rows = csv_rows(&path, Some(b'\t')).expect("read all tab rows");
        assert_eq!(rows.len(), 2);
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn empty_field_is_null_and_missing_column_is_dropped() {
        let path = temp_csv("empty-missing", "ID,Label,extra\n1,,\n");
        let preview = read_csv(&path, None).expect("read empty field csv");
        assert_eq!(
            preview.rows,
            vec![vec![
                Some("1".into()),
                None,
                None
            ]]
        );
        let rows = csv_rows(&path, None).expect("read rows");
        assert_eq!(
            to_sql_values(&rows[0]),
            vec![SqlValue::Text("1".into()), SqlValue::Null, SqlValue::Null]
        );
        let table_columns = vec!["id".to_string(), "label".to_string(), "note".to_string()];
        let mapping = map_columns(&preview.columns, &table_columns);
        assert_eq!(
            mapping,
            vec![
                ColumnMapping {
                    csv_column: "ID".into(),
                    target_column: Some("id".into()),
                },
                ColumnMapping {
                    csv_column: "Label".into(),
                    target_column: Some("label".into()),
                },
                ColumnMapping {
                    csv_column: "extra".into(),
                    target_column: None,
                },
            ]
        );
        let mapped_columns: Vec<String> = mapping
            .iter()
            .filter_map(|entry| entry.target_column.clone())
            .collect();
        assert_eq!(mapped_columns, vec!["id", "label"]);
        assert_eq!(
            to_sql_values(&[Some("42".into()), None]),
            vec![SqlValue::Text("42".into()), SqlValue::Null]
        );
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn counts_twelve_row_file_and_keeps_first_five() {
        let mut content = String::from("id,value\n");
        for index in 0..12 {
            content.push_str(&format!("{index},v{index}\n"));
        }
        let path = temp_csv("twelve", &content);
        let preview = read_csv(&path, None).expect("read twelve rows");
        assert_eq!(preview.total_data_rows, 12);
        assert_eq!(preview.rows.len(), 5);
        assert_eq!(preview.rows[0][0], Some("0".into()));
        assert_eq!(preview.rows[4][0], Some("4".into()));
        assert_eq!(preview.columns, vec!["id", "value"]);
        let _ = fs::remove_file(&path);
    }
}
