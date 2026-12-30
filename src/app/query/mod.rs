mod spatial;
mod table;

pub use table::{Query, TableData};

pub fn query(input: &str, query: &Query) -> Result<TableData, String> {
    table::run(input, query)
}

pub fn tables(input: &str) -> Result<Vec<String>, String> {
    table::tables(input)
}
