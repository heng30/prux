//! 共享的用量结构解析与成本计算

use super::{Cost, Usage};
use serde_json::Value;

/// 两份用量逐项相加（对均为 `None` 的可选字段保持 `None`）：
/// 用于把嵌套/分类器开销并入调用方结果，或合并同一账本内的多笔开销。
pub fn combine_usage(a: &Usage, b: &Usage) -> Usage {
    Usage {
        input: a.input.saturating_add(b.input),
        output: a.output.saturating_add(b.output),
        cache_read: a.cache_read.saturating_add(b.cache_read),
        cache_write: a.cache_write.saturating_add(b.cache_write),
        cache_write_1h: match (a.cache_write_1h, b.cache_write_1h) {
            (None, None) => None,
            (x, y) => Some(x.unwrap_or(0).saturating_add(y.unwrap_or(0))),
        },
        reasoning: match (a.reasoning, b.reasoning) {
            (None, None) => None,
            (x, y) => Some(x.unwrap_or(0).saturating_add(y.unwrap_or(0))),
        },
        total_tokens: a.total_tokens.saturating_add(b.total_tokens),
        cost: Cost {
            input: a.cost.input + b.cost.input,
            output: a.cost.output + b.cost.output,
            cache_read: a.cost.cache_read + b.cost.cache_read,
            cache_write: a.cost.cache_write + b.cost.cache_write,
            total: a.cost.total + b.cost.total,
            total_from_provider: a.cost.total_from_provider || b.cost.total_from_provider,
        },
    }
}

/// 每百万 token 价格、分层 tier、Anthropic 1h cache write 双倍计费。
pub fn compute_cost(usage: &mut Usage, cost_cfg: Option<&Value>) {
    let Some(cost) = cost_cfg else {
        usage.cost = Cost::default();
        return;
    };

    let input_tokens = usage.input + usage.cache_read + usage.cache_write;
    let rates = select_rates(cost, input_tokens);

    let i_price = cost_rate(rates, "input");
    let o_price = cost_rate(rates, "output");
    let cr_price = cost_rate(rates, "cacheRead");
    let cw_price = cost_rate(rates, "cacheWrite");

    let long_write = usage.cache_write_1h.unwrap_or(0);
    let short_write = usage.cache_write.saturating_sub(long_write);
    let i = usage.input as f64 / 1e6 * i_price;
    let o = usage.output as f64 / 1e6 * o_price;
    let cr = usage.cache_read as f64 / 1e6 * cr_price;
    let cw = (cw_price * short_write as f64 + i_price * 2.0 * long_write as f64) / 1e6;
    let reported = usage.cost.total_from_provider.then_some(usage.cost.total);

    usage.cost = Cost {
        input: i,
        output: o,
        cache_read: cr,
        cache_write: cw,
        total: reported.unwrap_or(i + o + cr + cw),
        total_from_provider: reported.is_some(),
    };
}

/// 响应里带供应商上报的总费用时，把它写进 `usage.cost`（`total_from_provider` 置真）。
/// 只在 OpenRouter（Completions / Anthropic Messages）上拿这个值，其余供应商不发该字段，
/// 所以按「字段存在且为数字」判别即可。单价字段仍由 [`compute_cost`] 算，展示的分项不变。
///
/// 报 0 的值不采信：订阅型端点（opencode-go）恒发 `cost: 0`，真实额度走自己的字段，
/// 采信它会让目录单价算出的估算合计被清零。
pub fn apply_reported_cost(usage: &mut Usage, raw: Option<&Value>) {
    let Some(total) = raw
        .and_then(|u| u.get("cost"))
        .and_then(|v| v.as_f64())
        .filter(|c| *c > 0.0)
    else {
        return;
    };
    usage.cost.total = total;
    usage.cost.total_from_provider = true;
}

/// OpenAI 服务层级定价倍数。`fast` 是 priority 的新叫法，
/// GPT-6 系列即使请求 priority 也会返回 `fast`，落到默认值就会按标准价计费。
pub fn service_tier_cost_multiplier(model_id: &str, service_tier: Option<&str>) -> f64 {
    match service_tier {
        Some("flex") => 0.5,
        Some("priority") | Some("fast") => {
            if model_id == "gpt-5.5" {
                2.5
            } else {
                2.0
            }
        }
        _ => 1.0,
    }
}

/// 按服务层级缩放已算好的成本（1x 时不动）。
pub fn apply_service_tier_cost(usage: &mut Usage, model_id: &str, service_tier: Option<&str>) {
    let multiplier = service_tier_cost_multiplier(model_id, service_tier);
    if multiplier == 1.0 {
        return;
    }

    usage.cost.input *= multiplier;
    usage.cost.output *= multiplier;
    usage.cost.cache_read *= multiplier;
    usage.cost.cache_write *= multiplier;
    usage.cost.total =
        usage.cost.input + usage.cost.output + usage.cost.cache_read + usage.cost.cache_write;
}

/// 从 cost 对象取指定费率字段；字段缺失或不是数值时按 0.0 计。
fn cost_rate(cost: &Value, key: &str) -> f64 {
    cost.get(key).and_then(|v| v.as_f64()).unwrap_or(0.0)
}

/// 按输入 token 总数选中的费率档（无 `tiers` 或都不命中时为根对象）。
fn select_rates<'a>(cost: &'a Value, input_tokens: u32) -> &'a Value {
    let mut rates = cost;
    let mut matched_threshold: f64 = -1.0;
    if let Some(tiers) = cost.get("tiers").and_then(|v| v.as_array()) {
        for tier in tiers {
            let above = tier
                .get("inputTokensAbove")
                .and_then(|v| v.as_f64())
                .unwrap_or(-1.0);
            if input_tokens as f64 > above && above > matched_threshold {
                rates = tier;
                matched_threshold = above;
            }
        }
    }
    rates
}

/// 把图片输出 token 按目录 `cost.imageOutput` 单价重新计价。
///
/// 图片模型的 `output` 里混着文本 token 与图片 token，此前全部按 `cost.output`
/// （文本价）算；有 `imageOutput` 单价时把图片那部分的差额补回来。供应商上报了
/// 总金额（`total_from_provider`）时不改 `total`，只保留分项供展示。
pub fn apply_image_output_rate(usage: &mut Usage, cost_cfg: Option<&Value>, image_tokens: u32) {
    let Some(cost) = cost_cfg else {
        return;
    };
    let image_tokens = image_tokens.min(usage.output);
    if image_tokens == 0 {
        return;
    }
    let input_tokens = usage.input + usage.cache_read + usage.cache_write;
    let rates = select_rates(cost, input_tokens);
    let text_price = cost_rate(rates, "output");
    let image_price = cost_rate(rates, "imageOutput");
    if image_price <= 0.0 || image_price == text_price {
        return;
    }
    let delta = image_tokens as f64 / 1e6 * (image_price - text_price);
    usage.cost.output += delta;
    if !usage.cost.total_from_provider {
        usage.cost.total += delta;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn cost_uses_usage_split_and_tiers() {
        let mut usage = Usage {
            input: 500,
            output: 200,
            cache_read: 100,
            cache_write: 50,
            cache_write_1h: Some(20),
            total_tokens: 850,
            cost: Cost::default(),
            reasoning: None,
        };
        let cost = json!({
            "input": 1.0,
            "output": 2.0,
            "cacheRead": 0.5,
            "cacheWrite": 0.25,
            "tiers": [{
                "inputTokensAbove": 400,
                "input": 0.5,
                "output": 1.0,
                "cacheRead": 0.2,
                "cacheWrite": 0.1
            }]
        });
        compute_cost(&mut usage, Some(&cost));
        assert!((usage.cost.input - 0.00025).abs() < 1e-12);
        assert!((usage.cost.output - 0.0002).abs() < 1e-12);
        // tier 生效，1h write = 2 * tier.input 单价
        assert!((usage.cost.cache_write - (0.1 * 30.0 + 0.5 * 2.0 * 20.0) / 1e6).abs() < 1e-12);
        // 无 cost 配置 → 清零
        compute_cost(&mut usage, None);
        assert_eq!(usage.cost.total, 0.0);
    }

    /// 订阅型端点（opencode-go）恒发 `cost: 0`，不能让零值把估算合计清零。
    #[test]
    fn zero_reported_cost_keeps_estimate() {
        let mut usage = Usage {
            input: 1_000_000,
            output: 0,
            cache_read: 0,
            cache_write: 0,
            cache_write_1h: None,
            total_tokens: 1_000_000,
            cost: Cost::default(),
            reasoning: None,
        };
        apply_reported_cost(&mut usage, Some(&json!({ "cost": 0 })));
        assert!(!usage.cost.total_from_provider);
        compute_cost(&mut usage, Some(&json!({ "input": 2.0 })));
        assert!((usage.cost.total - 2.0).abs() < 1e-12);

        // 正数上报值仍然作总额
        apply_reported_cost(&mut usage, Some(&json!({ "cost": 0.42 })));
        compute_cost(&mut usage, Some(&json!({ "input": 2.0 })));
        assert!((usage.cost.total - 0.42).abs() < 1e-12);
        assert!(usage.cost.total_from_provider);
    }

    /// pi #10034：GPT-6 系列返回 `service_tier: "fast"`（priority 的新叫法），
    /// 未识别就会落到 1x 默认值。
    #[test]
    fn service_tier_multiplier_matches_pi() {
        assert_eq!(
            service_tier_cost_multiplier("gpt-6-luna", Some("fast")),
            2.0
        );
        assert_eq!(
            service_tier_cost_multiplier("gpt-6-luna", Some("priority")),
            2.0
        );
        assert_eq!(service_tier_cost_multiplier("gpt-5.5", Some("fast")), 2.5);
        assert_eq!(service_tier_cost_multiplier("gpt-5.5", Some("flex")), 0.5);
        assert_eq!(
            service_tier_cost_multiplier("gpt-6-luna", Some("default")),
            1.0
        );
        assert_eq!(service_tier_cost_multiplier("gpt-6-luna", None), 1.0);

        let mut usage = Usage {
            input: 1_000_000,
            output: 1_000_000,
            cache_read: 1_000_000,
            cache_write: 1_000_000,
            cache_write_1h: None,
            total_tokens: 4_000_000,
            cost: Cost::default(),
            reasoning: None,
        };
        let cost = json!({ "input": 2.0, "output": 10.0, "cacheRead": 0.1, "cacheWrite": 2.5 });
        compute_cost(&mut usage, Some(&cost));
        apply_service_tier_cost(&mut usage, "gpt-6-luna", Some("fast"));
        assert!((usage.cost.input - 4.0).abs() < 1e-12);
        assert!((usage.cost.output - 20.0).abs() < 1e-12);
        assert!((usage.cost.cache_read - 0.2).abs() < 1e-12);
        assert!((usage.cost.cache_write - 5.0).abs() < 1e-12);
        assert!((usage.cost.total - 29.2).abs() < 1e-12);

        // 标准层级：成本不变
        let mut std_usage = usage.clone();
        std_usage.cost = Cost::default();
        compute_cost(&mut std_usage, Some(&cost));
        let before = std_usage.cost.total;
        apply_service_tier_cost(&mut std_usage, "gpt-6-luna", Some("auto"));
        assert!((std_usage.cost.total - before).abs() < 1e-12);
    }
}
