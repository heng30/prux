//! --list-models CLI 输出

use crate::core::model_resolver::listed_models;

/// 列出 provider 的模型目录（按目录 `rank` 升序），支持搜索过滤。
///
/// 每行 `id: name`，条目带 `label` 时追加 ` (label)`；搜索同时匹配 `label`。
pub fn run_list_models(provider: &str, search: &str) {
    let models = listed_models(provider);
    if models.is_empty() {
        eprintln!("provider {} has no model catalog", provider);
        return;
    }
    let search = search.to_lowercase();
    for model in models {
        let label = model.label.unwrap_or_default();
        if !search.is_empty()
            && !model.id.to_lowercase().contains(&search)
            && !model.name.to_lowercase().contains(&search)
            && !label.to_lowercase().contains(&search)
        {
            continue;
        }
        if label.is_empty() {
            println!("{}: {}", model.id, model.name);
        } else {
            println!("{}: {} ({})", model.id, model.name, label);
        }
    }
}
