use std::collections::HashMap;
use std::path::Path;

use grana_image::{Cell, Table, Tables};

use super::table::{self, Query, TableData, cell_text};

struct Frame<'a> {
    table: &'a Table,
    var: bool,
    rows: usize,
    index_name: String,
    columns: Vec<String>,
    index: Option<Vec<Cell>>,
    values: HashMap<String, Vec<Cell>>,
    x_values: HashMap<String, Vec<Cell>>,
    x_slots: Option<HashMap<String, usize>>,
}

impl<'a> Frame<'a> {
    fn new(table: &'a Table, var: bool) -> Self {
        let (rows, index_name, columns) = match var {
            true => (
                table.var_count(),
                table.var_index_name().to_string(),
                table.var_columns(),
            ),
            false => (
                table.row_count(),
                table.obs_index_name().to_string(),
                table.obs_columns(),
            ),
        };
        Self {
            table,
            var,
            rows,
            index_name,
            columns: columns.into_iter().map(str::to_string).collect(),
            index: None,
            values: HashMap::new(),
            x_values: HashMap::new(),
            x_slots: None,
        }
    }

    fn ensure_index(&mut self) -> Result<(), String> {
        if self.index.is_some() {
            return Ok(());
        }
        let frame = match self.var {
            true => self.table.read_var(Some(&[]), 0..self.rows),
            false => self.table.read_obs(Some(&[]), 0..self.rows),
        }
        .map_err(|error| error.to_string())?;
        self.index = Some(frame.index);
        Ok(())
    }

    fn ensure(&mut self, name: &str) -> Result<(), String> {
        if name == self.index_name {
            return self.ensure_index();
        }
        if self.values.contains_key(name) || self.x_values.contains_key(name) {
            return Ok(());
        }
        if self.columns.iter().any(|column| column == name) {
            let values = match self.var {
                true => {
                    let frame = self
                        .table
                        .read_var(Some(&[name]), 0..self.rows)
                        .map_err(|error| error.to_string())?;
                    frame
                        .column(name)
                        .ok_or_else(|| format!("the table holds no column {name}"))?
                        .to_vec()
                }
                false => self
                    .table
                    .read_obs_column(name, 0..self.rows)
                    .map_err(|error| error.to_string())?
                    .ok_or_else(|| format!("the table holds no column {name}"))?,
            };
            self.values.insert(name.to_string(), values);
            return Ok(());
        }
        if !self.var && self.table.x_shape().is_some() {
            if self.x_slots.is_none() {
                let index = self
                    .table
                    .read_var(Some(&[]), 0..self.table.var_count())
                    .map_err(|error| error.to_string())?
                    .index;
                let mut slots = HashMap::new();
                for (slot, cell) in index.iter().enumerate() {
                    if !matches!(cell, Cell::Missing) {
                        slots.entry(cell_text(cell)).or_insert(slot);
                    }
                }
                self.x_slots = Some(slots);
            }
            let slot = self
                .x_slots
                .as_ref()
                .and_then(|slots| slots.get(name))
                .copied();
            if let Some(slot) = slot {
                let matrix = self
                    .table
                    .read_x(0..self.rows, Some(&[slot]))
                    .map_err(|error| error.to_string())?
                    .ok_or_else(|| "the table holds no X matrix".to_string())?;
                let values = matrix
                    .column(0)
                    .into_iter()
                    .map(Cell::Number)
                    .collect::<Vec<_>>();
                self.x_values.insert(name.to_string(), values);
                return Ok(());
            }
        }
        Err(self.unknown(name))
    }

    fn unknown(&self, name: &str) -> String {
        match self.var {
            true => format!(
                "the table holds no column {name}; var columns: {}",
                self.columns.join(", ")
            ),
            false => format!(
                "the table holds no column {name}; obs columns: {}; X variables: {} (use --var for var columns)",
                self.columns.join(", "),
                self.table.var_count()
            ),
        }
    }

    fn cell(&self, name: &str, row: usize) -> &Cell {
        if name == self.index_name {
            return &self.index.as_ref().expect("the index was loaded")[row];
        }
        if let Some(values) = self.values.get(name) {
            return &values[row];
        }
        &self.x_values.get(name).expect("the column was loaded")[row]
    }
}

pub(crate) fn run(path: &Path, tables: Tables, query: &Query) -> Result<TableData, String> {
    let names = tables
        .tables()
        .iter()
        .map(|table| table.name.clone())
        .collect::<Vec<_>>();
    if names.is_empty() {
        return Err(format!("{} holds no SpatialData table", path.display()));
    }
    let name = query
        .table
        .as_deref()
        .ok_or_else(|| format!("name a table with --table; available: {}", names.join(", ")))?;
    let table = tables.get(name).ok_or_else(|| {
        format!(
            "{} holds no table {name}; available: {}",
            path.display(),
            names.join(", ")
        )
    })?;
    let mut frame = Frame::new(table, query.var);
    let grouped = query.group_by.is_some() || !query.aggregates.is_empty();
    let output_columns = match (grouped, &query.columns) {
        (true, _) => None,
        (false, Some(columns)) => Some(columns.clone()),
        (false, None) => Some(
            std::iter::once(frame.index_name.clone())
                .chain(frame.columns.iter().cloned())
                .collect::<Vec<_>>(),
        ),
    };
    let mut needed = Vec::new();
    let mut add = |name: &str| {
        if name != frame.index_name && !needed.iter().any(|held: &String| held == name) {
            needed.push(name.to_string());
        }
    };
    if let Some(columns) = &output_columns {
        for column in columns {
            add(column);
        }
    }
    for raw in &query.filters {
        add(table::filter_column(raw)?);
    }
    if let Some(name) = &query.group_by {
        add(name);
    }
    for raw in &query.aggregates {
        if let Some(column) = table::aggregate_column(raw)? {
            add(column);
        }
    }
    if let Some(raw) = &query.sort {
        add(table::sort_column(raw));
    }
    frame.ensure_index()?;
    for column in &needed {
        frame.ensure(column)?;
    }
    let columns = std::iter::once(frame.index_name.clone())
        .chain(needed.iter().cloned())
        .collect::<Vec<_>>();
    let mut rows = Vec::with_capacity(frame.rows);
    for row in 0..frame.rows {
        let mut values = Vec::with_capacity(columns.len());
        for column in &columns {
            values.push(cell_text(frame.cell(column, row)));
        }
        rows.push(values);
    }
    let effective = Query {
        table: query.table.clone(),
        filters: query.filters.clone(),
        columns: output_columns,
        group_by: query.group_by.clone(),
        aggregates: query.aggregates.clone(),
        sort: query.sort.clone(),
        limit: query.limit,
        var: query.var,
    };
    table::execute(TableData { columns, rows }, &effective)
}
