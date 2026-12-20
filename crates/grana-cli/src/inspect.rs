use crate::command::InspectArgs;
use crate::{Code, Error};

const INSPECT_HINT: &str =
    "input must be a dataset, project, batch output, result folder or csv table";

pub(crate) fn run(arguments: InspectArgs) -> Result<String, Error> {
    if arguments.tables {
        let names = grana_query::tables(&arguments.input)
            .map_err(|detail| Error::hinted(detail, INSPECT_HINT).coded(Code::Input))?;
        let mut output = String::new();
        for name in names {
            output.push_str(&format!("table {name}\n"));
        }
        return Ok(output);
    }
    let querying = arguments.table.is_some()
        || !arguments.filters.is_empty()
        || arguments.columns.is_some()
        || arguments.group_by.is_some()
        || !arguments.aggregates.is_empty()
        || arguments.sort.is_some()
        || arguments.limit.is_some()
        || arguments.csv.is_some();
    if querying {
        let columns = arguments.columns.map(|text| {
            text.split(',')
                .map(|column| column.trim().to_string())
                .filter(|column| !column.is_empty())
                .collect::<Vec<_>>()
        });
        let query = grana_query::Query {
            table: arguments.table,
            filters: arguments.filters,
            columns,
            group_by: arguments.group_by,
            aggregates: arguments.aggregates,
            sort: arguments.sort,
            limit: arguments.limit,
            output: arguments.csv,
        };
        return grana_query::run_query(&arguments.input, &query).map_err(|detail| {
            Error::hinted(
                detail,
                "run grana inspect on a table csv to list its columns, or --tables for table names",
            )
            .coded(Code::Input)
        });
    }
    let (group, selection) = crate::selection::resolve(arguments.selection)?;
    grana_query::describe(
        &arguments.input,
        arguments.series.unwrap_or(0),
        group.as_deref(),
        &selection,
    )
    .map_err(|detail| Error::hinted(detail, INSPECT_HINT).coded(Code::Input))
}
