use crate::Language;
use crate::labels;
use crate::messages;
use crate::stage::Stage;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RowState {
    Queued,
    Started,
    Running(Stage),
    Complete { resumed: bool },
    Failed,
    Unreadable,
    Cancelled,
    Corrected,
}

impl RowState {
    pub fn text(&self, language: Language) -> String {
        match self {
            Self::Queued => queued(language).to_string(),
            Self::Started => running_state(language).to_string(),
            Self::Running(stage) => stage.text(language),
            Self::Complete { resumed: false } => complete(language).to_string(),
            Self::Complete { resumed: true } => resumed(language).to_string(),
            Self::Failed => failed(language).to_string(),
            Self::Unreadable => unreadable(language).to_string(),
            Self::Cancelled => cancelled(language).to_string(),
            Self::Corrected => corrected(language).to_string(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum RowDetail {
    Empty,
    Progress { done: usize, total: usize },
    Objects(usize),
    Recorded(Box<RowDetail>),
    Cleared,
    Fault(crate::Fault),
    Reason(String),
}

impl RowDetail {
    pub fn text(&self, language: Language) -> Option<String> {
        match self {
            Self::Empty => None,
            Self::Progress { done, total } => Some(progress(language, *done, *total)),
            Self::Objects(count) => Some(objects(language, *count)),
            Self::Recorded(inner) => {
                let recorded = correction_recorded(language).to_string();
                match inner.text(language) {
                    Some(text) => Some(format!("{text} · {recorded}")),
                    None => Some(recorded),
                }
            }
            Self::Cleared => Some(correction_cleared(language).to_string()),
            Self::Fault(fault) => Some(fault.text(language)),
            Self::Reason(reason) => Some(reason.clone()),
        }
    }
}

labels! {
    capture => "Capture" / "捕获";
    load => "Load" / "加载";
    copy => "Copy" / "复制";
    protocol => "Protocol" / "协议";
    ready => "Ready" / "就绪";
    datasets => "Datasets" / "数据集";
    add_folder => "Add Folder…" / "添加文件夹…";
    choose_folder => "Choose Folder…" / "选择文件夹…";
    open_run => "Open Run" / "打开运行记录";
    workers => "Workers" / "工作线程";
    save_project => "Save Project per Dataset" / "为每个数据集保存项目";
    export_channels => "Export Derived Channels" / "导出派生通道";
    export_movies => "Export Movies" / "导出影片";
    export_sequences => "Export Frame Sequences" / "导出帧序列";
    paused => "Paused" / "已暂停";
    running_protocol => "Running…" / "运行中…";
    resume => "Resume" / "继续";
    pause => "Pause" / "暂停";
    run_batch => "Run Batch" / "运行批处理";
    comparison => "Comparison" / "比较";
    conditions => "Conditions" / "条件";
    frames => "Frames" / "帧";
    group => "Group" / "组";
    set => "Set" / "对象集";
    all_groups => "All groups" / "所有组";
    all_sets => "All sets" / "所有对象集";
    no_group_test => "no group test" / "无分组检验";
    complete => "Complete" / "完成";
    resumed => "Resumed" / "已继续";
    corrected => "Corrected" / "已修正";
    failed => "Failed" / "失败";
    unreadable => "Unreadable" / "不可读";
    cancelled => "Cancelled" / "已取消";
    running_state => "Running" / "运行中";
    pending => "Pending" / "待处理";
    queued => "Queued" / "排队中";
    output_execution => "Output & Execution" / "输出与执行";
    record_correction => "Record Correction" / "记录修正";
    clear_correction => "Clear Correction" / "清除修正";
    filter_empty => "No matching group" / "无匹配分组";
    dataset_fallback => "dataset" / "数据集";
    no_samples => "No samples" / "无样本";
    correction_recorded => "correction recorded" / "已记录修正";
    correction_cleared => "the correction was cleared" / "修正已清除";
    sweep => "Parameter Sweep" / "参数扫掠";
    sweep_hint => "Review a dataset to assign its variant" / "复核一个数据集以为其指派变体";
    clear_sweep => "Clear Sweep" / "清除扫掠";
    add_remote => "Add Remote…" / "添加远程…";
    workflow => "Workflow" / "工作流";
    workflow_register => "Registration" / "配准";
    workflow_drift => "Drift" / "漂移校正";
    workflow_channel => "Channel" / "派生通道";
    workflow_set => "Object Set" / "对象集";
    workflow_relation => "Relation" / "关系";
    workflow_coloc => "Colocalization" / "共定位";
    workflow_label => "Label Image" / "标签图像";
    workflow_composition => "Composition" / "合成";
}

messages! {
    reviewing(name: &str) => "{name}" / "{name}";
    significant(significant: usize, tests: usize) => "{significant}/{tests}" / "{significant}/{tests}";
    concurrent(jobs: usize) => "{jobs}" / "{jobs}";
    value_deviation(title: &str, mean: &str, deviation: &str) => "{title} · {mean} ± {deviation}" / "{title} · {mean} ± {deviation}";
    value_mean(title: &str, mean: &str) => "{title} · {mean}" / "{title} · {mean}";
    value_missing(title: &str) => "{title} · —" / "{title} · —";
    objects_in_images(objects: usize, images: usize) => " · {objects} ({images})" / " · {objects}（{images}）";
    q_value(q: f64, mark: &str) => " · q {q:.3} {mark}" / " · q {q:.3} {mark}";
    sample_value(dataset: &str, value: &str, objects: usize) => "{dataset}: {value} ({objects})" / "{dataset}: {value} ({objects})";
    sample_missing(dataset: &str) => "{dataset}: —" / "{dataset}: —";
    more_samples(count: usize) => "+{count}" / "+{count}";
    test_groups(group: &str, other: &str, samples: usize, images: usize, p: &str, q: &str) => "{group} vs {other} · n={samples}/{images} · p={p} q={q}" / "{group} vs {other} · n={samples}/{images} · p={p} q={q}";
    test_rank(rank_p: &str, rank_q: &str, effect: &str, delta: f64, interval: &str, mark: &str) => "rank p={rank_p} q={rank_q} · g={effect} Δ={delta:.2} · CI {interval} {mark}" / "秩 p={rank_p} q={rank_q} · g={effect} Δ={delta:.2} · CI {interval} {mark}";
    progress(done: usize, total: usize) => "{done}/{total}" / "{done}/{total}";
    objects(count: usize) => "{count} objects" / "{count} 个对象";
    opening_protocol(path: &str) => "opening the protocol {path}" / "正在打开协议 {path}";
    scanning(path: &str) => "reading the datasets in {path}" / "正在读取 {path} 中的数据集";
    no_dataset(path: &str) => "{path} holds no dataset" / "{path} 中没有数据集";
    units_apart(first: &str, second: &str, unit: &str) => "{first} and {second} report {unit} differently, so the columns they share stay out of the comparison" / "{first} 与 {second} 的 {unit} 记法不同，两者共有的列不进入比较";
}

pub fn item_count(language: Language, count: usize) -> String {
    let _ = language;
    format!("{count}")
}
