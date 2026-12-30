# SDD：qunmind × 动态结合（1+3）

日期：2026-12-29。小乔确认方向：1 qunmind 做动态专属信源，
3 共用吸收台账一条链可查。2（判定回写调权重）等数据够再做，
本规格不做。

## 目标

抓取层只有一个入口（qunmind export-items + Clippings），判断层
（动态板块 + 每日吸收巡检）只读结构化导出，不再到处抓；
抓到 → 判定 → 落地（PR/草稿/不吸收）全程在共用台账可追溯。

## 1 专属信源契约

- 唯一结构化入口：`qunmind export-items --output <path>`
  （`--output` 必填；`--config` 为全局参数，默认 `config.toml`，
  配置缺失/解析失败直接报错退出）。导出的是日报实际消费的那批
  公共来源条目，复用日报聚合链，主题过滤、URL 去重、`max_items`
  截断与日报完全一致，不另起口径。
- 成功回执（stdout JSON）：`{"ok": true, "output_path": "...",
  "count": N, "by_source": {"<source>": n}}`。`by_source` 按来源
  计数——「导出 0 条」和「只导出某一个源」是两种故障，消费方
  必须看 `by_source` 而不只看总数。
- 字段口径（`PublicNewsItem`，snake_case，Option 落 null 不缺
  字段，改名 = 改对外协议）：

  | 字段 | 类型 | 可空 | 口径 |
  |---|---|---|---|
  | `source` | string | 否 | 来源名；配合回执 `by_source` 判断哪个源掉线 |
  | `title` | string | 否 | 判定标题；为空视为脏数据跳过并计数报告 |
  | `url` | string | 否 | **去重键**，精确字符串；原文链接 |
  | `summary` | string \| null | 是 | 摘要；null 时只凭标题判定或回原文，不臆测 |
  | `author` | string \| null | 是 | 作者；null = 该源确实没给 |
  | `published_at` | string \| null | 是 | 发布时间（源给什么格式落什么格式，常见 RFC3339）；null 按导出日处理并标注「时间未知」 |
  | `score` | integer \| null | 是 | 源站分数；跨源不可比，只在同源内排序参考 |
  | `comments` | integer \| null | 是 | 评论数；同上 |
  | `ai_score` | number \| null | 是 | AI 评分（若上游已打分）；可参考但不替代吸收判定 |
  | `category` | string \| null | 是 | 分类；`manual`/`manual:*` 人工精选、`official_blog` 官方博客豁免主题过滤，优先判定 |

- 去重：上游聚合层已按 `url` 精确字符串去重，同 URL 多源命中
  只留一条（来源偏好分高者胜，不是先到先得）；不做 URL 规范化
  （跟踪参数、http/https、尾斜杠视为不同 URL），消费方规范化
  只能用于「疑似重复」提示，不得静默合并。
- 故障口径：未启用任何公共来源（`[public_sources]` 全 false）
  报错退出、不导出空数组；单个来源抓取失败时 warn 后跳过该源、
  其余正常导出（靠 `by_source` 发现缺源）；全部源启用但无条目
  才成功导出空数组 `[]`、`count=0`。「没开来源」「源掉线」
  「今天没新闻」是三种不同故障，任何一层不许用空结果抹平。
- 消费方容错：未知新增字段忽略不报错；已知字段整字段消失 =
  上游契约变更，停下报告，不按空值继续跑。
- 公众号入口：wx-kb-sync → Obsidian `10-RAW/Clippings/`，
  `source_url` 与 qunmind `url` 同口径合并去重。
- 动态板块 brief 与巡检 cron 只引用上述入口；网页搜索只补漏，
  补漏条目标注「网页补漏」，连续补漏同源 = 抓取层有洞，报告修洞。
- 指定关注账号（75 个，2026-12-29）新帖必须经抓取层或补漏进入
  判定，缺席报告哪源没进来，不用搜索结果冒充已接入。

## 3 共用台账链路

台账为 Muse workspace 侧的共用吸收台账
（`reference-absorption-ledger.md`，不在本仓库内）。
每条判定一行，链路字段齐全才算闭环：

| 字段 | 口径 |
|---|---|
| 资料 | 标题/项目名 |
| 来源 | 抓取层来源（qunmind source / Clippings 公众号 / 网页补漏 / 动态）+ 日期 |
| url | 去重键，精确字符串；无 url 的资料写出处链接 |
| 判定 | 吸收/借鉴/移植/不值得/不吸收，附理由 |
| 落点 | PR 号+commit / Obsidian 草稿路径 / 无 |
| 吸收比例 | 有 PR/文档依据才写数字口径，否则待核实 |
| 缺口 | 剩余未接线/未验证项 |

规则：判定前查台账，命中不重复；判定后同日回写；PR 合并后
补 commit；不吸收也留行（防重复判定）。

## 验收

- [x] 巡检 cron 写明专属信源入口与台账链路字段
- [x] 台账头部写明链路口径
- [ ] 本地 qunmind 真实导出跑通一次（待 Hermes/本地）
- [ ] 巡检连续 3 天只读导出+Clippings，补漏率可统计
