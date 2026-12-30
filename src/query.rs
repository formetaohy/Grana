use crate::command::QueryArgs;
use crate::format::Table;
use crate::{Code, Error};

pub(crate) fn run(arguments: QueryArgs) -> Result<String, Error> {
    let querying = arguments.table.is_some()
        || !arguments.filters.is_empty()
        || arguments.columns.is_some()
        || arguments.group_by.is_some()
        || !arguments.aggregates.is_empty()
        || arguments.sort.is_some()
        || arguments.limit.is_some()
        || arguments.csv.is_some()
        || arguments.var;
    if arguments.tables {
        if querying {
            return Err(Error::invalid_hint(
                "--tables lists table names and takes no query options",
                "drop the query options or omit --tables",
            ));
        }
        let names = crate::app::query::tables(&arguments.input).map_err(|detail| {
            Error::hinted(
                detail,
                "pass a csv table, result folder, batch output folder or SpatialData store",
            )
            .coded(Code::Input)
        })?;
        let mut table = Table::new(&["table"]);
        for name in names {
            table.push([name]);
        }
        return Ok(table.render());
    }
    if arguments.limit == Some(0) {
        return Err(Error::invalid_hint(
            "--limit counts at least one row",
            "pass --limit 20",
        ));
    }
    if arguments.columns.is_some()
        && (arguments.group_by.is_some() || !arguments.aggregates.is_empty())
    {
        return Err(Error::invalid_hint(
            "--columns cannot be combined with --group-by or --agg",
            "drop --columns or drop --group-by/--agg",
        ));
    }
    let columns = arguments.columns.map(|text| {
        text.split(',')
            .map(|column| column.trim().to_string())
            .filter(|column| !column.is_empty())
            .collect::<Vec<_>>()
    });
    let query = crate::app::query::Query {
        table: arguments.table,
        filters: arguments.filters,
        columns,
        group_by: arguments.group_by,
        aggregates: arguments.aggregates,
        sort: arguments.sort,
        limit: arguments.limit,
        var: arguments.var,
    };
    let table = crate::app::query::query(&arguments.input, &query).map_err(|detail| {
        Error::hinted(
            detail,
            "run grana query <input> --tables to list table names, or pass a csv table",
        )
        .coded(Code::Input)
    })?;
    let text = table.to_csv();
    match arguments.csv {
        Some(path) => {
            grana_file::write(&path, text.as_bytes()).map_err(|error| {
                Error::hinted(
                    format!("failed to write {}: {error}", path.display()),
                    "choose a writable csv destination",
                )
                .coded(Code::Output)
            })?;
            Ok(format!(
                "{}\n  rows {}\n",
                path.display(),
                table.rows().len()
            ))
        }
        None => Ok(text),
    }
}
