//! 发现来源判定：Trending 单独成源、跨来源去重、热度不当入选分。
//!
//! 规格见 `docs/sdd/trending-discovery/spec.md`（移植 Horizon
//! 「GitHub Trending 按语言/时间范围做单独发现来源」形状）。
//! 本模块只做纯判定与校验，不接抓取流水线、不调网络。

/// 来源种类：订阅是用户明确订的，Trending 是发现，两者不混身份。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceKind {
    Subscription,
    Discovery,
}

/// Trending 时间窗。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrendingWindow {
    Daily,
    Weekly,
    Monthly,
}

/// 一次 Trending 发现查询的声明参数，须随条目留痕。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveryQuery {
    /// 编程语言过滤，`None` 为不限语言。
    pub language: Option<String>,
    pub window: TrendingWindow,
}

/// 查询参数是否成立：语言名非空且只含语言名常见字符。
pub fn validate_query(query: &DiscoveryQuery) -> Result<(), String> {
    if let Some(language) = &query.language {
        let trimmed = language.trim();
        if trimmed.is_empty() {
            return Err("语言过滤为空字符串，应为 None 或具体语言".to_string());
        }
        let ok = trimmed
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '#' | '-' | '.'));
        if !ok {
            return Err(format!("语言过滤含非法字符: {language}"));
        }
    }
    Ok(())
}

/// 候选条目：订阅与发现共用形状，靠 `kind` 分身份。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    /// 仓库全名 `owner/name`。
    pub repo: String,
    pub url: String,
    pub kind: SourceKind,
    /// 热度信号（时间窗内新增 star 等），只作信号不当入选分。
    pub heat: u32,
    /// 与用户主题的相关性分，入选只看它与理由。
    pub relevance: u32,
    /// 入选理由，选中时必填。
    pub relevance_reason: String,
    pub selected: bool,
}

/// 跨来源去重键：仓库全名小写去空白，大小写差异不算两个仓库。
pub fn dedup_key(repo: &str) -> String {
    repo.trim().to_ascii_lowercase()
}

fn valid_repo(repo: &str) -> bool {
    let mut parts = repo.trim().split('/');
    match (parts.next(), parts.next(), parts.next()) {
        (Some(owner), Some(name), None) => !owner.is_empty() && !name.is_empty(),
        _ => false,
    }
}

/// 入选分只由相关性决定，热度变化不得改变入选分。
pub fn selection_score(candidate: &Candidate) -> u32 {
    candidate.relevance
}

/// 校验候选池，返回逐条问题；空向量才算通过。
///
/// 规则：仓库全名与 URL 形态成立且互相对应；同去重键出现多次
/// 说明跨来源未去重；选中必须有相关性分与理由，热度再高也不能
/// 单独入选。
pub fn validate_pool(candidates: &[Candidate]) -> Vec<String> {
    let mut problems = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    for candidate in candidates {
        if !valid_repo(&candidate.repo) {
            problems.push(format!("仓库全名形态不成立: {}", candidate.repo));
            continue;
        }
        let expected_url = format!("https://github.com/{}", dedup_key(&candidate.repo));
        if candidate.url.trim().to_ascii_lowercase() != expected_url {
            problems.push(format!(
                "URL 与仓库全名不对应: {} vs {}",
                candidate.url, candidate.repo
            ));
        }
        let key = dedup_key(&candidate.repo);
        if seen.contains(&key) {
            problems.push(format!("跨来源未去重: {}", candidate.repo));
        } else {
            seen.push(key);
        }
        if candidate.selected {
            if candidate.relevance == 0 {
                problems.push(format!(
                    "热度不能单独入选，相关性分为 0: {}",
                    candidate.repo
                ));
            }
            if candidate.relevance_reason.trim().is_empty() {
                problems.push(format!("选中缺入选理由: {}", candidate.repo));
            }
        }
    }
    problems
}

/// 去重合并后的条目：出处种类全保留，热度取最大不叠加。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergedCandidate {
    pub repo: String,
    pub kinds: Vec<SourceKind>,
    pub heat: u32,
    pub relevance: u32,
}

/// 跨来源去重合并：同仓库只留一条，订阅与发现出处都记下；
/// 热度取各来源最大值，叠加会把同一热度数两遍。
pub fn merge_duplicates(candidates: &[Candidate]) -> Vec<MergedCandidate> {
    let mut merged: Vec<MergedCandidate> = Vec::new();
    for candidate in candidates {
        let key = dedup_key(&candidate.repo);
        if let Some(existing) = merged.iter_mut().find(|m| dedup_key(&m.repo) == key) {
            if !existing.kinds.contains(&candidate.kind) {
                existing.kinds.push(candidate.kind);
            }
            existing.heat = existing.heat.max(candidate.heat);
            existing.relevance = existing.relevance.max(candidate.relevance);
        } else {
            merged.push(MergedCandidate {
                repo: candidate.repo.clone(),
                kinds: vec![candidate.kind],
                heat: candidate.heat,
                relevance: candidate.relevance,
            });
        }
    }
    merged
}

/// 发现条目在入选中的占比上限：不得超过一半，防 Trending 淹没订阅。
pub fn discovery_share_ok(selected_discovery: usize, selected_total: usize) -> bool {
    selected_discovery * 2 <= selected_total
}

#[cfg(test)]
mod tests {
    use super::*;

    fn candidate(repo: &str, kind: SourceKind, heat: u32, relevance: u32) -> Candidate {
        Candidate {
            repo: repo.to_string(),
            url: format!("https://github.com/{repo}"),
            kind,
            heat,
            relevance,
            relevance_reason: "与 Rust 主题相关".to_string(),
            selected: true,
        }
    }

    #[test]
    fn query_language_validated() {
        let ok = DiscoveryQuery {
            language: Some("Rust".to_string()),
            window: TrendingWindow::Weekly,
        };
        assert!(validate_query(&ok).is_ok());
        let empty = DiscoveryQuery {
            language: Some(" ".to_string()),
            window: TrendingWindow::Daily,
        };
        assert!(validate_query(&empty).is_err());
        let none = DiscoveryQuery {
            language: None,
            window: TrendingWindow::Monthly,
        };
        assert!(validate_query(&none).is_ok());
    }

    #[test]
    fn heat_alone_cannot_select() {
        let hot = candidate("a/b", SourceKind::Discovery, 9999, 0);
        assert_eq!(selection_score(&hot), 0);
        assert!(!validate_pool(&[hot]).is_empty());
    }

    #[test]
    fn heat_change_does_not_change_selection_score() {
        let low = candidate("a/b", SourceKind::Discovery, 1, 50);
        let high = candidate("a/b", SourceKind::Discovery, 10000, 50);
        assert_eq!(selection_score(&low), selection_score(&high));
    }

    #[test]
    fn selected_needs_reason() {
        let mut c = candidate("a/b", SourceKind::Subscription, 0, 50);
        c.relevance_reason = String::new();
        assert!(!validate_pool(&[c]).is_empty());
    }

    #[test]
    fn duplicate_across_sources_flagged_case_insensitive() {
        let pool = vec![
            candidate("Foo/Bar", SourceKind::Subscription, 0, 50),
            candidate("foo/bar", SourceKind::Discovery, 500, 50),
        ];
        assert!(!validate_pool(&pool).is_empty());
    }

    #[test]
    fn merge_keeps_both_kinds_and_max_heat() {
        let pool = vec![
            candidate("Foo/Bar", SourceKind::Subscription, 0, 40),
            candidate("foo/bar", SourceKind::Discovery, 500, 60),
            candidate("x/y", SourceKind::Discovery, 10, 30),
        ];
        let merged = merge_duplicates(&pool);
        assert_eq!(merged.len(), 2);
        assert_eq!(merged[0].kinds.len(), 2);
        assert_eq!(merged[0].heat, 500);
        assert_eq!(merged[0].relevance, 60);
    }

    #[test]
    fn bad_repo_and_url_mismatch_flagged() {
        let mut c = candidate("noslash", SourceKind::Discovery, 1, 50);
        assert!(!validate_pool(&[c.clone()]).is_empty());
        c.repo = "a/b".to_string();
        c.url = "https://github.com/a/other".to_string();
        assert!(!validate_pool(&[c]).is_empty());
    }

    #[test]
    fn discovery_share_capped_at_half() {
        assert!(discovery_share_ok(2, 4));
        assert!(discovery_share_ok(0, 0));
        assert!(!discovery_share_ok(3, 4));
    }
}
