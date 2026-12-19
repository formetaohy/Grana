mod describe;
mod table;

pub use table::Query;

pub fn describe(input: &str, series: usize) -> Result<String, String> {
    describe::describe(input, series)
}

pub fn run_query(input: &str, query: &Query) -> Result<String, String> {
    table::run(input, query)
}

pub fn tables(input: &str) -> Result<Vec<String>, String> {
    table::tables(input)
}
