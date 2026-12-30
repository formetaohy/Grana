use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::path::Path;

use grana_pipeline::read_run;

pub struct Query {
    pub table: Option<String>,
    pub filters: Vec<String>,
    pub columns: Option<Vec<String>>,
    pub group_by: Option<String>,
    pub aggregates: Vec<String>,
    pub sort: Option<String>,
    pub limit: Option<usize>,
    pub var: bool,
}

pub struct TableData {
    pub(crate) columns: Vec<String>,
    pub(crate) rows: Vec<Vec<String>>,
}

impl TableData {
    pub fn load(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path)
            .map_err(|error| format!("failed to read {}: {error}", path.display()))?;
        let parsed = grana_measure::csv::parse(&text)
            .map_err(|error| format!("failed to parse {}: {error}", path.display()))?;
        let mut rows = parsed.into_iter();
        let columns = rows
            .next()
            .ok_or_else(|| format!("the table {} is empty", path.display()))?;
        let mut data = Vec::new();
        for (index, row) in rows.enumerate() {
            if row.len() != columns.len() {
                return Err(format!(
                    "{} row {} holds {} fields where the header holds {}",
                    path.display(),
                    index + 2,
                    row.len(),
                    columns.len()
                ));
            }
            data.push(row);
        }
        Ok(Self {
            columns,
            rows: data,
        })
    }

    pub fn columns(&self) -> &[String] {
        &self.columns
    }

    pub fn rows(&self) -> &[Vec<String>] {
        &self.rows
    }

    pub fn to_csv(&self) -> String {
        let mut text = String::new();
        let header = self.columns.iter().map(String::as_str).collect::<Vec<_>>();
        text.push_str(&grana_measure::csv::line(&header));
        for row in &self.rows {
            let fields = row.iter().map(String::as_str).collect::<Vec<_>>();
            text.push_str(&grana_measure::csv::line(&fields));
        }
        text
    }
}

fn spatial_tables(path: &Path) -> Result<Option<grana_image::Tables>, String> {
    grana_image::spatial_tables(&grana_image::Source::file(path.to_path_buf()))
        .map_err(|error| error.to_string())
}

fn spatial_names(tables: &grana_image::Tables) -> Vec<String> {
    tables
        .tables()
        .iter()
        .map(|table| table.name.clone())
        .collect()
}

pub(crate) fn cell_text(cell: &grana_image::Cell) -> String {
    match cell {
        grana_image::Cell::Number(value) => grana_measure::format::significant(*value, 9),
        grana_image::Cell::Text(text) => text.clone(),
        grana_image::Cell::Missing => String::new(),
    }
}

fn spatial_table(table: &grana_image::Table) -> Result<TableData, String> {
    let frame = table
        .read_obs(None, 0..table.row_count())
        .map_err(|error| error.to_string())?;
    let mut columns = Vec::with_capacity(frame.columns.len() + 1);
    columns.push(frame.index_name.clone());
    columns.extend(frame.columns.iter().map(|(name, _)| name.clone()));
    let mut rows = Vec::with_capacity(frame.rows());
    for index in 0..frame.rows() {
        let mut row = Vec::with_capacity(columns.len());
        row.push(cell_text(&frame.index[index]));
        row.extend(
            frame
                .columns
                .iter()
                .map(|(_, values)| cell_text(&values[index])),
        );
        rows.push(row);
    }
    Ok(TableData { columns, rows })
}

fn spatial_names_or_empty(
    path: &Path,
    tables: &grana_image::Tables,
) -> Result<Vec<String>, String> {
    let names = spatial_names(tables);
    if names.is_empty() {
        return Err(format!("{} holds no SpatialData table", path.display()));
    }
    Ok(names)
}

fn choose_spatial(
    path: &Path,
    tables: grana_image::Tables,
    table: Option<&str>,
    input: &str,
) -> Result<TableData, String> {
    let names = spatial_names_or_empty(path, &tables)?;
    let name = table.ok_or_else(|| missing_table(input))?;
    let found = tables.get(name).ok_or_else(|| {
        format!(
            "{} holds no table {name}; available: {}",
            path.display(),
            names.join(", ")
        )
    })?;
    spatial_table(found)
}

pub(crate) fn tables(input: &str) -> Result<Vec<String>, String> {
    let path = Path::new(input);
    if path.is_file() {
        if let Some(tables) = spatial_tables(path)? {
            return spatial_names_or_empty(path, &tables);
        }
        return path
            .file_name()
            .map(|name| vec![name.to_string_lossy().into_owned()])
            .ok_or_else(|| format!("{} names no table", path.display()));
    }
    if !path.is_dir() {
        return Err(format!("{} is not a folder or csv table", path.display()));
    }
    if let Some(tables) = spatial_tables(path)? {
        return spatial_names_or_empty(path, &tables);
    }
    let mut names = Vec::new();
    let run_dir = path.join("run.toml").is_file();
    if run_dir {
        let run = read_run(path)
            .map_err(|fault| fault.to_string())?
            .ok_or_else(|| format!("{} holds no run record", path.display()))?;
        for dataset in run.datasets() {
            collect_csv(&path.join(dataset.folder()), &mut names);
        }
    }
    collect_csv(path, &mut names);
    names.sort();
    names.dedup();
    if names.is_empty() {
        return Err(format!("{} holds no csv table", path.display()));
    }
    Ok(names)
}

fn collect_csv(folder: &Path, names: &mut Vec<String>) {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_file()
            && path
                .extension()
                .and_then(|extension| extension.to_str())
                .is_some_and(|extension| extension.eq_ignore_ascii_case("csv"))
        {
            names.push(entry.file_name().to_string_lossy().into_owned());
        }
    }
}

fn with_csv(name: &str) -> String {
    if name.to_ascii_lowercase().ends_with(".csv") {
        name.to_string()
    } else {
        format!("{name}.csv")
    }
}

fn load(input: &str, table: Option<&str>) -> Result<TableData, String> {
    let path = Path::new(input);
    if path.is_file() {
        if let Some(tables) = spatial_tables(path)? {
            return choose_spatial(path, tables, table, input);
        }
        return TableData::load(path);
    }
    if !path.is_dir() {
        return Err(format!(
            "{} is not a csv table, result folder, batch output folder or SpatialData store",
            path.display()
        ));
    }
    if let Some(tables) = spatial_tables(path)? {
        return choose_spatial(path, tables, table, input);
    }
    if path.join("run.toml").is_file() {
        let name = table.ok_or_else(|| missing_table(input))?;
        let file = with_csv(name);
        let direct = path.join(&file);
        if direct.is_file() {
            return TableData::load(&direct);
        }
        return aggregate(path, &file, input);
    }
    if path.join("result.toml").is_file() {
        let name = table.ok_or_else(|| missing_table(input))?;
        let file = path.join(with_csv(name));
        if !file.is_file() {
            return Err(format!(
                "{} holds no table {name}; available: {}",
                path.display(),
                tables(input)?.join(", ")
            ));
        }
        return TableData::load(&file);
    }
    Err(format!(
        "{} holds neither a run record nor a result record",
        path.display()
    ))
}

fn missing_table(input: &str) -> String {
    match tables(input) {
        Ok(names) => format!("name a table with --table; available: {}", names.join(", ")),
        Err(detail) => detail,
    }
}

fn aggregate(folder: &Path, file: &str, input: &str) -> Result<TableData, String> {
    let run = read_run(folder)
        .map_err(|fault| fault.to_string())?
        .ok_or_else(|| format!("{} holds no run record", folder.display()))?;
    let mapped = run
        .datasets()
        .iter()
        .any(|dataset| dataset.well().is_some());
    let mut combined: Option<TableData> = None;
    let mut width = 2usize;
    for dataset in run.datasets() {
        let path = folder.join(dataset.folder()).join(file);
        if !path.is_file() {
            continue;
        }
        let table = TableData::load(&path)?;
        let prefix = dataset_prefix(dataset, mapped);
        match combined.as_mut() {
            None => {
                let mut columns = if mapped {
                    vec![
                        "dataset".to_string(),
                        "group".to_string(),
                        "plate".to_string(),
                        "well".to_string(),
                        "row".to_string(),
                        "column".to_string(),
                        "field".to_string(),
                    ]
                } else {
                    vec!["dataset".to_string(), "group".to_string()]
                };
                width = columns.len();
                columns.extend(table.columns.iter().cloned());
                let rows = table
                    .rows
                    .into_iter()
                    .map(|row| {
                        let mut prefixed = prefix.clone();
                        prefixed.extend(row);
                        prefixed
                    })
                    .collect();
                combined = Some(TableData { columns, rows });
            }
            Some(combined) => {
                if table.columns != combined.columns[width..] {
                    return Err(format!(
                        "{} carries another header than the earlier datasets",
                        path.display()
                    ));
                }
                for row in table.rows {
                    let mut prefixed = prefix.clone();
                    prefixed.extend(row);
                    combined.rows.push(prefixed);
                }
            }
        }
    }
    combined.ok_or_else(|| {
        format!(
            "{} holds no dataset table {file}; available: {}",
            folder.display(),
            tables(input)
                .map(|names| names.join(", "))
                .unwrap_or_default()
        )
    })
}

fn dataset_prefix(dataset: &grana_pipeline::RunDataset, mapped: bool) -> Vec<String> {
    let mut prefix = vec![dataset.title().to_string(), dataset.group().to_string()];
    if mapped {
        let plate = if dataset.well().is_some() {
            dataset.group().to_string()
        } else {
            String::new()
        };
        prefix.push(plate);
        match dataset.well() {
            Some(well) => {
                prefix.push(well.label().to_string());
                prefix.push(well.row().to_string());
                prefix.push(well.column().to_string());
                prefix.push(well.field().to_string());
            }
            None => prefix.extend(std::iter::repeat_n(String::new(), 4)),
        }
    }
    prefix
}

pub(crate) fn run(input: &str, query: &Query) -> Result<TableData, String> {
    if query.limit == Some(0) {
        return Err("--limit counts at least one row".to_string());
    }
    let path = Path::new(input);
    if (path.is_file() || path.is_dir())
        && let Some(tables) = spatial_tables(path)?
    {
        return super::spatial::run(path, tables, query);
    }
    if query.var {
        return Err(format!("{} holds no SpatialData table", input));
    }
    let table = load(input, query.table.as_deref())?;
    execute(table, query)
}

pub(crate) fn execute(table: TableData, query: &Query) -> Result<TableData, String> {
    let TableData {
        mut columns,
        mut rows,
    } = table;
    for raw in &query.filters {
        let filter = Filter::parse(raw, &columns)?;
        rows.retain(|row| filter.matches(row));
    }
    let grouped = query.group_by.is_some() || !query.aggregates.is_empty();
    if grouped {
        if query.columns.is_some() {
            return Err("--columns cannot be combined with --group-by or --agg".to_string());
        }
        let (header, grouped_rows) = group(&columns, &rows, query)?;
        columns = header;
        rows = grouped_rows;
    }
    if let Some(raw) = &query.sort {
        sort_rows(&columns, &mut rows, raw)?;
    }
    if !grouped && let Some(selected) = &query.columns {
        let indices = selected
            .iter()
            .map(|name| {
                columns
                    .iter()
                    .position(|column| column == name)
                    .ok_or_else(|| format!("the table holds no column {name}"))
            })
            .collect::<Result<Vec<_>, _>>()?;
        columns = selected.clone();
        rows = rows
            .into_iter()
            .map(|row| indices.iter().map(|index| row[*index].clone()).collect())
            .collect();
    }
    if let Some(limit) = query.limit {
        rows.truncate(limit);
    }
    Ok(TableData { columns, rows })
}

#[derive(Clone, Copy)]
enum Operator {
    Equal,
    NotEqual,
    Greater,
    GreaterEqual,
    Less,
    LessEqual,
    Contains,
}

struct Filter {
    column: usize,
    operator: Operator,
    text: String,
    numeric: Option<f64>,
}

impl Filter {
    fn parse(raw: &str, columns: &[String]) -> Result<Self, String> {
        let (column, operator, value) = split_filter(raw)
            .ok_or_else(|| format!("`{raw}` is not a column comparison such as diameter_um>2"))?;
        let column = column.trim();
        let index = columns
            .iter()
            .position(|candidate| candidate == column)
            .ok_or_else(|| format!("the table holds no column {column}"))?;
        let text = value.trim().to_string();
        let numeric = match operator {
            Operator::Greater | Operator::GreaterEqual | Operator::Less | Operator::LessEqual => {
                Some(
                    text.parse::<f64>()
                        .map_err(|_| format!("the comparison `{raw}` needs a numeric value"))?,
                )
            }
            Operator::Equal | Operator::NotEqual => text.parse::<f64>().ok(),
            Operator::Contains => None,
        };
        Ok(Self {
            column: index,
            operator,
            text,
            numeric,
        })
    }

    fn matches(&self, row: &[String]) -> bool {
        let cell = &row[self.column];
        match self.operator {
            Operator::Equal => match self.numeric {
                Some(value) => cell.trim().parse::<f64>().is_ok_and(|held| held == value),
                None => cell == &self.text,
            },
            Operator::NotEqual => match self.numeric {
                Some(value) => !cell.trim().parse::<f64>().is_ok_and(|held| held == value),
                None => cell != &self.text,
            },
            Operator::Greater | Operator::GreaterEqual | Operator::Less | Operator::LessEqual => {
                let value = self.numeric.expect("a comparison filter holds its number");
                let Ok(held) = cell.trim().parse::<f64>() else {
                    return false;
                };
                match self.operator {
                    Operator::Greater => held > value,
                    Operator::GreaterEqual => held >= value,
                    Operator::Less => held < value,
                    Operator::LessEqual => held <= value,
                    _ => unreachable!(),
                }
            }
            Operator::Contains => cell.contains(&self.text),
        }
    }
}

fn split_filter(raw: &str) -> Option<(&str, Operator, &str)> {
    for (index, character) in raw.char_indices() {
        let rest = &raw[index..];
        let (operator, length) = match character {
            '>' if rest.starts_with(">=") => (Operator::GreaterEqual, 2),
            '>' => (Operator::Greater, 1),
            '<' if rest.starts_with("<=") => (Operator::LessEqual, 2),
            '<' => (Operator::Less, 1),
            '!' if rest.starts_with("!=") => (Operator::NotEqual, 2),
            '=' => (Operator::Equal, 1),
            '~' => (Operator::Contains, 1),
            _ => continue,
        };
        return Some((&raw[..index], operator, &raw[index + length..]));
    }
    None
}

#[derive(Clone, Copy)]
enum AggregateKind {
    Count,
    Mean,
    Min,
    Max,
    Sum,
    Median,
}

impl AggregateKind {
    fn parse(name: &str) -> Option<Self> {
        match name {
            "count" => Some(Self::Count),
            "mean" | "avg" => Some(Self::Mean),
            "min" => Some(Self::Min),
            "max" => Some(Self::Max),
            "sum" => Some(Self::Sum),
            "median" => Some(Self::Median),
            _ => None,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Count => "count",
            Self::Mean => "mean",
            Self::Min => "min",
            Self::Max => "max",
            Self::Sum => "sum",
            Self::Median => "median",
        }
    }
}

struct Aggregate {
    kind: AggregateKind,
    column: Option<usize>,
    header: String,
}

impl Aggregate {
    fn parse(raw: &str, columns: &[String]) -> Result<Self, String> {
        let (kind, column) = parse_aggregate(raw)?;
        let column = column
            .map(|column| {
                columns
                    .iter()
                    .position(|candidate| candidate == column)
                    .map(|index| (index, column))
                    .ok_or_else(|| format!("the table holds no column {column}"))
            })
            .transpose()?;
        let header = match column {
            Some((_, name)) => format!("{}_{}", kind.name(), name),
            None => kind.name().to_string(),
        };
        Ok(Self {
            kind,
            column: column.map(|(index, _)| index),
            header,
        })
    }

    fn value(&self, rows: &[&Vec<String>]) -> String {
        let Some(column) = self.column else {
            return rows.len().to_string();
        };
        match self.kind {
            AggregateKind::Count => rows
                .iter()
                .filter(|row| !row[column].trim().is_empty())
                .count()
                .to_string(),
            kind => {
                let values = rows
                    .iter()
                    .filter_map(|row| row[column].trim().parse::<f64>().ok())
                    .filter(|value| value.is_finite())
                    .collect::<Vec<_>>();
                if values.is_empty() {
                    return String::new();
                }
                let value = match kind {
                    AggregateKind::Mean => values.iter().sum::<f64>() / values.len() as f64,
                    AggregateKind::Min => values.iter().copied().fold(f64::INFINITY, f64::min),
                    AggregateKind::Max => values.iter().copied().fold(f64::NEG_INFINITY, f64::max),
                    AggregateKind::Sum => values.iter().sum::<f64>(),
                    AggregateKind::Median => {
                        let mut sorted = values.clone();
                        sorted.sort_by(|left, right| {
                            left.partial_cmp(right).unwrap_or(Ordering::Equal)
                        });
                        let middle = sorted.len() / 2;
                        if sorted.len() % 2 == 0 {
                            (sorted[middle - 1] + sorted[middle]) / 2.0
                        } else {
                            sorted[middle]
                        }
                    }
                    AggregateKind::Count => unreachable!(),
                };
                grana_measure::format::significant(value, 6)
            }
        }
    }
}

fn parse_aggregate(raw: &str) -> Result<(AggregateKind, Option<&str>), String> {
    let (kind, column) = match raw.split_once(':') {
        Some((kind, column)) => {
            let kind = AggregateKind::parse(kind.trim())
                .ok_or_else(|| format!("`{raw}` names an unknown aggregate"))?;
            let column = column.trim();
            if column.is_empty() {
                return Err(format!("`{raw}` needs a column after the colon"));
            }
            (kind, Some(column))
        }
        None => {
            let kind = AggregateKind::parse(raw.trim())
                .ok_or_else(|| format!("`{raw}` names an unknown aggregate"))?;
            (kind, None)
        }
    };
    if column.is_none() && !matches!(kind, AggregateKind::Count) {
        return Err(format!("`{raw}` needs a column after the colon"));
    }
    Ok((kind, column))
}

pub(crate) fn filter_column(raw: &str) -> Result<&str, String> {
    split_filter(raw)
        .map(|(column, _, _)| column.trim())
        .ok_or_else(|| format!("`{raw}` is not a column comparison such as diameter_um>2"))
}

pub(crate) fn aggregate_column(raw: &str) -> Result<Option<&str>, String> {
    Ok(parse_aggregate(raw)?.1)
}

pub(crate) fn sort_column(raw: &str) -> &str {
    match raw.rsplit_once(':') {
        Some((name, order))
            if order.eq_ignore_ascii_case("desc") || order.eq_ignore_ascii_case("asc") =>
        {
            name
        }
        _ => raw,
    }
}

fn group(
    columns: &[String],
    rows: &[Vec<String>],
    query: &Query,
) -> Result<(Vec<String>, Vec<Vec<String>>), String> {
    let group_column = match &query.group_by {
        Some(name) => Some(
            columns
                .iter()
                .position(|column| column == name)
                .ok_or_else(|| format!("the table holds no column {name}"))?,
        ),
        None => None,
    };
    let aggregates = if query.aggregates.is_empty() {
        vec![Aggregate {
            kind: AggregateKind::Count,
            column: None,
            header: "count".to_string(),
        }]
    } else {
        query
            .aggregates
            .iter()
            .map(|raw| Aggregate::parse(raw, columns))
            .collect::<Result<Vec<_>, _>>()?
    };
    let mut header = Vec::new();
    if let Some(index) = group_column {
        header.push(columns[index].clone());
    }
    header.extend(aggregates.iter().map(|aggregate| aggregate.header.clone()));
    let mut result = Vec::new();
    match group_column {
        Some(index) => {
            let mut groups: BTreeMap<String, Vec<&Vec<String>>> = BTreeMap::new();
            for row in rows {
                groups.entry(row[index].clone()).or_default().push(row);
            }
            for (key, members) in groups {
                let mut output = vec![key];
                output.extend(aggregates.iter().map(|aggregate| aggregate.value(&members)));
                result.push(output);
            }
        }
        None => {
            let members = rows.iter().collect::<Vec<_>>();
            result.push(
                aggregates
                    .iter()
                    .map(|aggregate| aggregate.value(&members))
                    .collect(),
            );
        }
    }
    Ok((header, result))
}

fn sort_rows(columns: &[String], rows: &mut [Vec<String>], raw: &str) -> Result<(), String> {
    let name = sort_column(raw);
    let descending = matches!(
        raw.rsplit_once(':'),
        Some((_, order)) if order.eq_ignore_ascii_case("desc")
    );
    let index = columns
        .iter()
        .position(|column| column == name)
        .ok_or_else(|| format!("the table holds no column {name} to sort by"))?;
    rows.sort_by(|left, right| {
        let order = compare_cells(&left[index], &right[index]);
        if descending { order.reverse() } else { order }
    });
    Ok(())
}

fn compare_cells(left: &str, right: &str) -> Ordering {
    match (left.trim().parse::<f64>(), right.trim().parse::<f64>()) {
        (Ok(left), Ok(right)) => left.partial_cmp(&right).unwrap_or(Ordering::Equal),
        _ => left.cmp(right),
    }
}
