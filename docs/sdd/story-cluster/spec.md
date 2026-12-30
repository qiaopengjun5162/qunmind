# 同题聚类 + 分项评分规格

## 背景

qunmind 已有 `url` 精确字符串去重、同 URL 按
`source_preference_score` 留高者、`score`（源站分，跨源不可比）、
`ai_score`。缺口：URL 不规范化（带 utm 参数与不带参数是两个去重键）、
无近重复标题聚类（官方版与转载版各占一条）、排序分数不可解释。

借 briefwire 0.1.0（PyPI 2026-12-28 上传，MIT，零依赖 Python）的
聚类与分项评分形状：URL 规范化去追踪参数、token + 字符 trigram
相似度聚近重复标题、合并保留官方摘要与讨论链接、`SignalBreakdown`
分项评分。只借形状，用 Rust 纯函数实现（`src/story_cluster.rs`，
无新依赖），不引 briefwire Python 包、不复制其代码；其信源包、
SQLite 缓存、导出器不吸收（qunmind 已有来源模块与日报/export-items
链路）。

本模块只做纯判定：不抓取、不持久化、不改 export-items 与日报排序。
先影子跑（只出簇与 breakdown，不启用排序），阈值与权重用真实日报
样本校准、人工核误并/漏并后再启用排序（见「影子模式」）。

## 显式登记的阈值与权重（改动须改本规格）

| 参数 | 默认值 | 说明 |
|---|---|---|
| 标题相似度阈值 `similarity_threshold` | 0.65 | token Jaccard 与字符 trigram Jaccard 各占一半的混合相似度 |
| 标题聚类最短标题 `min_title_chars` | 8 | 去空白后字符数低于此值不参与标题聚类 |
| 来源权威权重 `authority_weight` | 1.0 | 乘代表条的既有偏好分（见 AC-3） |
| 关键词权重 `keyword_weight` | 2.0 | 每命中一个主题关键词计一次，最多计 3 个 |
| 时效权重 `recency_weight` | 3.0 | 指数衰减 `exp(-age_hours / recency_tau_hours)` |
| 时效衰减常数 `recency_tau_hours` | 48.0 | 小时 |
| 热度权重 `heat_weight` | 1.0 | `ln(1 + 簇内最大热度)`，不求和（AC-5） |
| 多源印证权重 `corroboration_weight` | 2.0 | `权重 × (独立来源数 - 1)`，独立来源数封顶 5 |

以上为影子期初值，未经真实样本校准，不得据此宣称排序质量。

追踪参数清单（AC-1，清单外参数一律保留）：前缀 `utm_` 的全部参数，
以及 `fbclid`、`gclid`、`dclid`、`msclkid`、`ref`、`ref_src`、
`spm`、`mc_cid`、`mc_eid`、`igshid`、`_hsenc`、`_hsmi`、`vero_id`。

## 验收标准

- AC-1 URL 规范化先行：去重键 = 规范化 URL（剥上表追踪参数、
  scheme/host 小写、去尾斜杠与默认端口 80/443、去 fragment、
  保留参数按 key=value 排序；arXiv `pdf` 链接归一到 `abs` 且去
  版本号 `vN`）。规范化只用于去重键，成员展示与回链保留原始 URL。
  清单外参数保留（防误剥 `id`/`page` 等有意义参数）。
- AC-2 近重复聚类：规范化 URL 相同直接同簇；URL 不同时标题
  token + 字符 trigram 混合相似度 ≥ 阈值（上表）才同簇。空标题/
  超短标题不参与标题聚类，只按 URL 去重（防误并）。中文标题按字
  token + 字符 trigram（口径待样本验证，见缺口）。
- AC-3 合并保留双面：簇内代表条按既有 `source_preference_score`
  选（调用方传入 `preference_score`，官方优先，不新造偏好序；
  同分取先到者）；簇保留代表摘要（缺时取偏好序最高的非空摘要）、
  全部成员原始 URL 与讨论链接（如 HN/群讨论），转载条不丢弃、
  挂在簇成员列表里可回溯。
- AC-4 分项评分可解释：每簇输出 breakdown，逐项列来源权威、
  主题/关键词命中、时效衰减、热度、多源印证，总分 = 各项之和且
  可机算复核；任一项缺数据记 0 并在 `missing` 里标注缺失项名，
  不得用总分冒充逐项已知。权重见上表，改权重须改本规格。
- AC-5 转载不重复加分：多源印证只数独立来源数（独立来源键 =
  `origin_source`，转载条声明其源头；未声明时用自身 `source`；
  规范化 URL 相同者恒为同一独立来源），同源转载、同簇成员不
  重复计入印证；热度取簇内最大值不求和。喂同一篇官方版+转载版，
  只出一簇且印证分不因转载增加（核心验收样本）。
- AC-6 与巡检契约兼容：本模块以簇为条、成员 URL 全保留在簇内
  字段，供 export-items/日报接线时消费；巡检 url 精确去重与台账
  判定口径不变。已判定 URL（按规范化键比对）出现在新簇任一成员
  里时整簇标 `judged`，不重复判定。
- AC-7 宣称受闸：相似度聚类是启发式，日报/导出不得宣称
  「已去重无重复」之类绝对结论，校验拒绝此类宣称；只能报簇数、
  成员数与阈值。误并/漏并样本登记在模块回归集
  `REGRESSION_TITLE_PAIRS`，改阈值先跑回归集（单测覆盖）。

## 影子模式

`ClusterConfig::shadow_mode` 默认开启：只出簇与 breakdown，
`rank_clusters` 在影子模式下拒绝按分排序并说明原因。启用排序的
前置条件：用 qunmind 真实日报样本影子跑、人工核误并/漏并、
阈值与权重校准回写本规格后，显式关闭影子模式。

## 非目标 / 缺口

- 不接 export-items 与日报排序的接线（影子校准后再接）；调用方
  须把既有 `source_preference_score` 与转载源头 `origin_source`
  填入 `ClusterItem`，本模块不自行推断转载关系。
- 阈值与权重待真实日报样本校准；中文标题 token 化口径待样本验证。
- 回归样本集目前只有种子样本，误并/漏并出现时逐条登记扩充。
