//! P5-1 经验库（03 自进化 第 3 节）：策略、技能、抗体和知识页的存取与检索。
//! 你写的经验直接生效，别的来源先当候选；同一条经验再提一次只并证据，不重复存。

use crate::{now_ms, Audit, Engine, EngineError, Result};
use sa_protocol::{
    EventKind, Experience, ExperienceId, ExperienceKind, ExperienceOrigin, ExperienceState,
    ExperienceSuggestion, FailureCode, KnowledgeId, KnowledgePage, Message, MessageState,
    QuickSaveExperienceRequest, SaveExperienceRequest, SaveKnowledgeRequest, Sender,
};
use sa_store::experiences as store;

/// 策略和抗体一条最多这么多字（「在什么情况下，做什么，避免什么」）。
pub const MAX_EXPERIENCE_CHARS: usize = 200;
/// 技能候选带脚本草稿，放宽一些。
pub const MAX_SKILL_CHARS: usize = 4000;
/// 失败时最多取这么多条经验（03 第 2 节：按成绩取前 3 条）。
pub const FAILURE_EXPERIENCE_LIMIT: u32 = 3;
const MAX_TITLE_CHARS: usize = 80;
const MAX_PAGE_CHARS: usize = 20_000;
const MAX_EVIDENCE: usize = 20;
const MAX_EVIDENCE_CHARS: usize = 500;
const MAX_TERMS: usize = 8;
const MAX_LIMIT: u32 = 200;
/// 和已有条目的相似度到这个数就算重复，证据并进旧条目（03 自进化 第 3 节）。
pub const DUPLICATE_SIMILARITY: f64 = 0.9;
/// 找重复时最多和同一签名下最近这么多条比。
const DUPLICATE_SCAN: u32 = 200;
/// 对话里提炼出的规矩草稿最多这么多字。
pub const MAX_SUGGESTION_CHARS: usize = 120;
const MAX_SCOPE_CHARS: usize = 500;
/// 系统提示词里最多放这么多条你定的规矩。
const MAX_PROMPT_RULES: u32 = 30;
/// 看前面几条消息，判断这句话是不是紧跟在一次被停下的回复后面。
const INTERRUPT_LOOKBACK: u32 = 5;
/// 每轮开始前最多提前带上这么多条经验（T2-3 事前避坑）。
pub const PROACTIVE_LIMIT: usize = 2;
/// 提前带上的经验加起来最多这么多字（约 150 tokens），不拖慢首字、不占上下文。
pub const MAX_PROACTIVE_CHARS: usize = 400;
/// 截到剩这么几个字就不再往里塞半句了。
const MIN_PROACTIVE_TAIL: usize = 20;
/// 从一轮的输入里最多取这么多个检索词。
const MAX_KEYWORDS: usize = 64;

/// 一看就是在定规矩的说法。
const RULE_MARKERS: &[&str] = &[
    "以后都",
    "以后一律",
    "以后别",
    "以后不要",
    "以后记得",
    "以后请",
    "不要再",
    "别再",
    "记住",
    "永远不要",
    "永远别",
    "下次别",
    "下次不要",
    "下次记得",
    "每次都要",
    "一律",
    "从现在起",
    "always use",
    "always ",
    "never do",
    "never ",
    "from now on",
    "remember to",
    "don't ever",
];
/// 紧跟在被停下的回复后面时，这些纠正的说法也算。
const CORRECTION_MARKERS: &[&str] = &[
    "不要", "别", "不对", "应该", "改用", "换成", "don't", "do not", "instead", "should",
];
/// 说了这些就是对所有项目都算数。
const GLOBAL_MARKERS: &[&str] = &[
    "所有项目",
    "每个项目",
    "任何项目",
    "全局",
    "all projects",
    "every project",
    "globally",
];

impl Engine {
    /// 写一条经验；同种类里内容相同的已经有了，就把新证据并进去，返回原来那条。
    pub fn save_experience(&self, req: SaveExperienceRequest) -> Result<Experience> {
        self.save_scoped_experience(req, None)
    }

    /// 和 [`Engine::save_experience`] 一样，另外限定只在 `scope` 这个项目里算数（空是全局）。
    pub fn save_scoped_experience(
        &self,
        req: SaveExperienceRequest,
        scope: Option<String>,
    ) -> Result<Experience> {
        let scope = clean_scope(scope)?;
        let body = req.body.trim().to_string();
        let max = match req.kind {
            ExperienceKind::Skill => MAX_SKILL_CHARS,
            ExperienceKind::Strategy | ExperienceKind::Antibody => MAX_EXPERIENCE_CHARS,
        };
        let chars = body.chars().count();
        if chars == 0 {
            return Err(EngineError::Invalid("经验内容不能为空".into()));
        }
        if chars > max {
            return Err(EngineError::Invalid(format!(
                "经验最多 {max} 个字，这条有 {chars} 个"
            )));
        }
        let content = body_key(req.kind, &body);
        if content.is_empty() {
            return Err(EngineError::Invalid("经验内容不能只有标点".into()));
        }
        if req.detail_hash.is_some() && req.code.is_none() {
            return Err(EngineError::Invalid(
                "给了失败签名哈希就要同时给失败签名代码".into(),
            ));
        }
        let evidence = clean_evidence(req.evidence.unwrap_or_default())?;
        let origin = req.origin.unwrap_or(ExperienceOrigin::User);
        let state = req.state.unwrap_or(match origin {
            ExperienceOrigin::User => ExperienceState::Active,
            ExperienceOrigin::Distilled | ExperienceOrigin::Antigen => ExperienceState::Candidate,
        });
        let detail_hash = req
            .detail_hash
            .map(|h| h.trim().to_string())
            .filter(|h| !h.is_empty());
        // 同一句话针对不同的失败签名算两条，各自按签名查得到。
        // 按 JSON 数组拼：哈希或脚本里带分隔符也不会和别的条目撞上。
        let key = experience_key(req.code, detail_hash.as_deref(), &content, scope.as_deref());
        Ok(self.store.write(|tx| {
            let now = now_ms();
            let mut existing = store::find_by_key(tx, req.kind, &key)?;
            // 技能带脚本，差一个字就是另一回事，只按原文合并。你说的话多一个「不」意思就反了，也只按原文合并。
            if existing.is_none()
                && req.kind != ExperienceKind::Skill
                && origin != ExperienceOrigin::User
            {
                existing = store::list_scope(
                    tx,
                    req.kind,
                    req.code,
                    detail_hash.as_deref(),
                    DUPLICATE_SCAN,
                )?
                .into_iter()
                .find(|e| {
                    e.scope == scope
                        && text_similarity(&body_key(e.kind, &e.body), &content)
                            >= DUPLICATE_SIMILARITY
                });
            }
            if let Some(existing) = existing {
                let mut merged = existing.evidence.clone();
                for item in evidence {
                    if !merged.contains(&item) {
                        merged.push(item);
                    }
                }
                merged.truncate(MAX_EVIDENCE);
                store::set_evidence(tx, &existing.id, &merged, now)?;
                // 你又说了一遍：不管原来是候选还是退役，都按你说的生效。
                if origin == ExperienceOrigin::User && existing.state != ExperienceState::Active {
                    store::set_state(tx, &existing.id, ExperienceState::Active, now)?;
                }
                return store::get(tx, &existing.id)?.ok_or_else(|| {
                    sa_store::StoreError::Corrupt(format!("经验 {} 刚写完就不见了", existing.id))
                });
            }
            let experience = Experience {
                id: ExperienceId::new(),
                kind: req.kind,
                origin,
                state,
                body,
                code: req.code,
                detail_hash,
                source_task: req.source_task,
                evidence,
                uses: 0,
                wins: 0,
                score: 0.5,
                created_at: now,
                updated_at: now,
                scope,
                cites: 0,
            };
            store::insert(tx, &experience, &key)?;
            Ok(experience)
        })?)
    }

    /// 人刚在房间里说了一句话：像在定规矩，就发一条 `experience.suggested`，等人点「记住」。
    /// 只用本地规则判断，不调模型；同样的规矩已经记住了就不再提。`project` 是这个房间的项目。
    pub fn suggest_experience(
        &self,
        message: &Message,
        project: Option<&str>,
    ) -> Result<Option<ExperienceSuggestion>> {
        // 只认自己在界面里说的话；Telegram、GitHub 进来的别人的话不算。
        if !matches!(message.sender, Sender::User) || message.origin.is_some() {
            return Ok(None);
        }
        let after_interrupt = self
            .list_messages(&message.room_id, Some(message.seq), INTERRUPT_LOOKBACK)?
            .messages
            .iter()
            .rev()
            .find(|m| matches!(m.sender, Sender::Bot { .. }))
            .is_some_and(|m| {
                matches!(m.state, MessageState::Cancelled | MessageState::Interrupted)
            });
        let Some(body) = suggest_rule(&message.content, after_interrupt) else {
            return Ok(None);
        };
        let scope = rule_scope(&message.content, project)?;
        let key = experience_key(
            None,
            None,
            &body_key(ExperienceKind::Strategy, &body),
            scope.as_deref(),
        );
        let known = self
            .store
            .read(|conn| store::find_by_key(conn, ExperienceKind::Strategy, &key))?
            .is_some_and(|e| e.state == ExperienceState::Active);
        if known {
            return Ok(None);
        }
        let suggestion = ExperienceSuggestion {
            room_id: message.room_id.clone(),
            message_id: message.id.clone(),
            body,
            scope,
        };
        let payload = serde_json::to_value(&suggestion)
            .map_err(|e| EngineError::Invalid(format!("规矩建议无法序列化：{e}")))?;
        let seq = self.store.write(|tx| {
            sa_store::events::append(
                tx,
                Some(&message.room_id),
                EventKind::ExperienceSuggested,
                &payload,
                now_ms(),
            )
        })?;
        self.publish(seq);
        Ok(Some(suggestion))
    }

    /// 点了「记住」：按你说的存成一条马上生效的策略。
    pub fn quick_save_experience(&self, req: QuickSaveExperienceRequest) -> Result<Experience> {
        let evidence = req
            .message_id
            .map(|id| vec![format!("message:{id}")])
            .unwrap_or_default();
        let experience = self.save_scoped_experience(
            SaveExperienceRequest {
                kind: ExperienceKind::Strategy,
                body: req.body,
                origin: Some(ExperienceOrigin::User),
                state: Some(ExperienceState::Active),
                code: None,
                detail_hash: None,
                source_task: None,
                evidence: Some(evidence),
            },
            req.scope,
        )?;
        self.audit(Audit::user(
            "experience.saved",
            format!("记住了一条规矩：{}", experience.body),
        ));
        Ok(experience)
    }

    /// 你在对话里定下的规矩（全局的加上 `project` 这个项目的），拼成接在系统提示词后面的一段；没有就是空的。
    pub fn user_rules_block(&self, project: Option<&str>) -> Result<String> {
        let rules = self
            .store
            .read(|conn| store::user_rules(conn, project, MAX_PROMPT_RULES))?;
        if rules.is_empty() {
            return Ok(String::new());
        }
        let mut block = String::from("用户定下的规矩（一定要遵守）：\n");
        for rule in rules {
            block.push_str(&format!("- {}\n", rule.body));
        }
        Ok(block)
    }

    /// 按这一轮要做的事（`query`）提前找出最多 `limit` 条值得先提醒的经验：生效的策略和抗体，
    /// 你写的，或者用过至少 2 次、胜率不低于六成的；全局的和 `scope` 这个项目的。
    /// 候选和退役的不会出现。正文加起来截在 [`MAX_PROACTIVE_CHARS`] 字以内。
    pub fn recall_proactive(
        &self,
        query: &str,
        scope: Option<&str>,
        limit: usize,
    ) -> Result<Vec<Experience>> {
        self.recall(query, scope, limit, false)
    }

    /// 每轮系统提示词里的「历史经验提醒」，和提醒了哪几条。你定的规矩已经整段写进提示词，这里不重复。
    pub fn experience_reminders(
        &self,
        query: &str,
        project: Option<&str>,
    ) -> Result<(String, Vec<Experience>)> {
        let recalled = self.recall(query, project, PROACTIVE_LIMIT, true)?;
        if recalled.is_empty() {
            return Ok((String::new(), recalled));
        }
        let mut block = String::from("## 历史经验提醒\n以前在类似的事上总结过，先看一眼再动手：\n");
        for experience in &recalled {
            block.push_str(&format!("- {}\n", experience.body));
        }
        Ok((block, recalled))
    }

    /// 提前提醒过的这些经验，这一轮没再犯对应的错：各记一次，给以后清理时参考，不算进成绩。
    pub fn record_experience_cites(&self, ids: &[ExperienceId]) -> Result<()> {
        if ids.is_empty() {
            return Ok(());
        }
        Ok(self.store.write(|tx| store::record_cites(tx, ids))?)
    }

    fn recall(
        &self,
        query: &str,
        scope: Option<&str>,
        limit: usize,
        skip_rules: bool,
    ) -> Result<Vec<Experience>> {
        let limit = u32::try_from(limit).unwrap_or(MAX_LIMIT).min(MAX_LIMIT);
        let terms = keywords(query);
        if limit == 0 || terms.is_empty() {
            return Ok(vec![]);
        }
        let found = self.store.read(|conn| {
            let skip = if skip_rules { MAX_PROMPT_RULES } else { 0 };
            store::proactive(conn, &terms, scope, skip, limit)
        })?;
        Ok(fit(found, MAX_PROACTIVE_CHARS))
    }

    /// 删掉一条经验，马上就搜不到、也不再用。
    pub fn delete_experience(&self, id: &ExperienceId) -> Result<()> {
        let removed = self.store.write(|tx| {
            let found = store::get(tx, id)?;
            if found.is_some() {
                store::delete(tx, id)?;
            }
            Ok(found)
        })?;
        let Some(experience) = removed else {
            return Err(EngineError::NotFound(format!("没有经验 {id}")));
        };
        self.audit(Audit::user(
            "experience.deleted",
            format!("删掉了一条经验：{}", experience.body),
        ));
        Ok(())
    }

    pub fn get_experience(&self, id: &ExperienceId) -> Result<Experience> {
        self.store
            .read(|conn| store::get(conn, id))?
            .ok_or_else(|| EngineError::NotFound(format!("没有经验 {id}")))
    }

    /// 列出经验，成绩好的在前；不给状态就全列。
    pub fn list_experiences(
        &self,
        state: Option<ExperienceState>,
        limit: u32,
    ) -> Result<Vec<Experience>> {
        Ok(self
            .store
            .read(|conn| store::list(conn, state, clamp(limit)))?)
    }

    /// 按文字搜生效的经验，全文相关度乘成绩排序。
    pub fn search_experiences(&self, text: &str, limit: u32) -> Result<Vec<Experience>> {
        let terms = terms(text);
        Ok(self
            .store
            .read(|conn| store::search(conn, &terms, clamp(limit)))?)
    }

    /// 某个失败签名对应的生效经验：签名完全一致的在前，再是同一种失败的。
    pub fn experiences_for_failure(
        &self,
        code: FailureCode,
        detail_hash: &str,
        limit: u32,
    ) -> Result<Vec<Experience>> {
        Ok(self
            .store
            .read(|conn| store::for_signature(conn, code, detail_hash, clamp(limit)))?)
    }

    pub fn set_experience_state(
        &self,
        id: &ExperienceId,
        state: ExperienceState,
    ) -> Result<Experience> {
        self.store
            .write(|tx| {
                store::set_state(tx, id, state, now_ms())?;
                store::get(tx, id)
            })?
            .ok_or_else(|| EngineError::NotFound(format!("没有经验 {id}")))
    }

    /// 一条经验被用了一次；`won` 表示用了之后那一步成了。
    pub fn record_experience_use(&self, id: &ExperienceId, won: bool) -> Result<()> {
        if !self
            .store
            .write(|tx| store::record_use(tx, id, won, now_ms()))?
        {
            return Err(EngineError::NotFound(format!("没有经验 {id}")));
        }
        Ok(())
    }

    pub fn save_knowledge(&self, req: SaveKnowledgeRequest) -> Result<KnowledgePage> {
        let title = req.title.trim().to_string();
        let body = req.body.trim().to_string();
        if title.is_empty() || body.is_empty() {
            return Err(EngineError::Invalid("知识页的标题和正文都不能为空".into()));
        }
        if title.chars().count() > MAX_TITLE_CHARS {
            return Err(EngineError::Invalid(format!(
                "知识页标题最多 {MAX_TITLE_CHARS} 个字"
            )));
        }
        if body.chars().count() > MAX_PAGE_CHARS {
            return Err(EngineError::Invalid(format!(
                "知识页正文最多 {MAX_PAGE_CHARS} 个字"
            )));
        }
        let now = now_ms();
        let page = KnowledgePage {
            id: KnowledgeId::new(),
            title,
            body,
            evidence: clean_evidence(req.evidence.unwrap_or_default())?,
            source_task: req.source_task,
            created_at: now,
            updated_at: now,
        };
        self.store.write(|tx| store::insert_page(tx, &page))?;
        Ok(page)
    }

    pub fn get_knowledge(&self, id: &KnowledgeId) -> Result<KnowledgePage> {
        self.store
            .read(|conn| store::get_page(conn, id))?
            .ok_or_else(|| EngineError::NotFound(format!("没有知识页 {id}")))
    }

    /// 知识页，新的在前；给了文字就按标题和正文搜。
    pub fn list_knowledge(&self, text: &str, limit: u32) -> Result<Vec<KnowledgePage>> {
        let terms = terms(text);
        Ok(self
            .store
            .read(|conn| store::list_pages(conn, &terms, clamp(limit)))?)
    }
}

/// 两段话有多像：相邻两个字组成的集合的重合程度，0 到 1。
pub fn text_similarity(a: &str, b: &str) -> f64 {
    if a == b {
        return 1.0;
    }
    let grams = |text: &str| -> std::collections::HashSet<(char, char)> {
        let chars: Vec<char> = text.chars().collect();
        chars.windows(2).map(|pair| (pair[0], pair[1])).collect()
    };
    let (a, b) = (grams(a), grams(b));
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let shared = a.intersection(&b).count() as f64;
    shared / (a.len() as f64 + b.len() as f64 - shared)
}

/// 一句话像不像在定规矩：像就提炼成不超过 [`MAX_SUGGESTION_CHARS`] 字的草稿。纯本地规则，不调模型。
/// `after_interrupt` 表示紧跟在一次被停下的回复后面，这时「不要」「应该」这类纠正也算。
pub fn suggest_rule(text: &str, after_interrupt: bool) -> Option<String> {
    let text = crate::redact_secrets(text.trim());
    let hit = |sentence: &str, markers: &[&str]| {
        let lower = sentence.to_lowercase();
        markers.iter().any(|m| lower.contains(m))
    };
    // 「以后这个项目都用 pnpm」「下次改代码前记得跑测试」：时间词和要求词中间隔着几个字也算。
    let rule_hit = |sentence: &str| {
        hit(sentence, RULE_MARKERS)
            || ["以后", "下次", "今后"].iter().any(|when| {
                sentence.find(when).is_some_and(|at| {
                    let rest = &sentence[at + when.len()..];
                    ["都", "一律", "别", "不要", "记得", "必须", "务必"]
                        .iter()
                        .any(|must| rest.contains(must))
                })
            })
    };
    let sentences = text
        .split(['。', '！', '!', '？', '?', '\n', '；', ';'])
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let mut found = None;
    for sentence in sentences {
        if rule_hit(sentence) || (after_interrupt && hit(sentence, CORRECTION_MARKERS)) {
            found = Some(sentence);
            break;
        }
    }
    let sentence = found?;
    // 问句不是规矩（「你记住了吗？」）。
    let end = text[text.find(sentence)? + sentence.len()..].chars().next();
    if matches!(end, Some('？' | '?')) || sentence.ends_with('吗') {
        return None;
    }
    let body = sentence
        .trim_start_matches(|c: char| c.is_whitespace() || is_punctuation(c))
        .trim_start_matches("请")
        .trim_start_matches("记住")
        .trim_start_matches(|c: char| c.is_whitespace() || is_punctuation(c))
        .trim();
    // 光说「记住」没有内容，或者全是标点。
    if body.chars().filter(|c| c.is_alphanumeric()).count() < 2 {
        return None;
    }
    let body = if body.chars().count() > MAX_SUGGESTION_CHARS {
        let mut cut: String = body.chars().take(MAX_SUGGESTION_CHARS - 1).collect();
        cut.push('…');
        cut
    } else {
        body.to_string()
    };
    Some(body)
}

/// 找重复用的键：同一句话针对不同的失败签名、不同的项目算不同的条目。
/// 按 JSON 数组拼：哈希或脚本里带分隔符也不会和别的条目撞上。全局的不带作用域，和以前存的键一样。
fn experience_key(
    code: Option<FailureCode>,
    detail_hash: Option<&str>,
    content: &str,
    scope: Option<&str>,
) -> String {
    let mut key = vec![
        code.map(FailureCode::as_str).unwrap_or(""),
        detail_hash.unwrap_or(""),
        content,
    ];
    if let Some(scope) = scope {
        key.push(scope);
    }
    serde_json::json!(key).to_string()
}

/// 一句规矩算在哪：话里说了「所有项目」「全局」就是全局，否则是 `project` 这个项目。
pub fn rule_scope(text: &str, project: Option<&str>) -> Result<Option<String>> {
    let lower = text.to_lowercase();
    if GLOBAL_MARKERS.iter().any(|m| lower.contains(m)) {
        return Ok(None);
    }
    clean_scope(project.map(str::to_string))
}

fn clean_scope(scope: Option<String>) -> Result<Option<String>> {
    let scope = scope
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    if scope
        .as_ref()
        .is_some_and(|s| s.chars().count() > MAX_SCOPE_CHARS)
    {
        return Err(EngineError::Invalid(format!(
            "作用域最多 {MAX_SCOPE_CHARS} 个字"
        )));
    }
    Ok(scope)
}

const ASCII_SYMBOLS: &str = "+#*/\\<>=&|%$@~^_-";

fn is_punctuation(c: char) -> bool {
    // 全角标点按对应的半角算。
    let c = match c {
        '\u{FF01}'..='\u{FF5E}' => char::from_u32(c as u32 - 0xFEE0).unwrap_or(c),
        _ => c,
    };
    !c.is_alphanumeric()
        && (c.is_ascii_punctuation() && !ASCII_SYMBOLS.contains(c)
            || "¡«»¿·§¶".contains(c)
            || ('\u{2000}'..='\u{206F}').contains(&c)
            || ('\u{3000}'..='\u{303F}').contains(&c)
            || ('\u{FF5F}'..='\u{FF65}').contains(&c))
}

/// 判断「是不是同一条」用的键：去掉空白和标点，英文转小写。
/// 技能候选带脚本，标点和大小写都有意义，只去掉首尾空白。
fn body_key(kind: ExperienceKind, body: &str) -> String {
    match kind {
        ExperienceKind::Skill => body.trim().to_string(),
        // 只去掉空白和标点；`+`、`≤` 这类符号是内容（`C` 和 `C++` 是两回事）。
        ExperienceKind::Strategy | ExperienceKind::Antibody => body
            .chars()
            .filter(|c| !c.is_whitespace() && !c.is_control() && !is_punctuation(*c))
            .flat_map(char::to_lowercase)
            .collect(),
    }
}

fn terms(text: &str) -> Vec<String> {
    text.split_whitespace()
        .map(str::to_string)
        .take(MAX_TERMS)
        .collect()
}

/// 从一轮的输入里取检索词：英文、数字按词取（3 个字符以上），中文这类不分词的按相邻三个字取，
/// 和全文索引的三字切分对得上。
fn keywords(text: &str) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    let lower = text.to_lowercase();
    for run in lower.split(|c: char| !c.is_alphanumeric()) {
        let chars: Vec<char> = run.chars().collect();
        let mut start = 0;
        while start < chars.len() && out.len() < MAX_KEYWORDS {
            let ascii = chars[start].is_ascii();
            let end = chars[start..]
                .iter()
                .position(|c| c.is_ascii() != ascii)
                .map_or(chars.len(), |n| start + n);
            let segment = &chars[start..end];
            if ascii {
                push_keyword(&mut out, segment.iter().collect());
            } else {
                for window in segment.windows(3) {
                    push_keyword(&mut out, window.iter().collect());
                }
            }
            start = end;
        }
    }
    out
}

fn push_keyword(out: &mut Vec<String>, word: String) {
    if word.chars().count() >= 3 && out.len() < MAX_KEYWORDS && !out.contains(&word) {
        out.push(word);
    }
}

/// 正文加起来截在 `max` 字以内：放不下的那条截短，剩得太少就不放了。
fn fit(experiences: Vec<Experience>, max: usize) -> Vec<Experience> {
    let mut left = max;
    let mut out = vec![];
    for mut experience in experiences {
        let chars = experience.body.chars().count();
        if chars > left {
            if left < MIN_PROACTIVE_TAIL {
                break;
            }
            let kept: String = experience.body.chars().take(left - 1).collect();
            experience.body = format!("{kept}…");
            out.push(experience);
            break;
        }
        left -= chars;
        out.push(experience);
    }
    out
}

fn clamp(limit: u32) -> u32 {
    limit.clamp(1, MAX_LIMIT)
}

fn clean_evidence(evidence: Vec<String>) -> Result<Vec<String>> {
    let mut out: Vec<String> = vec![];
    for item in evidence {
        let item = item.trim().to_string();
        if item.is_empty() || out.contains(&item) {
            continue;
        }
        if item.chars().count() > MAX_EVIDENCE_CHARS {
            return Err(EngineError::Invalid(format!(
                "每条证据最多 {MAX_EVIDENCE_CHARS} 个字"
            )));
        }
        out.push(item);
    }
    if out.len() > MAX_EVIDENCE {
        return Err(EngineError::Invalid(format!("证据最多 {MAX_EVIDENCE} 条")));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sa_store::Store;

    fn engine() -> Engine {
        Engine::new(Store::open_in_memory().unwrap()).unwrap()
    }

    fn strategy(body: &str) -> SaveExperienceRequest {
        SaveExperienceRequest {
            kind: ExperienceKind::Strategy,
            body: body.into(),
            origin: None,
            state: None,
            code: None,
            detail_hash: None,
            source_task: None,
            evidence: None,
        }
    }

    #[test]
    fn what_you_write_takes_effect_and_distilled_entries_wait_as_candidates() {
        let engine = engine();
        let yours = engine
            .save_experience(strategy(
                "改数据库迁移时，先跑全部迁移测试，避免只跑新加的那个",
            ))
            .unwrap();
        assert_eq!(
            (yours.origin, yours.state, yours.score),
            (ExperienceOrigin::User, ExperienceState::Active, 0.5)
        );
        let distilled = engine
            .save_experience(SaveExperienceRequest {
                origin: Some(ExperienceOrigin::Distilled),
                ..strategy("前端改样式时，先截图对比，避免只看代码")
            })
            .unwrap();
        assert_eq!(distilled.state, ExperienceState::Candidate);
        let active = engine
            .list_experiences(Some(ExperienceState::Active), 10)
            .unwrap();
        assert_eq!(active.len(), 1);
        assert_eq!(active[0].id, yours.id);
    }

    #[test]
    fn the_same_entry_again_merges_evidence_instead_of_duplicating() {
        let engine = engine();
        let first = engine
            .save_experience(SaveExperienceRequest {
                origin: Some(ExperienceOrigin::Distilled),
                evidence: Some(vec!["trace:nod_1".into()]),
                ..strategy("测试失败时，先单独跑那一个测试")
            })
            .unwrap();
        let again = engine
            .save_experience(SaveExperienceRequest {
                evidence: Some(vec!["trace:nod_2".into(), "trace:nod_1".into()]),
                ..strategy("  测试失败时 先单独跑那一个测试。 ")
            })
            .unwrap();
        assert_eq!(again.id, first.id);
        assert_eq!(again.evidence, vec!["trace:nod_1", "trace:nod_2"]);
        // 你又说了一遍，候选直接生效。
        assert_eq!(again.state, ExperienceState::Active);
        assert_eq!(engine.list_experiences(None, 10).unwrap().len(), 1);
    }

    #[test]
    fn skill_scripts_that_differ_only_in_punctuation_are_kept_apart() {
        let engine = engine();
        let skill = |body: &str| SaveExperienceRequest {
            kind: ExperienceKind::Skill,
            ..strategy(body)
        };
        let a = engine
            .save_experience(skill("清理：rm -rf build/"))
            .unwrap();
        let b = engine.save_experience(skill("清理：rm -rf build")).unwrap();
        assert_ne!(a.id, b.id);
        let quoted = engine.save_experience(strategy("先读「README」")).unwrap();
        let guillemets = engine.save_experience(strategy("先读«README»")).unwrap();
        assert_eq!(quoted.id, guillemets.id);
        assert_eq!(b.body, "清理：rm -rf build");
        let again = engine
            .save_experience(skill("  清理：rm -rf build/ "))
            .unwrap();
        assert_eq!(again.id, a.id);
    }

    #[test]
    fn entries_longer_than_200_characters_or_only_punctuation_are_rejected() {
        let engine = engine();
        let long = "长".repeat(MAX_EXPERIENCE_CHARS + 1);
        assert!(matches!(
            engine.save_experience(strategy(&long)),
            Err(EngineError::Invalid(_))
        ));
        assert!(matches!(
            engine.save_experience(strategy("，。！")),
            Err(EngineError::Invalid(_))
        ));
        let skill = engine
            .save_experience(SaveExperienceRequest {
                kind: ExperienceKind::Skill,
                ..strategy(&long)
            })
            .unwrap();
        assert_eq!(skill.kind, ExperienceKind::Skill);
    }

    #[test]
    fn a_failure_finds_its_exact_signature_first_then_the_better_scoring_entry() {
        let engine = engine();
        let save = |body: &str, hash: Option<&str>| {
            engine
                .save_experience(SaveExperienceRequest {
                    code: Some(FailureCode::Test),
                    detail_hash: hash.map(str::to_string),
                    ..strategy(body)
                })
                .unwrap()
        };
        let general_bad = save("测试失败时，先看完整断言差异", None);
        let general_good = save("测试失败时，先单独跑失败的用例", None);
        let exact = save("迁移测试失败时，先删掉旧的测试数据库", Some("abc"));
        let _other = save("另一个测试失败时，检查环境变量", Some("zzz"));
        engine
            .record_experience_use(&general_bad.id, false)
            .unwrap();
        engine
            .record_experience_use(&general_good.id, true)
            .unwrap();
        let _build = engine
            .save_experience(SaveExperienceRequest {
                code: Some(FailureCode::Build),
                ..strategy("编译失败时，先修第一个错误")
            })
            .unwrap();

        let found = engine
            .experiences_for_failure(FailureCode::Test, "abc", FAILURE_EXPERIENCE_LIMIT)
            .unwrap();
        let ids: Vec<_> = found.iter().map(|e| e.id.clone()).collect();
        assert_eq!(ids, vec![exact.id, general_good.id, general_bad.id]);
        assert!(found[1].score > found[2].score);
    }

    #[test]
    fn the_same_advice_for_two_different_failures_is_found_for_both() {
        let engine = engine();
        let save = |hash: &str| {
            engine
                .save_experience(SaveExperienceRequest {
                    code: Some(FailureCode::Test),
                    detail_hash: Some(hash.into()),
                    ..strategy("测试失败时，先删掉旧的测试数据库")
                })
                .unwrap()
        };
        let a = save("aaa");
        let b = save("bbb");
        assert_ne!(a.id, b.id);
        for (hash, id) in [("aaa", &a.id), ("bbb", &b.id)] {
            let found = engine
                .experiences_for_failure(FailureCode::Test, hash, 3)
                .unwrap();
            assert_eq!(found.iter().map(|e| &e.id).collect::<Vec<_>>(), vec![id]);
        }
    }

    #[test]
    fn separators_in_the_hash_or_script_do_not_collide() {
        let engine = engine();
        let save = |hash: &str, body: &str| {
            engine
                .save_experience(SaveExperienceRequest {
                    kind: ExperienceKind::Skill,
                    code: Some(FailureCode::Test),
                    detail_hash: Some(hash.into()),
                    ..strategy(body)
                })
                .unwrap()
        };
        let a = save("a|b", "c");
        let b = save("a", "b|c");
        assert_ne!(a.id, b.id);
    }

    #[test]
    fn a_near_duplicate_merges_its_evidence_into_the_older_entry() {
        let engine = engine();
        let base = "当迁移测试失败时，先删掉旧的测试数据库再重跑，避免沿用上次的表结构";
        let first = engine
            .save_experience(SaveExperienceRequest {
                origin: Some(ExperienceOrigin::Distilled),
                evidence: Some(vec!["trace:a".into()]),
                ..strategy(base)
            })
            .unwrap();
        let near = format!("{base}吧");
        assert!(
            text_similarity(
                &body_key(ExperienceKind::Strategy, &near),
                &body_key(ExperienceKind::Strategy, base)
            ) >= DUPLICATE_SIMILARITY
        );
        let merged = engine
            .save_experience(SaveExperienceRequest {
                origin: Some(ExperienceOrigin::Distilled),
                evidence: Some(vec!["trace:b".into()]),
                ..strategy(&near)
            })
            .unwrap();
        assert_eq!(merged.id, first.id);
        assert_eq!(merged.evidence, vec!["trace:a", "trace:b"]);
        let other = engine
            .save_experience(strategy("当构建超时时，先清掉缓存目录，避免旧产物占满磁盘"))
            .unwrap();
        assert_ne!(other.id, first.id);
        // 你改口加了个「不」：意思反了，另存一条，不去激活原来那条。
        let negated = engine
            .save_experience(strategy(&base.replace("先删掉", "不先删掉")))
            .unwrap();
        assert_ne!(negated.id, first.id);
        assert_eq!(
            engine.get_experience(&first.id).unwrap().state,
            ExperienceState::Candidate
        );
    }

    #[test]
    fn rules_you_set_are_deduplicated_word_for_word() {
        let engine = engine();
        let c = engine.save_experience(strategy("以后都用 C 写")).unwrap();
        let cpp = engine.save_experience(strategy("以后都用 C++ 写")).unwrap();
        assert_ne!(c.id, cpp.id);
        assert_eq!(cpp.body, "以后都用 C++ 写");
        let again = engine.save_experience(strategy("以后都用 C 写")).unwrap();
        assert_eq!(again.id, c.id);
        let dashed = engine
            .save_experience(strategy("以后都用 C——写！"))
            .unwrap();
        assert_eq!(dashed.id, c.id);
        let le = engine.save_experience(strategy("重试次数 ≤ 3")).unwrap();
        let ge = engine.save_experience(strategy("重试次数 ≥ 3")).unwrap();
        assert_ne!(le.id, ge.id);
        let a = engine
            .save_experience(strategy("先处理工单一〇一"))
            .unwrap();
        let b = engine.save_experience(strategy("先处理工单一一")).unwrap();
        assert_ne!(a.id, b.id);
    }

    #[test]
    fn retired_entries_are_not_retrieved() {
        let engine = engine();
        let e = engine
            .save_experience(SaveExperienceRequest {
                code: Some(FailureCode::Build),
                ..strategy("编译失败时，先修第一个错误")
            })
            .unwrap();
        engine
            .set_experience_state(&e.id, ExperienceState::Retired)
            .unwrap();
        assert!(engine
            .experiences_for_failure(FailureCode::Build, "x", 3)
            .unwrap()
            .is_empty());
        assert!(engine
            .search_experiences("第一个错误", 3)
            .unwrap()
            .is_empty());
    }

    #[test]
    fn full_text_search_finds_chinese_fragments_and_short_words() {
        let engine = engine();
        let a = engine
            .save_experience(strategy("改数据库迁移时，先跑全部迁移测试"))
            .unwrap();
        let b = engine
            .save_experience(strategy("改前端样式时，先截图对比"))
            .unwrap();
        let hits = engine.search_experiences("数据库迁移", 10).unwrap();
        assert_eq!(hits.iter().map(|e| &e.id).collect::<Vec<_>>(), vec![&a.id]);
        // 两个字的词全文索引搜不了，改用 LIKE。
        let hits = engine.search_experiences("截图", 10).unwrap();
        assert_eq!(hits.iter().map(|e| &e.id).collect::<Vec<_>>(), vec![&b.id]);
        // 引号和百分号只当普通字。
        assert!(engine
            .search_experiences("\"迁移\" 100%", 10)
            .unwrap()
            .is_empty());
    }

    #[test]
    fn a_better_scoring_entry_ranks_first_among_equally_relevant_hits() {
        let engine = engine();
        let a = engine
            .save_experience(strategy("部署失败时，先看部署日志的第一条错误"))
            .unwrap();
        let b = engine
            .save_experience(strategy("部署失败时，先确认部署用的密钥还有效"))
            .unwrap();
        for _ in 0..3 {
            engine.record_experience_use(&a.id, false).unwrap();
            engine.record_experience_use(&b.id, true).unwrap();
        }
        let hits = engine.search_experiences("部署失败", 10).unwrap();
        assert_eq!(hits[0].id, b.id);
        assert_eq!((hits[0].uses, hits[0].wins), (3, 3));
    }

    #[test]
    fn knowledge_pages_are_saved_and_searchable() {
        let engine = engine();
        let page = engine
            .save_knowledge(SaveKnowledgeRequest {
                title: "Windows 上回放没命中".into(),
                body: "现象：第二次回放没命中。根因：真实路径带 \\\\?\\ 前缀。范围：Windows。"
                    .into(),
                evidence: Some(vec!["trace:nod_9".into()]),
                source_task: None,
            })
            .unwrap();
        assert_eq!(engine.get_knowledge(&page.id).unwrap(), page);
        assert_eq!(
            engine.list_knowledge("真实路径", 10).unwrap(),
            vec![page.clone()]
        );
        assert_eq!(
            engine.list_knowledge("回放", 10).unwrap(),
            vec![page.clone()]
        );
        assert!(engine.list_knowledge("Linux", 10).unwrap().is_empty());
        assert_eq!(engine.list_knowledge("", 10).unwrap().len(), 1);
        assert!(matches!(
            engine.save_knowledge(SaveKnowledgeRequest {
                title: " ".into(),
                body: "x".into(),
                evidence: None,
                source_task: None,
            }),
            Err(EngineError::Invalid(_))
        ));
    }

    fn engine_with_room() -> (Engine, sa_protocol::RoomId) {
        let engine = engine();
        engine.ensure_defaults().unwrap();
        let room = engine.list_rooms().unwrap().remove(0);
        (engine, room.id)
    }

    fn suggestions(engine: &Engine) -> Vec<ExperienceSuggestion> {
        engine
            .events_after(0, 1000)
            .unwrap()
            .into_iter()
            .filter(|e| e.kind == EventKind::ExperienceSuggested)
            .map(|e| serde_json::from_value(e.payload).unwrap())
            .collect()
    }

    #[test]
    fn rule_like_sentences_become_short_drafts() {
        assert_eq!(
            suggest_rule("好的。以后这个项目都用 pnpm，别用 npm。", false).as_deref(),
            Some("以后这个项目都用 pnpm，别用 npm")
        );
        assert_eq!(
            suggest_rule("记住：别自动改 Cargo.lock", false).as_deref(),
            Some("别自动改 Cargo.lock")
        );
        assert_eq!(
            suggest_rule("From now on run cargo fmt before committing", false).as_deref(),
            Some("From now on run cargo fmt before committing")
        );
        assert_eq!(
            suggest_rule("Never do force pushes on main", false).as_deref(),
            Some("Never do force pushes on main")
        );
        // 普通的话、问句、只有「记住」两个字都不算。
        assert_eq!(suggest_rule("帮我看看这个测试为什么挂了", false), None);
        assert_eq!(suggest_rule("你记住了吗？", false), None);
        assert_eq!(suggest_rule("以后都这样吗", false), None);
        assert_eq!(suggest_rule("记住！", false), None);
        // 「不要」只在刚停下一次回复之后才算纠正。
        assert_eq!(suggest_rule("不要改 README", false), None);
        assert_eq!(
            suggest_rule("不要改 README", true).as_deref(),
            Some("不要改 README")
        );
    }

    #[test]
    fn drafts_are_clipped_and_redacted() {
        let long = format!("以后都{}", "很".repeat(300));
        let draft = suggest_rule(&long, false).unwrap();
        assert_eq!(draft.chars().count(), MAX_SUGGESTION_CHARS);
        assert!(draft.ends_with('…'));
        let secret = "sk-abcdefghijklmnopqrstuvwxyz0123456789";
        let draft = suggest_rule(&format!("以后都用这个 key：{secret}"), false).unwrap();
        assert!(!draft.contains(secret), "{draft}");
    }

    #[test]
    fn a_correction_suggests_a_rule_and_quick_save_makes_it_searchable() {
        let (engine, room) = engine_with_room();
        let plain = engine.post_user_message(&room, "帮我跑一下测试").unwrap();
        assert_eq!(
            engine.suggest_experience(&plain, Some("dir:/w")).unwrap(),
            None
        );

        let said = engine
            .post_user_message(&room, "以后都用 pnpm 装依赖")
            .unwrap();
        let suggestion = engine
            .suggest_experience(&said, Some("dir:/w"))
            .unwrap()
            .unwrap();
        assert_eq!(suggestion.body, "以后都用 pnpm 装依赖");
        assert_eq!(suggestion.scope.as_deref(), Some("dir:/w"));
        assert_eq!(suggestion.message_id, said.id);
        assert_eq!(suggestions(&engine), vec![suggestion.clone()]);
        // 建议不会自己生效。
        assert!(engine.search_experiences("pnpm", 10).unwrap().is_empty());

        let saved = engine
            .quick_save_experience(QuickSaveExperienceRequest {
                body: suggestion.body.clone(),
                scope: suggestion.scope.clone(),
                message_id: Some(said.id.clone()),
            })
            .unwrap();
        assert_eq!(saved.origin, ExperienceOrigin::User);
        assert_eq!(saved.state, ExperienceState::Active);
        assert_eq!(saved.scope.as_deref(), Some("dir:/w"));
        assert_eq!(saved.evidence, vec![format!("message:{}", said.id)]);
        assert_eq!(engine.get_experience(&saved.id).unwrap(), saved);
        assert_eq!(
            engine.search_experiences("pnpm", 10).unwrap(),
            vec![saved.clone()]
        );

        // 已经记住的同一句不再提。
        let again = engine
            .post_user_message(&room, "以后都用 pnpm 装依赖")
            .unwrap();
        assert_eq!(
            engine.suggest_experience(&again, Some("dir:/w")).unwrap(),
            None
        );

        engine.delete_experience(&saved.id).unwrap();
        assert!(engine.search_experiences("pnpm", 10).unwrap().is_empty());
        assert!(matches!(
            engine.get_experience(&saved.id),
            Err(EngineError::NotFound(_))
        ));
        assert!(matches!(
            engine.delete_experience(&saved.id),
            Err(EngineError::NotFound(_))
        ));
    }

    #[test]
    fn the_newest_rules_reach_the_prompt_when_there_are_too_many() {
        let (engine, _room) = engine_with_room();
        for n in 0..=MAX_PROMPT_RULES {
            engine
                .quick_save_experience(QuickSaveExperienceRequest {
                    body: format!("规矩第 {n} 条"),
                    scope: None,
                    message_id: None,
                })
                .unwrap();
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        let block = engine.user_rules_block(None).unwrap();
        assert!(
            block.contains(&format!("规矩第 {MAX_PROMPT_RULES} 条")),
            "{block}"
        );
        assert!(!block.contains("规矩第 0 条"), "{block}");
        assert!(block.find("规矩第 1 条").unwrap() < block.find("规矩第 2 条").unwrap());
    }

    #[test]
    fn global_wording_drops_the_project_scope() {
        let (engine, room) = engine_with_room();
        let said = engine
            .post_user_message(&room, "所有项目以后都别自动改 Cargo.lock")
            .unwrap();
        let suggestion = engine
            .suggest_experience(&said, Some("dir:/w"))
            .unwrap()
            .unwrap();
        assert_eq!(suggestion.scope, None);
    }

    #[test]
    fn a_correction_right_after_a_stopped_reply_counts() {
        let (engine, room) = engine_with_room();
        let bot = engine.list_rooms().unwrap()[0].host_bot_id.clone().unwrap();
        engine.post_user_message(&room, "改一下 README").unwrap();
        let reply = engine.begin_bot_message(&room, &bot, 0).unwrap();
        engine
            .finish_message(&reply.id, MessageState::Cancelled, None)
            .unwrap();
        let said = engine
            .post_user_message(&room, "不要动 README 的标题")
            .unwrap();
        let suggestion = engine.suggest_experience(&said, None).unwrap().unwrap();
        assert_eq!(suggestion.body, "不要动 README 的标题");
        assert_eq!(suggestion.scope, None);

        // 回复正常说完的话，「不要」就只是一句普通的话。
        let reply = engine.begin_bot_message(&room, &bot, 0).unwrap();
        engine
            .finish_message(&reply.id, MessageState::Complete, None)
            .unwrap();
        let said = engine
            .post_user_message(&room, "不要动 README 的标题")
            .unwrap();
        assert_eq!(engine.suggest_experience(&said, None).unwrap(), None);
    }

    #[test]
    fn the_same_rule_in_two_projects_is_two_entries() {
        let engine = engine();
        let save = |scope: Option<&str>| {
            engine
                .quick_save_experience(QuickSaveExperienceRequest {
                    body: "以后都用 pnpm".into(),
                    scope: scope.map(str::to_string),
                    message_id: None,
                })
                .unwrap()
        };
        let a = save(Some("dir:/a"));
        let b = save(Some("dir:/b"));
        let global = save(None);
        assert_ne!(a.id, b.id);
        assert_ne!(a.id, global.id);
        assert_eq!(save(Some("dir:/a")).id, a.id);
    }

    fn proven(engine: &Engine, body: &str, uses: u32, wins: u32) -> Experience {
        let saved = engine
            .save_experience(SaveExperienceRequest {
                origin: Some(ExperienceOrigin::Distilled),
                state: Some(ExperienceState::Active),
                ..strategy(body)
            })
            .unwrap();
        for i in 0..uses {
            engine.record_experience_use(&saved.id, i < wins).unwrap();
        }
        engine.get_experience(&saved.id).unwrap()
    }

    #[test]
    fn only_yours_and_proven_entries_are_recalled_before_a_turn() {
        let engine = engine();
        let yours = engine
            .save_experience(SaveExperienceRequest {
                code: Some(FailureCode::Test),
                ..strategy("改数据库迁移时先跑全部迁移测试")
            })
            .unwrap();
        let good = proven(&engine, "改数据库迁移前先备份数据库文件", 3, 2);
        proven(&engine, "改数据库迁移时直接删表重建", 5, 2);
        proven(&engine, "改数据库迁移时顺手升级依赖", 1, 1);
        engine
            .save_experience(SaveExperienceRequest {
                origin: Some(ExperienceOrigin::Distilled),
                ..strategy("改数据库迁移时跳过测试")
            })
            .unwrap();
        let retired = proven(&engine, "改数据库迁移时手写 SQL 别用工具", 4, 4);
        engine
            .set_experience_state(&retired.id, ExperienceState::Retired)
            .unwrap();
        engine
            .save_scoped_experience(
                SaveExperienceRequest {
                    code: Some(FailureCode::Test),
                    ..strategy("改数据库迁移时用另一个项目的脚本")
                },
                Some("dir:/other".into()),
            )
            .unwrap();

        let recalled = engine
            .recall_proactive("帮我改一下数据库迁移，加个字段", Some("dir:/w"), 10)
            .unwrap();
        let mut ids: Vec<String> = recalled.iter().map(|e| e.id.to_string()).collect();
        ids.sort();
        let mut want = vec![yours.id.to_string(), good.id.to_string()];
        want.sort();
        assert_eq!(ids, want, "{recalled:#?}");
        assert!(engine
            .recall_proactive("今天天气怎么样", Some("dir:/w"), 10)
            .unwrap()
            .is_empty());
    }

    #[test]
    fn recalled_entries_stay_within_400_chars() {
        let engine = engine();
        for i in 0..6 {
            proven(
                &engine,
                &format!("部署服务第{i}条：{}", "先在预发环境验证再上线。".repeat(15)),
                4,
                4,
            );
        }
        let recalled = engine.recall_proactive("帮我部署服务", None, 10).unwrap();
        let total: usize = recalled.iter().map(|e| e.body.chars().count()).sum();
        assert!(total <= MAX_PROACTIVE_CHARS, "{total}");
        assert!(recalled.len() >= 2, "{recalled:#?}");
        assert!(recalled.last().unwrap().body.ends_with('…'));
    }

    #[test]
    fn a_rule_pushed_out_of_the_rules_block_can_still_be_a_reminder() {
        let (engine, _room) = engine_with_room();
        engine
            .save_experience(strategy("部署服务前先跑冒烟测试"))
            .unwrap();
        for n in 0..MAX_PROMPT_RULES {
            std::thread::sleep(std::time::Duration::from_millis(2));
            engine
                .quick_save_experience(QuickSaveExperienceRequest {
                    body: format!("规矩第 {n} 条"),
                    scope: None,
                    message_id: None,
                })
                .unwrap();
        }
        assert!(!engine.user_rules_block(None).unwrap().contains("冒烟测试"));
        let (block, _) = engine.experience_reminders("帮我部署服务", None).unwrap();
        assert!(block.contains("部署服务前先跑冒烟测试"), "{block}");
    }

    #[test]
    fn reminders_skip_rules_already_in_the_prompt_and_cites_leave_the_score_alone() {
        let engine = engine();
        engine
            .save_experience(strategy("部署服务前先跑冒烟测试"))
            .unwrap();
        let good = proven(&engine, "部署服务时先看磁盘还剩多少", 2, 2);
        let (block, recalled) = engine
            .experience_reminders("帮我部署服务", Some("dir:/w"))
            .unwrap();
        assert!(block.starts_with("## 历史经验提醒"), "{block}");
        assert!(block.contains("部署服务时先看磁盘还剩多少"), "{block}");
        assert!(!block.contains("冒烟测试"), "{block}");
        assert_eq!(recalled.len(), 1);

        engine
            .record_experience_cites(std::slice::from_ref(&good.id))
            .unwrap();
        let after = engine.get_experience(&good.id).unwrap();
        assert_eq!(after.cites, 1);
        assert_eq!((after.uses, after.wins), (good.uses, good.wins));
        assert_eq!(after.updated_at, good.updated_at);
    }

    #[test]
    fn keywords_cut_chinese_into_threes_and_keep_english_words() {
        assert_eq!(keywords("改用pnpm安装, go"), vec!["pnpm"]);
        assert_eq!(keywords("数据库迁移"), vec!["数据库", "据库迁", "库迁移"]);
    }
}
