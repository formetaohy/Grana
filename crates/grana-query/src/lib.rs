mod describe;
mod table;

pub use table::Query;

pub fn describe(
    input: &str,
    series: Option<usize>,
    group: Option<&str>,
    selection: &grana_image::Selection,
) -> Result<String, String> {
    describe::describe(input, series, group, selection)
}

pub fn plate_line(plate: &grana_image::Plate) -> String {
    describe::plate_line(plate)
}

pub fn run_query(input: &str, query: &Query) -> Result<String, String> {
    table::run(input, query)
}

pub fn tables(input: &str) -> Result<Vec<String>, String> {
    table::tables(input)
}
