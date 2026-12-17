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
