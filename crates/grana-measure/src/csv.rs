use std::borrow::Cow;
use std::fmt::Write as _;
use std::io::{self, Write};

use crate::Column;
use crate::Measured;

const BLOCK: usize = 4096;

const FIELD: usize = 16;

const STEPS: usize = 256;

pub fn line(fields: &[&str]) -> String {
    let mut text = String::new();
    for (index, field) in fields.iter().enumerate() {
        if index > 0 {
            text.push(',');
        }
        text.push_str(&escape(field));
    }
    text.push('\n');
    text
}

pub fn scientific(value: f64) -> String {
    crate::format::scientific(value)
}

pub(crate) fn write(
    writer: &mut impl Write,
    columns: &[Column],
    selected: &[usize],
    rows: &[u32],
    values: impl Fn(usize) -> std::sync::Arc<Vec<Measured>>,
    report: &mut dyn FnMut(usize, usize),
) -> io::Result<()> {
    assert!(
        selected.iter().all(|column| *column < columns.len())
            && selected.windows(2).all(|pair| pair[0] < pair[1]),
        "a csv selection names distinct table columns in table order"
    );
    let total = rows.len();
    let mut text = String::with_capacity(BLOCK * selected.len() * FIELD);
    for (index, column) in selected.iter().enumerate() {
        if index > 0 {
            text.push(',');
        }
        text.push_str(&escape(&columns[*column].header()));
    }
    text.push('\n');
    writer.write_all(text.as_bytes())?;
    report(0, total);
    let stride = total.div_ceil(STEPS).max(BLOCK);
    let mut reported = 0;
    let mut start = 0;
    while start < total {
        let end = (start + BLOCK).min(total);
        let block = selected
            .iter()
            .map(|column| values(*column))
            .collect::<Vec<_>>();
        text.clear();
        for row in &rows[start..end] {
            let row = *row as usize;
            for (index, column) in selected.iter().enumerate() {
                if index > 0 {
                    text.push(',');
                }
                let column = &columns[*column];
                if let Some(value) = block[index][row].present() {
                    if let Some(label) = column.label_of(value) {
                        text.push_str(&escape(label));
                    } else {
                        write!(text, "{:.*}", column.decimals() as usize, value)
                            .expect("a csv field writes into a string");
                    }
                }
            }
            text.push('\n');
        }
        writer.write_all(text.as_bytes())?;
        start = end;
        if end - reported >= stride || end == total {
            report(end, total);
            reported = end;
        }
    }
    Ok(())
}

fn escape(value: &str) -> Cow<'_, str> {
    if value.contains([',', '"', '\n']) {
        Cow::Owned(format!("\"{}\"", value.replace('"', "\"\"")))
    } else {
        Cow::Borrowed(value)
    }
}

pub fn parse(text: &str) -> Result<Vec<Vec<String>>, String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    if text.is_empty() {
        return Ok(Vec::new());
    }
    let delimiter = delimiter_of(text);
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut started = false;
    let mut chars = text.chars().peekable();
    while let Some(character) = chars.next() {
        if quoted {
            if character == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    field.push('"');
                } else {
                    quoted = false;
                }
            } else {
                field.push(character);
            }
            continue;
        }
        started = true;
        match character {
            '"' if field.is_empty() => quoted = true,
            '"' => {
                return Err(format!(
                    "row {} holds an unexpected quote inside a field",
                    rows.len() + 1
                ));
            }
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                row.push(std::mem::take(&mut field));
                rows.push(std::mem::take(&mut row));
                started = false;
            }
            '\n' => {
                row.push(std::mem::take(&mut field));
                rows.push(std::mem::take(&mut row));
                started = false;
            }
            value if value == delimiter => {
                row.push(std::mem::take(&mut field));
            }
            value => field.push(value),
        }
    }
    if quoted {
        return Err("the last row holds an unterminated quoted field".to_string());
    }
    if started {
        row.push(field);
        rows.push(row);
    }
    Ok(rows)
}

fn delimiter_of(text: &str) -> char {
    let mut comma = 0usize;
    let mut tab = 0usize;
    let mut semicolon = 0usize;
    let mut quoted = false;
    for character in text.chars() {
        match character {
            '"' => quoted = !quoted,
            '\r' | '\n' if !quoted => break,
            ',' if !quoted => comma += 1,
            '\t' if !quoted => tab += 1,
            ';' if !quoted => semicolon += 1,
            _ => {}
        }
    }
    if tab > comma && tab >= semicolon {
        '\t'
    } else if semicolon > comma && semicolon > tab {
        ';'
    } else {
        ','
    }
}

#[cfg(test)]
mod tests {
    use super::parse;

    #[test]
    fn parses_quoted_rows_and_delimiters() {
        let rows =
            parse("object,label,value\r\n1,\"a, b\",2.5\r\n2,\"say \"\"hi\"\"\",\n").unwrap();
        assert_eq!(
            rows,
            vec![
                vec!["object", "label", "value"],
                vec!["1", "a, b", "2.5"],
                vec!["2", "say \"hi\"", ""],
            ]
        );
        let tabs = parse("object\tgroup\n1\tA\n").unwrap();
        assert_eq!(tabs, vec![vec!["object", "group"], vec!["1", "A"]]);
        assert!(parse("object,value\n1,\"open\n").is_err());
    }
}
