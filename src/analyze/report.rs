use crate::format::Table;

pub(crate) struct DatasetRow {
    pub name: String,
    pub status: &'static str,
    pub objects: Option<usize>,
    pub detail: String,
}

pub(crate) struct ComparisonRow {
    pub group: String,
    pub name: String,
    pub kind: String,
    pub objects: usize,
    pub images: usize,
}

pub(crate) fn render(
    datasets: &[DatasetRow],
    comparisons: &[ComparisonRow],
    significance: &[String],
) -> String {
    let mut output = String::new();
    if !datasets.is_empty() {
        let detail = datasets.iter().any(|row| !row.detail.is_empty());
        let mut table = match detail {
            true => Table::new(&["dataset", "status", "objects", "detail"]),
            false => Table::new(&["dataset", "status", "objects"]),
        };
        for row in datasets {
            let mut cells = vec![
                row.name.clone(),
                row.status.to_string(),
                row.objects
                    .map_or_else(|| "-".to_string(), |objects| objects.to_string()),
            ];
            if detail {
                cells.push(row.detail.clone());
            }
            table.push(cells);
        }
        output.push_str(&table.render());
    }
    if !comparisons.is_empty() {
        if !output.is_empty() {
            output.push('\n');
        }
        let grouped = comparisons.iter().any(|row| !row.group.is_empty());
        let mut table = match grouped {
            true => Table::new(&["group", "name", "kind", "objects", "images"]),
            false => Table::new(&["name", "kind", "objects", "images"]),
        };
        for row in comparisons {
            let mut cells = Vec::new();
            if grouped {
                cells.push(row.group.clone());
            }
            cells.push(row.name.clone());
            cells.push(row.kind.clone());
            cells.push(row.objects.to_string());
            cells.push(row.images.to_string());
            table.push(cells);
        }
        output.push_str(&table.render());
    }
    if !significance.is_empty() && !output.is_empty() {
        output.push('\n');
    }
    for line in significance {
        output.push_str(line);
        output.push('\n');
    }
    output
}

pub(crate) fn significance_line(group: &str, test: &grana_pipeline::Significance) -> String {
    let effect = test
        .effect
        .map_or_else(|| "-".to_string(), |effect| format!("{effect:.2}"));
    let interval = test.interval_text().unwrap_or_else(|| "-".to_string());
    let experiment = format!(
        "{group} vs {} · n={}/{} · p={} q={}",
        test.other(group),
        test.test.samples_a(),
        test.test.clusters_a(),
        test.p_text(),
        test.q_text()
    );
    let rank = format!(
        "rank p={} q={} · g={effect} Δ={:.2} · CI {interval} {}",
        test.rank_p_text(),
        test.rank_q_text(),
        test.rank.delta(),
        test.mark()
    );
    format!("{experiment} · {rank}")
}
