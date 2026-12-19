use crate::labels;
use crate::messages;

labels! {
    classifier => "Pixel Classifier" / "像素分类器";
    annotate => "Annotate" / "标注";
    annotations => "Pixel Annotations" / "像素标注";
    foreground => "Foreground" / "前景";
    background => "Background" / "背景";
    erase => "Erase" / "橡皮擦";
    features => "Features" / "特征";
    smoothing => "Smoothing" / "平滑";
    smoothing_off => "Off" / "关闭";
    untrained => "not trained" / "未训练";
    train => "Train" / "训练";
    retrain => "Retrain" / "重新训练";
    fresh_retrain => "From Scratch" / "从零训练";
    clear_strokes => "Clear Strokes" / "清除笔画";
    export => "Export Preset" / "导出预设";
    import => "Import Preset" / "导入预设";
    operator => "Pixel Classifier" / "像素分类器";
    invalid => "This channel cannot be annotated" / "此通道无法标注";
    add_class => "Add Class" / "添加类别";
    class_name => "Class name" / "类别名称";
    output_class => "Output class" / "输出类别";
    show_uncertainty => "Show Uncertainty" / "显示不确定度";
    show_target => "Show Target Class" / "显示目标类别";
}

messages! {
    fit(features: usize, classes: usize, samples: usize, percent: f32) => "{features}F · {classes} classes · {samples} voxels · {percent:.0}%" / "{features} 特征 · {classes} 类 · {samples} 体素 · {percent:.0}%";
    smoothing_value(sigma: f32, unit: &str) => "σ {sigma:.2} {unit}" / "σ {sigma:.2} {unit}";
    strokes(count: usize) => "{count} strokes" / "{count} 笔画";
    corrections(count: usize) => "{count} corrections" / "{count} 个修正";
}
