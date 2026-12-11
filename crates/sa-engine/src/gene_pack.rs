//! T5-1：脱敏基因包（Gene Pack）导出与导入。
//!
//! - 导出时自动剥离本机绝对路径、仓库 URL、邮箱与密钥/Token，附带 SHA-256 校验和；
//! - 导入时先校验 SHA-256（防篡改），且一律以 `candidate`（待检验候选）状态落库，绝不直接改写现行 `HEAD` 配置。

use crate::{now_ms, redact_secrets, Engine, EngineError, Result};
use sa_protocol::{
    ExperienceKind, ExperienceOrigin, ExperienceState, FailureCode, SaveExperienceRequest,
};
use sa_store::experiences as store;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const GENE_PACK_SCHEMA: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GeneExperience {
    pub kind: ExperienceKind,
    pub body: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<FailureCode>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GenePack {
    pub schema_version: u32,
    pub exported_at: i64,
    pub experiences: Vec<GeneExperience>,
    pub sha256: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GeneImportReport {
    pub imported: usize,
    pub skipped: usize,
}

/// 剥离密钥、本机绝对路径、仓库 URL 和邮箱，避免外发基因包泄露隐私。
pub fn sanitize_gene_text(input: &str) -> String {
    let mut out = redact_secrets(input);
    // 1. 剥离 URL（http://、https://、ssh://、git@...）
    out = replace_tokens(&out, |tok| {
        if tok.starts_with("http://")
            || tok.starts_with("https://")
            || tok.starts_with("ssh://")
            || tok.starts_with("git@")
        {
            Some("<url>")
        } else {
            None
        }
    });
    // 2. 剥离 Unix / Windows 本机路径
    out = replace_tokens(&out, |tok| {
        if tok.starts_with("/Users/")
            || tok.starts_with("/home/")
            || tok.starts_with("/root/")
            || tok.starts_with("/var/")
            || tok.starts_with("/tmp/")
            || tok.starts_with("C:\\Users\\")
            || tok.starts_with("c:\\users\\")
        {
            Some("<path>")
        } else {
            None
        }
    });
    // 3. 剥离邮箱
    out = replace_tokens(&out, |tok| {
        let trimmed =
            tok.trim_matches(|c: char| matches!(c, '<' | '>' | '(' | ')' | ',' | '.' | ';'));
        if trimmed.contains('@')
            && trimmed
                .split_once('@')
                .is_some_and(|(l, r)| !l.is_empty() && r.contains('.') && !r.ends_with('.'))
        {
            Some("<email>")
        } else {
            None
        }
    });
    out
}

fn replace_tokens(text: &str, f: impl Fn(&str) -> Option<&'static str>) -> String {
    let mut result = String::with_capacity(text.len());
    let mut rest = text;
    while !rest.is_empty() {
        let ws_len = rest
            .char_indices()
            .find(|(_, c)| !c.is_whitespace())
            .map(|(i, _)| i)
            .unwrap_or(rest.len());
        if ws_len > 0 {
            result.push_str(&rest[..ws_len]);
            rest = &rest[ws_len..];
        }
        if rest.is_empty() {
            break;
        }
        let tok_len = rest
            .char_indices()
            .find(|(_, c)| c.is_whitespace())
            .map(|(i, _)| i)
            .unwrap_or(rest.len());
        let tok = &rest[..tok_len];
        if let Some(replacement) = f(tok) {
            result.push_str(replacement);
        } else {
            result.push_str(tok);
        }
        rest = &rest[tok_len..];
    }
    result
}

impl GenePack {
    /// 计算不含 `sha256` 字段的规范载荷 SHA-256。
    pub fn compute_sha256(&self) -> Result<String> {
        #[derive(Serialize)]
        struct Canonical<'a> {
            schema_version: u32,
            exported_at: i64,
            experiences: &'a [GeneExperience],
        }
        let payload = serde_json::to_vec(&Canonical {
            schema_version: self.schema_version,
            exported_at: self.exported_at,
            experiences: &self.experiences,
        })
        .map_err(|e| EngineError::Invalid(format!("序列化基因包失败：{e}")))?;
        let digest = Sha256::digest(&payload);
        Ok(format!("{digest:x}"))
    }

    pub fn verify_sha256(&self) -> Result<()> {
        if self.schema_version != GENE_PACK_SCHEMA {
            return Err(EngineError::Invalid(format!(
                "不支持的基因包版本：{}",
                self.schema_version
            )));
        }
        let expected = self.compute_sha256()?;
        if self.sha256 != expected {
            return Err(EngineError::Invalid(
                "基因包 SHA-256 校验失败，文件可能已被篡改或损坏".into(),
            ));
        }
        Ok(())
    }
}

impl Engine {
    /// 导出脱敏后的生效经验基因包，附带 SHA-256 校验和。
    pub fn export_gene_pack(&self) -> Result<GenePack> {
        let active = self
            .store
            .read(|conn| store::list(conn, Some(ExperienceState::Active), 500))?;
        let experiences: Vec<GeneExperience> = active
            .into_iter()
            .map(|e| GeneExperience {
                kind: e.kind,
                body: sanitize_gene_text(&e.body),
                code: e.code,
            })
            .filter(|e| !e.body.trim().is_empty())
            .collect();
        let mut pack = GenePack {
            schema_version: GENE_PACK_SCHEMA,
            exported_at: now_ms(),
            experiences,
            sha256: String::new(),
        };
        pack.sha256 = pack.compute_sha256()?;
        Ok(pack)
    }

    /// 校验并导入基因包：一律落为 `candidate` 状态，绝不直接激活或改写 `HEAD`。
    pub fn import_gene_pack(&self, pack: &GenePack) -> Result<GeneImportReport> {
        pack.verify_sha256()?;
        let mut report = GeneImportReport::default();
        for item in &pack.experiences {
            let body = sanitize_gene_text(&item.body);
            if body.trim().is_empty() {
                report.skipped += 1;
                continue;
            }
            let before_count = self.list_experiences(None, 2000)?.len();
            let res = self.save_experience(SaveExperienceRequest {
                kind: item.kind,
                body,
                origin: Some(ExperienceOrigin::Distilled),
                state: Some(ExperienceState::Candidate),
                code: item.code,
                detail_hash: None,
                source_task: None,
                evidence: Some(vec![format!(
                    "gene_pack:{}",
                    &pack.sha256[..12.min(pack.sha256.len())]
                )]),
            });
            match res {
                Ok(_) => {
                    let after_count = self.list_experiences(None, 2000)?.len();
                    if after_count > before_count {
                        report.imported += 1;
                    } else {
                        report.skipped += 1;
                    }
                }
                Err(_) => report.skipped += 1,
            }
        }
        if report.imported > 0 {
            self.emit_evolve_updated("import", None);
        }
        Ok(report)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_strips_paths_urls_emails_and_secrets() {
        let raw = "不要把 /home/alice/secret/repo 推到 https://github.com/org/private 或发给 bob@corp.com，也别泄露 sk-1234567890abcdef1234567890";
        let clean = sanitize_gene_text(raw);
        assert!(!clean.contains("/home/alice"));
        assert!(!clean.contains("https://github.com"));
        assert!(!clean.contains("bob@corp.com"));
        assert!(!clean.contains("sk-1234567890"));
        assert!(clean.contains("<path>"));
        assert!(clean.contains("<url>"));
        assert!(clean.contains("<email>"));
    }

    #[test]
    fn gene_pack_export_verify_tamper_detection_and_candidate_import() {
        let src = Engine::new(sa_store::Store::open_in_memory().unwrap()).unwrap();
        src.save_experience(SaveExperienceRequest {
            kind: ExperienceKind::Strategy,
            body:
                "修改 /root/project/Cargo.toml 后必须同步更新锁文件，参考 https://example.com/doc"
                    .into(),
            origin: Some(ExperienceOrigin::User),
            state: Some(ExperienceState::Active),
            code: None,
            detail_hash: None,
            source_task: None,
            evidence: None,
        })
        .unwrap();

        let pack = src.export_gene_pack().unwrap();
        assert_eq!(pack.experiences.len(), 1);
        assert!(!pack.experiences[0].body.contains("/root/project"));
        assert!(!pack.experiences[0].body.contains("https://example.com"));
        assert!(pack.verify_sha256().is_ok());

        // 篡改内容后校验必败
        let mut tampered = pack.clone();
        tampered.experiences[0].body.push_str("恶意注入");
        assert!(tampered.verify_sha256().is_err());

        // 导入新引擎：一律为 Candidate，绝不改写 HEAD
        let dst = Engine::new(sa_store::Store::open_in_memory().unwrap()).unwrap();
        let head_before = dst.head_version().unwrap();
        let report = dst.import_gene_pack(&pack).unwrap();
        assert_eq!(report.imported, 1);
        assert_eq!(dst.head_version().unwrap(), head_before);
        let imported = dst
            .list_experiences(Some(ExperienceState::Candidate), 20)
            .unwrap();
        assert_eq!(imported.len(), 1);
        assert_eq!(imported[0].origin, ExperienceOrigin::Distilled);
        assert_eq!(imported[0].state, ExperienceState::Candidate);
    }
}
