use crate::Language;
use crate::labels;
use crate::messages;

pub struct Stitched {
    pub width: u32,
    pub height: u32,
    pub depth: u32,
    pub channels: usize,
    pub frames: u32,
    pub tiles: usize,
    pub series: usize,
    pub levels: usize,
    pub mebibytes: f64,
}

pub fn stitch_summary(language: Language, stitched: &Stitched) -> String {
    let Stitched {
        width,
        height,
        depth,
        channels,
        frames,
        tiles,
        series,
        levels,
        mebibytes,
    } = *stitched;
    match language {
        Language::English => format!(
            "{width} × {height} × {depth} · {channels} channels · {frames} frames · {tiles} tiles · series {series} · {levels} levels · {mebibytes:.1} MiB"
        ),
        Language::Chinese => format!(
            "{width} × {height} × {depth} · {channels} 个通道 · {frames} 帧 · {tiles} 块瓦片 · 序列 {series} · {levels} 级 · {mebibytes:.1} MiB"
        ),
    }
}

labels! {
    batch_prompt => "press p to pause or resume the batch, c to cancel it" / "按 p 暂停或继续批处理，按 c 取消";
    batch_paused => "the batch paused" / "批处理已暂停";
    batch_resumed => "the batch resumed" / "批处理已继续";
    batch_cancelling => "the batch is cancelling" / "正在取消批处理";
    batch_cancelled => "the batch was cancelled" / "批处理已取消";
    batch_stopped => "the batch stopped before it finished" / "批处理在完成前停止";
    batch_input_closed => "the batch console closed, so pause and cancel are unavailable" / "批处理控制台已关闭，暂停与取消不可用";
    deconvolve_optics => "the optical parameters lie outside their physical ranges" / "光学参数超出物理范围";
    deconvolve_settings => "the deconvolution settings lie outside their ranges (1 to 1000 iterations, finite non-negative damping)" / "去卷积设置超出范围（迭代 1 到 1000，阻尼为有限非负数）";
}

messages! {
    cleared(mib: f64) => "cleared {mib:.1} MiB of derived data" / "已清除 {mib:.1} MiB 派生数据";
    clear_failed(reason: &str) => "failed to clear the derived cache: {reason}" / "清除派生缓存失败：{reason}";
    capture_needs_png(path: &str) => "a capture writes a PNG image, so {path} needs a .png name" / "抓图写出 PNG 图像，{path} 需要 .png 扩展名";
    capture_fell_back(path: &str, width: u32, height: u32) => "the residency cannot hold the {width} × {height} frame, so {path} paints the viewport through the offline exporter" / "驻留装不下 {width} × {height} 的画面，{path} 改用离线导出绘制视口";
    folder_failed(path: &str, reason: &str) => "failed to create the folder {path}: {reason}" / "创建文件夹 {path} 失败：{reason}";
    protocol_unreadable(path: &str, reason: &str) => "failed to read the protocol {path}: {reason}" / "读取协议 {path} 失败：{reason}";
    no_dataset(path: &str) => "{path} holds no dataset" / "{path} 中没有数据集";
    scan_failed(path: &str, reason: &str) => "failed to read the datasets in {path}: {reason}" / "读取 {path} 中的数据集失败：{reason}";
    step(text: &str) => "  {text}" / "  {text}";
    dataset_done(objects: usize, detail: &str) => "  {objects} objects · {detail}" / "  {objects} 个对象 · {detail}";
    dataset_done_resumed(objects: usize, detail: &str) => "  {objects} objects · {detail} (resumed)" / "  {objects} 个对象 · {detail}（已继续）";
    dataset_failed(reason: &str) => "  failed: {reason}" / "  失败：{reason}";
    batch_failed(reason: &str) => "the batch stopped: {reason}" / "批处理停止：{reason}";
    batch_input_failed(reason: &str) => "the batch console stopped reading commands ({reason}), so pause and cancel are unavailable" / "批处理控制台停止读取命令（{reason}），暂停与取消不可用";
    render_failed(reason: &str) => "the render failed: {reason}" / "渲染失败：{reason}";
    update_failed(reason: &str) => "the update stopped: {reason}" / "更新停止：{reason}";
    tiles_unreadable(reason: &str) => "failed to read the tiles: {reason}" / "读取瓦片失败：{reason}";
    stitch_failed(reason: &str) => "the stitch failed: {reason}" / "拼接失败：{reason}";
    deconvolve_failed(reason: &str) => "the multi-view deconvolution failed: {reason}" / "多视角去卷积失败：{reason}";

    deconvolved(width: u32, height: u32, depth: u32, views: usize, levels: usize, mebibytes: f64) => "{width} × {height} × {depth} · {views} views · {levels} levels · {mebibytes:.1} MiB" / "{width} × {height} × {depth} · {views} 个视角 · {levels} 级 · {mebibytes:.1} MiB";
    stitch_grid(columns: usize, rows: usize, tiles: usize) => "the {columns} × {rows} grid does not cover {tiles} tiles" / "{columns} × {rows} 的网格覆盖不了 {tiles} 块瓦片";
    stitch_series(series: usize, count: usize) => "the tiles hold {count} series and series {series} was requested" / "瓦片有 {count} 个序列，请求的是序列 {series}";
    stitch_channel(series: usize, channel: usize, count: usize) => "the tiles name {count} channels in series {series} and channel {channel} was requested" / "瓦片在序列 {series} 中有 {count} 个通道，请求的是通道 {channel}";
    tile_at(index: usize, x: i64, y: i64) => "  tile {index} at {x},{y}" / "  第 {index} 块瓦片在 {x},{y}";
    comparison_row(group: &str, name: &str, kind: &str, objects: usize, images: usize) => "{group} · {name} ({kind}) over {objects} objects in {images} images" / "{group} · {name}（{kind}）· {objects} 个对象 · {images} 幅图像";
}
