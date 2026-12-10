//! P5-1 经验库（03 自进化 第 3 节）：策略、技能、抗体和知识页的存取与检索。
//! 你写的经验直接生效，别的来源先当候选；同一条经验再提一次只并证据，不重复存。

use crate::{now_ms, Engine, EngineError, Result};
use sa_protocol::{
    Experience, ExperienceId, ExperienceKind, ExperienceOrigin, ExperienceState, FailureCode,
    KnowledgeId, KnowledgePage, SaveExperienceRequest, SaveKnowledgeRequest,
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

impl Engine {
    /// 写一条经验；同种类里内容相同的已经有了，就把新证据并进去，返回原来那条。
    pub fn save_experience(&self, req: SaveExperienceRequest) -> Result<Experience> {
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
        let key = serde_json::json!([
            req.code.map(FailureCode::as_str).unwrap_or(""),
            detail_hash.as_deref().unwrap_or(""),
            content,
        ])
        .to_string();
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
                    text_similarity(&body_key(e.kind, &e.body), &content) >= DUPLICATE_SIMILARITY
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
            };
            store::insert(tx, &experience, &key)?;
            Ok(experience)
        })?)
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
}
