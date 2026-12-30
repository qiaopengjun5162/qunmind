//! 同题聚类 + 分项评分纯判定：URL 规范化去重键、近重复标题聚类、
//! 可解释 breakdown。
//!
//! 规格见 `docs/sdd/story-cluster/spec.md`（借 briefwire 聚类与分项
//! 评分形状，Rust 纯函数无新依赖）。本模块只做纯判定，不抓取、
//! 不持久化、不改 export-items 与日报排序；默认影子模式只出簇与
//! breakdown，不启用排序，阈值与权重待真实日报样本校准。

use std::collections::{BTreeSet, HashSet};

/// 追踪参数清单（规格 AC-1 显式登记）：清单外参数一律保留，
/// 防误剥 `id`/`page` 等有意义参数。`utm_` 前缀参数另行全剥。
pub const TRACKING_PARAMS: &[&str] = &[
    "fbclid", "gclid", "dclid", "msclkid", "ref", "ref_src", "spm", "mc_cid", "mc_eid", "igshid",
    "_hsenc", "_hsmi", "vero_id",
];

/// 误并/漏并回归种子集（规格 AC-7）：(标题甲, 标题乙, 应否同簇)。
/// 改阈值先跑本集；真实误并/漏并出现时逐条登记扩充。
pub const REGRESSION_TITLE_PAIRS: &[(&str, &str, bool)] = &[
    (
        "OpenAI releases GPT-5 model for developers",
        "OpenAI releases GPT-5 model for developers today",
        true,
    ),
    (
        "OpenAI releases GPT-5 model for developers",
        "OpenAI releases GPT-5 pricing for enterprises",
        false,
    ),
    (
        "太音古琴减字谱平台正式上线",
        "太音古琴减字谱平台正式上线啦",
        true,
    ),
    (
        "太音古琴减字谱平台正式上线",
        "太音古琴减字谱识别模型发布",
        false,
    ),
];

/// 聚类与评分配置：阈值与权重显式登记在规格里，改动须改规格。
#[derive(Debug, Clone, PartialEq)]
pub struct ClusterConfig {
    /// 标题混合相似度阈值（token 与 trigram Jaccard 各占一半）。
    pub similarity_threshold: f64,
    /// 参与标题聚类的最短标题字符数（去空白后），低于此只按 URL 去重。
    pub min_title_chars: usize,
    pub authority_weight: f64,
    /// 每命中一个主题关键词的权重，最多计 3 个命中。
    pub keyword_weight: f64,
    pub recency_weight: f64,
    /// 时效指数衰减常数（小时）。
    pub recency_tau_hours: f64,
    pub heat_weight: f64,
    /// 多源印证权重：`权重 × (独立来源数 - 1)`，独立来源数封顶 5。
    pub corroboration_weight: f64,
    /// 影子模式：只出簇与 breakdown，拒绝按分排序（规格「影子模式」）。
    pub shadow_mode: bool,
}

impl Default for ClusterConfig {
    fn default() -> Self {
        Self {
            similarity_threshold: 0.65,
            min_title_chars: 8,
            authority_weight: 1.0,
            keyword_weight: 2.0,
            recency_weight: 3.0,
            recency_tau_hours: 48.0,
            heat_weight: 1.0,
            corroboration_weight: 2.0,
            shadow_mode: true,
        }
    }
}

/// 一条待聚类素材。`preference_score` 由调用方填既有
/// `source_preference_score`（官方优先，本模块不新造偏好序）；
/// 转载条用 `origin_source` 声明源头，印证只数独立来源（AC-5）。
#[derive(Debug, Clone, PartialEq)]
pub struct ClusterItem {
    pub source: String,
    pub title: String,
    /// 原始 URL，展示与回链用；去重键另行规范化（AC-1）。
    pub url: String,
    pub summary: Option<String>,
    /// 讨论链接（如 HN/群讨论），与原文链接双面保留（AC-3）。
    pub discussion_url: Option<String>,
    pub preference_score: i64,
    /// 转载源头来源名；None 表示自身即独立来源。
    pub origin_source: Option<String>,
    /// 距今小时数，缺失时时效项记 0 并标注（AC-4）。
    pub age_hours: Option<f64>,
    /// 热度原始值（如源站 score），缺失时热度项记 0 并标注。
    pub heat: Option<f64>,
}

impl ClusterItem {
    fn independent_source_key(&self) -> &str {
        self.origin_source.as_deref().unwrap_or(&self.source)
    }
}

/// 一簇同题条目：代表条 + 全部成员（转载不丢弃，可回溯）。
#[derive(Debug, Clone, PartialEq)]
pub struct StoryCluster {
    /// 代表条在 `members` 中的下标（偏好分最高，同分取先到者）。
    pub representative: usize,
    pub members: Vec<ClusterItem>,
    /// 任一成员 URL 已被巡检台账判定则整簇标已判定（AC-6）。
    pub judged: bool,
}

impl StoryCluster {
    pub fn representative_item(&self) -> &ClusterItem {
        &self.members[self.representative]
    }

    /// 官方摘要面：代表条摘要优先，缺时取偏好序最高的非空摘要。
    pub fn summary(&self) -> Option<&str> {
        if let Some(summary) = self
            .representative_item()
            .summary
            .as_deref()
            .filter(|s| !s.trim().is_empty())
        {
            return Some(summary);
        }
        self.members
            .iter()
            .filter_map(|item| {
                item.summary
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .map(|s| (item.preference_score, s))
            })
            .max_by_key(|(score, _)| *score)
            .map(|(_, summary)| summary)
    }

    /// 全部成员原始 URL（export-items 接线时全保留，AC-6）。
    pub fn member_urls(&self) -> Vec<&str> {
        self.members.iter().map(|item| item.url.as_str()).collect()
    }

    /// 讨论链接面（去重保序，AC-3）。
    pub fn discussion_urls(&self) -> Vec<&str> {
        let mut seen = HashSet::new();
        self.members
            .iter()
            .filter_map(|item| item.discussion_url.as_deref())
            .filter(|url| seen.insert(*url))
            .collect()
    }

    /// 独立来源数：转载声明源头者与源头同键；规范化 URL 相同者
    /// 恒为同一独立来源（AC-5）。
    pub fn independent_source_count(&self) -> usize {
        let mut keys: Vec<(String, String)> = Vec::new();
        for item in &self.members {
            let url_key = normalize_url(&item.url);
            if keys.iter().any(|(_, seen_url)| *seen_url == url_key) {
                continue;
            }
            keys.push((item.independent_source_key().to_string(), url_key));
        }
        keys.iter()
            .map(|(source, _)| source.as_str())
            .collect::<HashSet<_>>()
            .len()
    }
}

/// 分项评分（AC-4）：总分 = 各项之和，缺数据项记 0 并在
/// `missing` 标注，不得用总分冒充逐项已知。
#[derive(Debug, Clone, PartialEq)]
pub struct ScoreBreakdown {
    pub authority: f64,
    pub keyword: f64,
    pub recency: f64,
    pub heat: f64,
    pub corroboration: f64,
    pub total: f64,
    pub missing: Vec<&'static str>,
}

/// URL 规范化去重键（AC-1）：剥追踪参数、scheme/host 小写、
/// 去尾斜杠与默认端口、去 fragment、保留参数排序；
/// arXiv pdf 归一到 abs 且去版本号。原始 URL 不受影响。
pub fn normalize_url(url: &str) -> String {
    let without_fragment = url.split('#').next().unwrap_or(url);
    let (scheme, rest) = match without_fragment.split_once("://") {
        Some((scheme, rest)) => (scheme.to_ascii_lowercase(), rest),
        None => (String::new(), without_fragment),
    };
    let (authority, path_and_query) = match rest.find(['/', '?']) {
        Some(index) => (&rest[..index], &rest[index..]),
        None => (rest, ""),
    };
    let host_port = authority.rsplit('@').next().unwrap_or(authority);
    let (host, port) = match host_port.rsplit_once(':') {
        Some((host, port)) if port.chars().all(|c| c.is_ascii_digit()) && !port.is_empty() => {
            (host, Some(port))
        }
        _ => (host_port, None),
    };
    let host = host.to_ascii_lowercase();
    let port = port.filter(|port| {
        !((scheme == "http" && *port == "80") || (scheme == "https" && *port == "443"))
    });

    let (path, query) = match path_and_query.split_once('?') {
        Some((path, query)) => (path, Some(query)),
        None => (path_and_query, None),
    };
    let mut path = path.trim_end_matches('/').to_string();
    if host == "arxiv.org" || host == "www.arxiv.org" {
        path = normalize_arxiv_path(&path);
    }

    let mut kept_params: Vec<&str> = query
        .map(|query| {
            query
                .split('&')
                .filter(|param| !param.is_empty())
                .filter(|param| {
                    let key = param
                        .split('=')
                        .next()
                        .unwrap_or(param)
                        .to_ascii_lowercase();
                    !key.starts_with("utm_") && !TRACKING_PARAMS.contains(&key.as_str())
                })
                .collect()
        })
        .unwrap_or_default();
    kept_params.sort_unstable();

    let mut normalized = String::new();
    if !scheme.is_empty() {
        normalized.push_str(&scheme);
        normalized.push_str("://");
    }
    normalized.push_str(&host);
    if let Some(port) = port {
        normalized.push(':');
        normalized.push_str(port);
    }
    normalized.push_str(&path);
    if !kept_params.is_empty() {
        normalized.push('?');
        normalized.push_str(&kept_params.join("&"));
    }
    normalized
}

/// arXiv 路径归一：`/pdf/<id>[.pdf]` 与 `/abs/<id>` 同键，去版本号。
fn normalize_arxiv_path(path: &str) -> String {
    let id = path
        .strip_prefix("/pdf/")
        .or_else(|| path.strip_prefix("/abs/"));
    let Some(id) = id else {
        return path.to_string();
    };
    let id = id.strip_suffix(".pdf").unwrap_or(id);
    let id = match id.rsplit_once('v') {
        Some((base, version))
            if !base.is_empty()
                && !version.is_empty()
                && version.chars().all(|c| c.is_ascii_digit())
                && base.chars().last().is_some_and(|c| c.is_ascii_digit()) =>
        {
            base
        }
        _ => id,
    };
    format!("/abs/{id}")
}

/// 标题 token：小写后按非字母数字切分；CJK 字符逐字成 token
/// （中文口径待样本验证，见规格缺口）。
fn title_tokens(title: &str) -> BTreeSet<String> {
    let mut tokens = BTreeSet::new();
    let mut current = String::new();
    for ch in title.chars() {
        if is_cjk(ch) {
            if !current.is_empty() {
                tokens.insert(std::mem::take(&mut current));
            }
            tokens.insert(ch.to_string());
        } else if ch.is_alphanumeric() {
            current.extend(ch.to_lowercase());
        } else if !current.is_empty() {
            tokens.insert(std::mem::take(&mut current));
        }
    }
    if !current.is_empty() {
        tokens.insert(current);
    }
    tokens
}

fn is_cjk(ch: char) -> bool {
    matches!(ch, '\u{4e00}'..='\u{9fff}' | '\u{3400}'..='\u{4dbf}')
}

/// 字符 trigram 集合：去空白标点、小写后的连续三字符。
fn title_trigrams(title: &str) -> BTreeSet<String> {
    let chars: Vec<char> = title
        .chars()
        .filter(|ch| ch.is_alphanumeric())
        .flat_map(|ch| ch.to_lowercase())
        .collect();
    chars
        .windows(3)
        .map(|window| window.iter().collect())
        .collect()
}

fn jaccard<T: Ord>(a: &BTreeSet<T>, b: &BTreeSet<T>) -> f64 {
    if a.is_empty() && b.is_empty() {
        return 0.0;
    }
    let intersection = a.intersection(b).count() as f64;
    let union = a.union(b).count() as f64;
    intersection / union
}

/// 标题混合相似度：token Jaccard 与字符 trigram Jaccard 各占一半。
pub fn title_similarity(a: &str, b: &str) -> f64 {
    let token_score = jaccard(&title_tokens(a), &title_tokens(b));
    let trigram_score = jaccard(&title_trigrams(a), &title_trigrams(b));
    (token_score + trigram_score) / 2.0
}

fn title_eligible(title: &str, config: &ClusterConfig) -> bool {
    title.chars().filter(|ch| !ch.is_whitespace()).count() >= config.min_title_chars
}

/// 聚类（AC-2/3/6）：规范化 URL 相同直接同簇，URL 不同时标题
/// 相似度达阈值才同簇；空/超短标题只按 URL 去重。成员顺序与
/// 簇顺序保持输入序；已判定 URL 命中任一成员整簇标已判定。
pub fn cluster_items(
    items: Vec<ClusterItem>,
    judged_urls: &HashSet<String>,
    config: &ClusterConfig,
) -> Vec<StoryCluster> {
    let judged_keys: HashSet<String> = judged_urls.iter().map(|url| normalize_url(url)).collect();
    let url_keys: Vec<String> = items.iter().map(|item| normalize_url(&item.url)).collect();

    // 并查集：同规范化 URL 或标题近重复则合并。
    let mut parent: Vec<usize> = (0..items.len()).collect();
    fn find(parent: &mut [usize], mut index: usize) -> usize {
        while parent[index] != index {
            parent[index] = parent[parent[index]];
            index = parent[index];
        }
        index
    }
    for i in 0..items.len() {
        for j in (i + 1)..items.len() {
            let same_url = url_keys[i] == url_keys[j];
            let near_duplicate_title = title_eligible(&items[i].title, config)
                && title_eligible(&items[j].title, config)
                && title_similarity(&items[i].title, &items[j].title)
                    >= config.similarity_threshold;
            if same_url || near_duplicate_title {
                let (root_i, root_j) = (find(&mut parent, i), find(&mut parent, j));
                if root_i != root_j {
                    parent[root_j.max(root_i)] = root_j.min(root_i);
                }
            }
        }
    }

    let mut cluster_order: Vec<usize> = Vec::new();
    let mut grouped: Vec<Vec<usize>> = Vec::new();
    for index in 0..items.len() {
        let root = find(&mut parent, index);
        match cluster_order.iter().position(|seen| *seen == root) {
            Some(position) => grouped[position].push(index),
            None => {
                cluster_order.push(root);
                grouped.push(vec![index]);
            }
        }
    }

    let mut items: Vec<Option<ClusterItem>> = items.into_iter().map(Some).collect();
    grouped
        .into_iter()
        .map(|indices| {
            let judged = indices
                .iter()
                .any(|index| judged_keys.contains(&url_keys[*index]));
            let members: Vec<ClusterItem> = indices
                .into_iter()
                .map(|index| items[index].take().expect("each item grouped once"))
                .collect();
            // 代表条：偏好分最高（既有 source_preference_score），同分取先到者。
            let representative = members
                .iter()
                .enumerate()
                .max_by_key(|(index, item)| (item.preference_score, std::cmp::Reverse(*index)))
                .map(|(index, _)| index)
                .unwrap_or(0);
            StoryCluster {
                representative,
                members,
                judged,
            }
        })
        .collect()
}

/// 分项评分（AC-4/5）：逐项可复核，缺数据记 0 并标注；
/// 热度取簇内最大值、印证只数独立来源，转载不重复加分。
pub fn score_cluster(
    cluster: &StoryCluster,
    topic_keywords: &[String],
    config: &ClusterConfig,
) -> ScoreBreakdown {
    let mut missing = Vec::new();

    let authority = config.authority_weight * cluster.representative_item().preference_score as f64;

    let keyword = if topic_keywords.is_empty() {
        missing.push("keyword");
        0.0
    } else {
        let haystack = format!(
            "{} {}",
            cluster.representative_item().title,
            cluster.summary().unwrap_or("")
        )
        .to_lowercase();
        let hits = topic_keywords
            .iter()
            .filter(|keyword| {
                !keyword.trim().is_empty() && haystack.contains(&keyword.to_lowercase())
            })
            .count()
            .min(3);
        config.keyword_weight * hits as f64
    };

    let recency = match cluster
        .members
        .iter()
        .filter_map(|item| item.age_hours)
        .reduce(f64::min)
    {
        Some(age_hours) if config.recency_tau_hours > 0.0 => {
            config.recency_weight * (-age_hours.max(0.0) / config.recency_tau_hours).exp()
        }
        _ => {
            missing.push("recency");
            0.0
        }
    };

    let heat = match cluster
        .members
        .iter()
        .filter_map(|item| item.heat)
        .reduce(f64::max)
    {
        Some(max_heat) => config.heat_weight * (1.0 + max_heat.max(0.0)).ln(),
        None => {
            missing.push("heat");
            0.0
        }
    };

    let independent = cluster.independent_source_count().min(5);
    let corroboration = config.corroboration_weight * independent.saturating_sub(1) as f64;

    ScoreBreakdown {
        authority,
        keyword,
        recency,
        heat,
        corroboration,
        total: authority + keyword + recency + heat + corroboration,
        missing,
    }
}

/// 按总分排序：影子模式下拒绝启用排序（规格「影子模式」），
/// 校准完成并显式关闭影子模式后才可调用。
pub fn rank_clusters(
    mut scored: Vec<(StoryCluster, ScoreBreakdown)>,
    config: &ClusterConfig,
) -> Result<Vec<(StoryCluster, ScoreBreakdown)>, String> {
    if config.shadow_mode {
        return Err("影子模式未启用排序：先用真实日报样本校准阈值与权重并回写规格".to_string());
    }
    scored.sort_by(|a, b| {
        b.1.total
            .partial_cmp(&a.1.total)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    Ok(scored)
}

/// 宣称校验（AC-7）：启发式聚类不得宣称绝对无重复。
pub fn validate_claim(claim: &str) -> Vec<String> {
    const FORBIDDEN: &[&str] = &[
        "无重复",
        "已去重",
        "完全去重",
        "零重复",
        "no duplicates",
        "deduplicated",
    ];
    let lowered = claim.to_lowercase();
    FORBIDDEN
        .iter()
        .filter(|phrase| lowered.contains(&phrase.to_lowercase()))
        .map(|phrase| format!("宣称含「{phrase}」：相似度聚类是启发式，只能报簇数、成员数与阈值"))
        .collect()
}

/// 合规汇报行（AC-7）：只报簇数、成员数与阈值。
pub fn cluster_report_line(clusters: &[StoryCluster], config: &ClusterConfig) -> String {
    let members: usize = clusters.iter().map(|cluster| cluster.members.len()).sum();
    let mode = if config.shadow_mode {
        "影子模式，未启用排序"
    } else {
        "已启用排序"
    };
    format!(
        "同题聚类：{} 簇、{} 成员，标题相似度阈值 {:.2}（{}）",
        clusters.len(),
        members,
        config.similarity_threshold,
        mode
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(source: &str, title: &str, url: &str, preference_score: i64) -> ClusterItem {
        ClusterItem {
            source: source.to_string(),
            title: title.to_string(),
            url: url.to_string(),
            summary: None,
            discussion_url: None,
            preference_score,
            origin_source: None,
            age_hours: None,
            heat: None,
        }
    }

    #[test]
    fn tracking_params_stripped_but_meaningful_params_kept() {
        // AC-1：utm/fbclid/ref 剥除后同键，id 参数保留不同键。
        assert_eq!(
            normalize_url("https://Example.com/post/?utm_source=x&fbclid=abc&ref=hn"),
            normalize_url("https://example.com/post")
        );
        assert_ne!(
            normalize_url("https://example.com/post?id=1"),
            normalize_url("https://example.com/post?id=2")
        );
        assert_eq!(
            normalize_url("https://example.com:443/post/?page=2&utm_medium=m"),
            "https://example.com/post?page=2"
        );
    }

    #[test]
    fn arxiv_pdf_and_abs_share_key() {
        // AC-1：arXiv pdf v2 与 abs 同键。
        assert_eq!(
            normalize_url("https://arxiv.org/pdf/2401.12345v2"),
            normalize_url("https://arxiv.org/abs/2401.12345")
        );
        assert_eq!(
            normalize_url("https://www.arxiv.org/pdf/2401.12345v10.pdf"),
            "https://www.arxiv.org/abs/2401.12345"
        );
    }

    #[test]
    fn official_and_repost_form_one_cluster_with_both_faces() {
        // AC-2/3 核心样本：官方版+转载版只出一簇，代表为官方，
        // 讨论链接与转载链接都在成员列表，原始 URL 不被规范化改写。
        let mut official = item(
            "official_blog",
            "OpenAI releases GPT-5 model for developers",
            "https://openai.com/blog/gpt-5?utm_source=rss",
            5,
        );
        official.summary = Some("官方摘要".to_string());
        let mut repost = item(
            "web3_media",
            "OpenAI releases GPT-5 model for developers today",
            "https://media.example.com/gpt-5-repost",
            0,
        );
        repost.origin_source = Some("official_blog".to_string());
        repost.discussion_url = Some("https://news.ycombinator.com/item?id=1".to_string());

        let clusters = cluster_items(
            vec![repost, official],
            &HashSet::new(),
            &ClusterConfig::default(),
        );
        assert_eq!(clusters.len(), 1);
        let cluster = &clusters[0];
        assert_eq!(cluster.representative_item().source, "official_blog");
        assert_eq!(cluster.summary(), Some("官方摘要"));
        assert_eq!(
            cluster.member_urls(),
            vec![
                "https://media.example.com/gpt-5-repost",
                "https://openai.com/blog/gpt-5?utm_source=rss"
            ]
        );
        assert_eq!(
            cluster.discussion_urls(),
            vec!["https://news.ycombinator.com/item?id=1"]
        );
    }

    #[test]
    fn similar_but_different_event_and_empty_title_do_not_merge() {
        // AC-2：低于阈值不误并；空标题不靠标题并簇。
        let config = ClusterConfig::default();
        let clusters = cluster_items(
            vec![
                item(
                    "a",
                    "OpenAI releases GPT-5 model for developers",
                    "https://a.example.com/1",
                    0,
                ),
                item(
                    "b",
                    "OpenAI releases GPT-5 pricing for enterprises",
                    "https://b.example.com/2",
                    0,
                ),
                item("c", "", "https://c.example.com/3", 0),
                item("d", "", "https://d.example.com/4", 0),
            ],
            &HashSet::new(),
            &config,
        );
        assert_eq!(clusters.len(), 4);
    }

    #[test]
    fn same_normalized_url_merges_even_with_short_title() {
        let clusters = cluster_items(
            vec![
                item("a", "短题", "https://example.com/post?utm_source=x", 0),
                item("b", "短题", "https://example.com/post/", 1),
            ],
            &HashSet::new(),
            &ClusterConfig::default(),
        );
        assert_eq!(clusters.len(), 1);
        assert_eq!(clusters[0].independent_source_count(), 1);
    }

    #[test]
    fn breakdown_sums_to_total_and_marks_missing() {
        // AC-4：各项和 = 总分；缺热度该项 0 且标注。
        let mut official = item(
            "official_blog",
            "Rust async runtime release notes",
            "https://blog.rust-lang.org/release",
            5,
        );
        official.age_hours = Some(0.0);
        let clusters = cluster_items(vec![official], &HashSet::new(), &ClusterConfig::default());
        let breakdown = score_cluster(
            &clusters[0],
            &["rust".to_string()],
            &ClusterConfig::default(),
        );
        assert_eq!(breakdown.authority, 5.0);
        assert_eq!(breakdown.keyword, 2.0);
        assert_eq!(breakdown.recency, 3.0);
        assert_eq!(breakdown.heat, 0.0);
        assert_eq!(breakdown.missing, vec!["heat"]);
        assert_eq!(
            breakdown.total,
            breakdown.authority
                + breakdown.keyword
                + breakdown.recency
                + breakdown.heat
                + breakdown.corroboration
        );
    }

    #[test]
    fn repost_does_not_inflate_corroboration_but_independent_source_does() {
        // AC-5：转载不增加印证分；两个独立来源印证分高于单源。
        let config = ClusterConfig::default();
        let official = item(
            "official_blog",
            "OpenAI releases GPT-5 model for developers",
            "https://openai.com/blog/gpt-5",
            5,
        );
        let mut repost = item(
            "web3_media",
            "OpenAI releases GPT-5 model for developers today",
            "https://media.example.com/gpt-5",
            0,
        );
        repost.origin_source = Some("official_blog".to_string());
        let with_repost = cluster_items(vec![official.clone(), repost], &HashSet::new(), &config);
        assert_eq!(with_repost.len(), 1);
        assert_eq!(
            score_cluster(&with_repost[0], &[], &config).corroboration,
            0.0
        );

        let independent = item(
            "hacker_news",
            "OpenAI releases GPT-5 model for developers today",
            "https://news.ycombinator.com/item?id=2",
            0,
        );
        let with_independent = cluster_items(vec![official, independent], &HashSet::new(), &config);
        assert_eq!(with_independent.len(), 1);
        assert_eq!(
            score_cluster(&with_independent[0], &[], &config).corroboration,
            config.corroboration_weight
        );
    }

    #[test]
    fn judged_member_url_marks_whole_cluster() {
        // AC-6：已判定成员 URL 使整簇标已判定。
        let judged: HashSet<String> = ["https://media.example.com/gpt-5?utm_source=x".to_string()]
            .into_iter()
            .collect();
        let clusters = cluster_items(
            vec![
                item(
                    "official_blog",
                    "OpenAI releases GPT-5 model for developers",
                    "https://openai.com/blog/gpt-5",
                    5,
                ),
                item(
                    "web3_media",
                    "OpenAI releases GPT-5 model for developers today",
                    "https://media.example.com/gpt-5",
                    0,
                ),
            ],
            &judged,
            &ClusterConfig::default(),
        );
        assert_eq!(clusters.len(), 1);
        assert!(clusters[0].judged);
    }

    #[test]
    fn absolute_dedup_claim_is_rejected_and_report_is_bounded() {
        // AC-7：宣称「无重复」被拒绝；汇报只报簇数/成员数/阈值。
        assert!(!validate_claim("日报已去重无重复").is_empty());
        let clusters = cluster_items(
            vec![item(
                "a",
                "Rust async runtime release notes",
                "https://a.example.com/1",
                0,
            )],
            &HashSet::new(),
            &ClusterConfig::default(),
        );
        let line = cluster_report_line(&clusters, &ClusterConfig::default());
        assert!(validate_claim(&line).is_empty(), "{line}");
        assert!(line.contains("1 簇") && line.contains("影子模式"), "{line}");
    }

    #[test]
    fn shadow_mode_refuses_ranking() {
        let config = ClusterConfig::default();
        let clusters = cluster_items(
            vec![item(
                "a",
                "Rust async runtime release notes",
                "https://a.example.com/1",
                0,
            )],
            &HashSet::new(),
            &config,
        );
        let scored: Vec<_> = clusters
            .into_iter()
            .map(|cluster| {
                let breakdown = score_cluster(&cluster, &[], &config);
                (cluster, breakdown)
            })
            .collect();
        assert!(rank_clusters(scored, &config).is_err());
    }

    #[test]
    fn regression_title_pairs_hold_at_default_threshold() {
        // AC-7：回归集在默认阈值下判定不漂移。
        let config = ClusterConfig::default();
        for (a, b, should_merge) in REGRESSION_TITLE_PAIRS {
            let similarity = title_similarity(a, b);
            assert_eq!(
                similarity >= config.similarity_threshold,
                *should_merge,
                "{a} vs {b}: similarity {similarity:.3}"
            );
        }
    }
}
