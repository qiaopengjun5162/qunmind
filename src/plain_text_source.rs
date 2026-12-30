//! 纯文本变更信源判定：无 RSS 页面只报变化行，变化才成条。
//!
//! 规格见 `docs/sdd/plain-text-source/spec.md`（移植 FreshRSS
//! 纯文本文件信源形状）。本模块只做纯判定，不抓取、不持久化。

/// 纯文本信源声明。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlainTextSource {
    pub name: String,
    pub url: String,
    /// 为什么没有 RSS（有 RSS 就应走 RSS，不得冒充）。
    pub no_rss_reason: String,
    pub has_rss: bool,
    /// 单次变化行上报上限，超限只报摘要并标注截断。
    pub max_report_lines: usize,
}

pub fn validate_source(source: &PlainTextSource) -> Vec<String> {
    let mut problems = Vec::new();
    if source.name.trim().is_empty() {
        problems.push("信源未具名".to_string());
    }
    if !(source.url.starts_with("https://") || source.url.starts_with("http://")) {
        problems.push(format!("URL 非 http(s): {}", source.url));
    }
    if source.has_rss {
        problems.push("已有 RSS 应走 RSS，不得冒充纯文本信源".to_string());
    }
    if source.no_rss_reason.trim().is_empty() {
        problems.push("未声明无 RSS 理由".to_string());
    }
    if source.max_report_lines == 0 {
        problems.push("变化行上报上限为 0".to_string());
    }
    problems
}

/// 一次抓取快照。哈希由抓取层声明，本模块只核对声明自洽。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    pub fetched_at: String,
    pub content: String,
    /// 抓取层声明的内容哈希（与 `content_hash` 口径一致）。
    pub declared_hash: String,
    pub fetch_ok: bool,
}

/// 简单内容哈希（FNV-1a），只作变更核对不当安全用途。
pub fn content_hash(content: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in normalize(content).bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

/// 归一：行尾空白与空行不算变化。
fn normalize(content: &str) -> String {
    content
        .lines()
        .map(str::trim_end)
        .filter(|line| !line.trim().is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

fn lines_of(content: &str) -> Vec<String> {
    normalize(content)
        .lines()
        .map(str::to_string)
        .collect()
}

/// diff 结果：只含变化行。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangeReport {
    pub added: Vec<String>,
    pub removed: Vec<String>,
    /// 超上限截断时为 true，计数仍保留全量。
    pub truncated: bool,
    pub total_changed: usize,
}

impl ChangeReport {
    pub fn is_empty(&self) -> bool {
        self.total_changed == 0
    }
}

/// 与上一版 diff。`previous` 为 None 是首次抓取，只建基线。
pub fn diff_snapshots(
    source: &PlainTextSource,
    previous: Option<&Snapshot>,
    current: &Snapshot,
) -> Result<Option<ChangeReport>, String> {
    let problems = validate_source(source);
    if !problems.is_empty() {
        return Err(problems.join("；"));
    }
    if !current.fetch_ok {
        return Err("抓取失败不得覆盖基线".to_string());
    }
    if current.fetched_at.trim().is_empty() {
        return Err("快照缺抓取时间".to_string());
    }
    if current.declared_hash != content_hash(&current.content) {
        return Err("声明哈希与内容不一致".to_string());
    }
    let Some(previous) = previous else {
        return Ok(None);
    };
    if previous.declared_hash != content_hash(&previous.content) {
        return Err("基线哈希与内容不一致".to_string());
    }
    if normalize(&current.content).is_empty() && !normalize(&previous.content).is_empty() {
        return Err("空内容疑似抓取异常，不得冒充全删".to_string());
    }
    let old = lines_of(&previous.content);
    let new = lines_of(&current.content);
    let added: Vec<String> = new.iter().filter(|l| !old.contains(l)).cloned().collect();
    let removed: Vec<String> = old.iter().filter(|l| !new.contains(l)).cloned().collect();
    let total = added.len() + removed.len();
    let limit = source.max_report_lines;
    let truncated = total > limit;
    let (added, removed) = if truncated {
        let keep_added = added.len().min(limit);
        let keep_removed = limit.saturating_sub(keep_added).min(removed.len());
        (
            added.into_iter().take(keep_added).collect(),
            removed.into_iter().take(keep_removed).collect(),
        )
    } else {
        (added, removed)
    };
    Ok(Some(ChangeReport {
        added,
        removed,
        truncated,
        total_changed: total,
    }))
}

/// 成条闸门：无变化不得成条，绕过 diff 不得成条。
pub fn may_emit(report: Option<&ChangeReport>, claimed_changed: bool) -> Result<(), String> {
    let Some(report) = report else {
        return Err("首次基线或无 diff 不得成条".to_string());
    };
    if report.is_empty() && claimed_changed {
        return Err("内容未变不得宣称变化".to_string());
    }
    if report.is_empty() {
        return Err("无变化生成零条目".to_string());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source() -> PlainTextSource {
        PlainTextSource {
            name: "平台规则页".to_string(),
            url: "https://example.com/rules.txt".to_string(),
            no_rss_reason: "官方只提供网页无 RSS".to_string(),
            has_rss: false,
            max_report_lines: 20,
        }
    }

    fn snap(content: &str) -> Snapshot {
        Snapshot {
            fetched_at: "2026-12-30T09:00:00+08:00".to_string(),
            content: content.to_string(),
            declared_hash: content_hash(content),
            fetch_ok: true,
        }
    }

    #[test]
    fn rss_page_cannot_pose_as_plain_text() {
        let mut s = source();
        s.has_rss = true;
        assert!(!validate_source(&s).is_empty());
        s.has_rss = false;
        s.no_rss_reason = String::new();
        assert!(!validate_source(&s).is_empty());
    }

    #[test]
    fn first_fetch_only_baseline() {
        let report = diff_snapshots(&source(), None, &snap("a\nb")).unwrap();
        assert!(report.is_none());
        assert!(may_emit(report.as_ref(), true).is_err());
    }

    #[test]
    fn only_changed_lines_reported() {
        let report = diff_snapshots(&source(), Some(&snap("a\nb\nc")), &snap("a\nb2\nc\nd"))
            .unwrap()
            .unwrap();
        assert_eq!(report.added, vec!["b2".to_string(), "d".to_string()]);
        assert_eq!(report.removed, vec!["b".to_string()]);
        assert!(may_emit(Some(&report), true).is_ok());
    }

    #[test]
    fn unchanged_emits_nothing() {
        let report = diff_snapshots(&source(), Some(&snap("a\nb")), &snap("a\nb"))
            .unwrap()
            .unwrap();
        assert!(report.is_empty());
        assert!(may_emit(Some(&report), false).is_err());
        assert!(may_emit(Some(&report), true).is_err());
    }

    #[test]
    fn whitespace_only_diff_is_not_change() {
        let report = diff_snapshots(&source(), Some(&snap("a\nb")), &snap("a  \n\nb\t\n"))
            .unwrap()
            .unwrap();
        assert!(report.is_empty());
    }

    #[test]
    fn hash_mismatch_rejected() {
        let mut current = snap("a");
        current.declared_hash = "deadbeef".to_string();
        assert!(diff_snapshots(&source(), Some(&snap("a")), &current).is_err());
    }

    #[test]
    fn failed_fetch_and_empty_page_do_not_overwrite() {
        let mut failed = snap("");
        failed.fetch_ok = false;
        assert!(diff_snapshots(&source(), Some(&snap("a")), &failed).is_err());
        assert!(diff_snapshots(&source(), Some(&snap("a")), &snap("")).is_err());
    }

    #[test]
    fn over_limit_truncates_with_total_kept() {
        let mut s = source();
        s.max_report_lines = 2;
        let report = diff_snapshots(&s, Some(&snap("a")), &snap("a\nb\nc\nd"))
            .unwrap()
            .unwrap();
        assert!(report.truncated);
        assert_eq!(report.total_changed, 3);
        assert_eq!(report.added.len() + report.removed.len(), 2);
    }

    #[test]
    fn bad_source_rejected_before_diff() {
        let mut s = source();
        s.url = "ftp://example.com".to_string();
        assert!(diff_snapshots(&s, Some(&snap("a")), &snap("b")).is_err());
    }

    #[test]
    fn hash_stable_under_whitespace_normalization() {
        assert_eq!(content_hash("a\nb"), content_hash("a \n\nb\n"));
        assert_ne!(content_hash("a\nb"), content_hash("a\nc"));
    }
}
