use crate::labels;

labels! {
    title => "Settings" / "设置";
    general => "General" / "通用";
    updates => "Updates" / "更新";
    about => "About" / "关于";
    language => "Language" / "语言";
    interface => "Interface" / "界面";
    files => "Files" / "文件";
    autosave => "Autosave" / "自动保存";
    cache => "Derived cache" / "派生缓存";
    data => "Data folder" / "数据目录";
    clearing => "Clearing" / "正在清除";
    graphics => "Graphics" / "图形";
    renderer => "Renderer" / "渲染器";
    bricks => "Bricks" / "砖";
    residency => "Residency" / "驻留";
    prefetch => "Prefetch" / "预取";
    frame_time => "Frame time" / "帧耗时";
    profiling => "Frame profiling" / "帧性能采集";
    no_frame => "Waiting for a frame" / "等待绘制";
    license => "License" / "许可";
    project_page => "Project page" / "项目主页";
    close => "Close" / "关闭";
    version => "Version" / "版本";
    check => "Check for updates" / "检查更新";
    checking => "Checking for updates" / "正在检查更新";
    up_to_date => "Up to date" / "已是最新";
    download => "Download" / "下载";
    downloading => "Downloading" / "下载中";
    ready => "Ready, restart to update" / "已就绪，重启后完成更新";
    restart => "Restart and update" / "重启并更新";
    notes => "Release notes" / "发布说明";
    automatic => "Check for updates automatically" / "自动检查更新";
    offline => "The release cannot be reached" / "无法连接发布服务器";
    corrupt => "The download does not match the release" / "下载内容与发布不符";
    signature => "The release is not signed by the publisher" / "发布包的签名与发布者不符";
    storage_failure => "The update cannot be written" / "无法写入更新文件";
    installer => "The installer did not finish" / "安装程序未完成";
    failure => "The update failed" / "更新失败";
    open => "Show the update" / "查看更新";
}

use crate::messages;

messages! {
    freed(bytes: &str) => "Freed {bytes}" / "已释放 {bytes}";
    frame_total(gpu: &str, cpu: &str) => "GPU {gpu} ms · CPU {cpu} ms" / "GPU {gpu} ms · CPU {cpu} ms";
    brick_line(uploads: u64, superseded: u64, discarded: u64) => "{uploads} uploaded · {superseded} superseded · {discarded} discarded" / "上传 {uploads} · 过时 {superseded} · 丢弃 {discarded}";
    residency_line(atlas: &str, records: u64, times: usize) => "{atlas} atlas · {records} records · {times} times" / "图集 {atlas} · 记录 {records} · {times} 个时刻";
    prefetch_line(hits: u64, total: u64, evictions: u64) => "{hits} of {total} prefetches hit · {evictions} evicted" / "预取命中 {hits}/{total} · 驱逐 {evictions}";
    frame_detail(
        prepare: &str,
        render: &str,
        samples: u32,
        converge: &str,
        present: &str,
    ) => "prepare {prepare} · render {render} ×{samples} · converge {converge} · present {present} ms"
       / "准备 {prepare} · 渲染 {render} ×{samples} · 收敛 {converge} · 呈现 {present} ms";
}
