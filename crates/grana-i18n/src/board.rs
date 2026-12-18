use crate::labels;
use crate::messages;

labels! {
    legend => "Legend" / "图例";
    panels => "Panels" / "面板";
    add_panel => "Add panel" / "添加面板";
    add_view => "View" / "视图";
    add_plot => "Statistics chart" / "统计图";
    add_comparison => "Comparison chart" / "比较图";
    add_note => "Note" / "标注";
    no_views => "Save a named view first" / "请先保存命名视图";
    title => "Figure title" / "图版标题";
    columns => "Columns" / "列数";
    scale_bar => "Scale bars" / "比例尺";
    scale_length => "Length" / "长度";
    scale_auto => "Auto" / "自动";
    legend_toggle => "Legend" / "图例";
    export_png => "PNG" / "PNG";
    export_svg => "SVG" / "SVG";
    export_pdf => "PDF" / "PDF";
    export_title => "Export figure plate" / "导出图版";
    empty => "Add a view, chart or note to compose a figure" / "添加视图、图表或标注以组成图版";
    preview => "Preview" / "预览";
    panel_title => "Caption" / "标题";
    panel_text => "Text" / "文本";
    move_up => "Move up" / "上移";
    move_down => "Move down" / "下移";
    remove => "Remove panel" / "移除面板";
    kind_view => "View" / "视图";
    kind_plot => "Statistics chart" / "统计图";
    kind_comparison => "Comparison chart" / "比较图";
    kind_note => "Note" / "标注";
    missing_view => "Named view missing" / "命名视图缺失";
    unavailable_chart => "Chart unavailable" / "图表不可用";
    plot_unavailable => "Statistics chart is drawn in a project" / "统计图在工程中绘制";
    no_comparison => "No comparison data" / "没有可比较的数据";
    note_placeholder => "Note text" / "标注文本";
}

messages! {
    panel_count(count: usize) => "{count} panels" / "{count} 个面板";
    panel_label(index: usize) => "Panel {index}" / "面板 {index}";
    scale_length_value(value: &str) => "{value}" / "{value}";
}
