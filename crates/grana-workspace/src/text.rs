use grana_pipeline::Significance;

pub fn significance_test(group: &str, test: &Significance) -> String {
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
