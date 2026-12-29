//! 来源健康判定：每来源基线、骤降疑规则失效、复检对照解除。
//!
//! 规格见 `docs/sdd/source-health/spec.md`（吸收 FeedLantern
//! 「条目骤降触发规则健康警告 + 重新检测并排对照」形状）。
//! 本模块只做纯判定与校验，不接抓取流水线、不持久化基线。

/// 基线建立所需的最少样本数。
pub const MIN_BASELINE_SAMPLES: usize = 3;
/// 比例骤降判定生效的最小基线（小基线只认归零）。
pub const MIN_RATIO_BASELINE: u32 = 4;

/// 单来源当日健康判定。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceHealth {
    /// 计数正常，或该源基线本就为 0。
    Healthy,
    /// 基线样本不足，无法判定；不许默认健康或没新闻。
    Unknown,
    /// 抓取本身报错（源掉线，与骤降分开）。
    FetchFailed,
    /// 条目骤降，疑规则失效，待复检；禁止报「没新闻」。
    DropSuspected,
    /// 复检确认真清淡日，这时才许说今天确实少。
    QuietDayConfirmed,
    /// 复检确认规则失效，须点名缺席并修规则。
    RuleFailureConfirmed,
}

/// 基线值：样本中位数。样本不足返回 `None`。
pub fn baseline_median(samples: &[u32]) -> Option<u32> {
    if samples.len() < MIN_BASELINE_SAMPLES {
        return None;
    }
    let mut sorted = samples.to_vec();
    sorted.sort_unstable();
    Some(sorted[sorted.len() / 2])
}

/// 单来源当日判定。`fetch_ok=false` 表示抓取报错。
pub fn assess_source(samples: &[u32], current: u32, fetch_ok: bool) -> SourceHealth {
    if !fetch_ok {
        return SourceHealth::FetchFailed;
    }
    let baseline = match baseline_median(samples) {
        Some(value) => value,
        None => return SourceHealth::Unknown,
    };
    if baseline == 0 {
        return SourceHealth::Healthy;
    }
    if current == 0 {
        return SourceHealth::DropSuspected;
    }
    if baseline >= MIN_RATIO_BASELINE && current * 2 <= baseline {
        return SourceHealth::DropSuspected;
    }
    SourceHealth::Healthy
}

/// 复检记录：警告解除的并排对照数字，缺一不成立。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Recheck {
    /// 来源页面/接口是否可达。
    pub reachable: bool,
    /// 复检解析出的条目数。
    pub parsed_count: u32,
    /// 复检时规则（选择器/过滤）命中数。
    pub rule_hits: u32,
}

/// 骤降警告经复检后的结局判定。
///
/// 返回 `None` 表示复检不成立（基线未建立），警告不得解除。
pub fn resolve_drop(samples: &[u32], recheck: Recheck) -> Option<SourceHealth> {
    let baseline = baseline_median(samples)?;
    if !recheck.reachable {
        return Some(SourceHealth::RuleFailureConfirmed);
    }
    if baseline > 0 && recheck.parsed_count * 2 > baseline {
        return Some(SourceHealth::Healthy);
    }
    if recheck.rule_hits == 0 {
        // 页面可达但规则零命中：规则失效，不是没新闻。
        return Some(SourceHealth::RuleFailureConfirmed);
    }
    Some(SourceHealth::QuietDayConfirmed)
}

/// 当日计数可否写入基线样本。
///
/// 只有已确认正常（Healthy / QuietDayConfirmed）的日子可入基线；
/// 骤降未复检、规则失效、抓取失败、基线未建立都不得入，
/// 防基线被污染后警告自愈消失。
pub fn may_enter_baseline(health: SourceHealth) -> bool {
    matches!(
        health,
        SourceHealth::Healthy | SourceHealth::QuietDayConfirmed
    )
}

/// 聚合结论可否写「今天确实没条目」。
///
/// 任一来源异常未解除或基线未建立时禁止；全部健康/真清淡
/// 且总计数为 0 时才允许。
pub fn may_report_no_news(healths: &[SourceHealth], total_count: u32) -> bool {
    if total_count != 0 {
        return false;
    }
    healths.iter().all(|health| {
        matches!(
            health,
            SourceHealth::Healthy | SourceHealth::QuietDayConfirmed
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn baseline_is_median_and_needs_three_samples() {
        assert_eq!(baseline_median(&[10, 12]), None);
        assert_eq!(baseline_median(&[10, 100, 12]), Some(12));
        assert_eq!(baseline_median(&[8, 10, 12, 14]), Some(12));
    }

    #[test]
    fn insufficient_samples_is_unknown_not_healthy() {
        assert_eq!(assess_source(&[10], 0, true), SourceHealth::Unknown);
        assert_eq!(assess_source(&[], 5, true), SourceHealth::Unknown);
    }

    #[test]
    fn fetch_failure_is_separate_from_drop() {
        assert_eq!(
            assess_source(&[10, 10, 10], 0, false),
            SourceHealth::FetchFailed
        );
    }

    #[test]
    fn zero_against_positive_baseline_is_drop() {
        assert_eq!(
            assess_source(&[3, 3, 3], 0, true),
            SourceHealth::DropSuspected
        );
        assert_eq!(
            assess_source(&[0, 0, 0], 0, true),
            SourceHealth::Healthy
        );
    }

    #[test]
    fn ratio_drop_only_for_large_enough_baseline() {
        assert_eq!(
            assess_source(&[20, 20, 20], 10, true),
            SourceHealth::DropSuspected
        );
        assert_eq!(
            assess_source(&[20, 20, 20], 11, true),
            SourceHealth::Healthy
        );
        // 小基线 2 -> 1 是噪声，不报警。
        assert_eq!(assess_source(&[2, 2, 2], 1, true), SourceHealth::Healthy);
    }

    #[test]
    fn recheck_three_outcomes() {
        let samples = [20, 20, 20];
        // 复检计数恢复：警告解除。
        assert_eq!(
            resolve_drop(
                &samples,
                Recheck {
                    reachable: true,
                    parsed_count: 18,
                    rule_hits: 18
                }
            ),
            Some(SourceHealth::Healthy)
        );
        // 可达、规则有命中、仍低：真清淡日。
        assert_eq!(
            resolve_drop(
                &samples,
                Recheck {
                    reachable: true,
                    parsed_count: 3,
                    rule_hits: 3
                }
            ),
            Some(SourceHealth::QuietDayConfirmed)
        );
        // 可达但规则零命中：规则失效，不是没新闻。
        assert_eq!(
            resolve_drop(
                &samples,
                Recheck {
                    reachable: true,
                    parsed_count: 0,
                    rule_hits: 0
                }
            ),
            Some(SourceHealth::RuleFailureConfirmed)
        );
        // 不可达：规则/来源失效确认。
        assert_eq!(
            resolve_drop(
                &samples,
                Recheck {
                    reachable: false,
                    parsed_count: 0,
                    rule_hits: 0
                }
            ),
            Some(SourceHealth::RuleFailureConfirmed)
        );
        // 基线未建立：复检不成立，警告不得解除。
        assert_eq!(
            resolve_drop(
                &[20],
                Recheck {
                    reachable: true,
                    parsed_count: 18,
                    rule_hits: 18
                }
            ),
            None
        );
    }

    #[test]
    fn drop_day_must_not_pollute_baseline() {
        assert!(!may_enter_baseline(SourceHealth::DropSuspected));
        assert!(!may_enter_baseline(SourceHealth::RuleFailureConfirmed));
        assert!(!may_enter_baseline(SourceHealth::FetchFailed));
        assert!(!may_enter_baseline(SourceHealth::Unknown));
        assert!(may_enter_baseline(SourceHealth::Healthy));
        assert!(may_enter_baseline(SourceHealth::QuietDayConfirmed));
    }

    #[test]
    fn no_news_claim_blocked_by_any_unresolved_source() {
        assert!(may_report_no_news(
            &[SourceHealth::Healthy, SourceHealth::QuietDayConfirmed],
            0
        ));
        assert!(!may_report_no_news(
            &[SourceHealth::Healthy, SourceHealth::DropSuspected],
            0
        ));
        assert!(!may_report_no_news(&[SourceHealth::Unknown], 0));
        assert!(!may_report_no_news(&[SourceHealth::FetchFailed], 0));
        // 有条目时本来就不是「没新闻」。
        assert!(!may_report_no_news(&[SourceHealth::Healthy], 3));
    }
}
