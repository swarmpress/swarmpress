//! The web designer's jobs (ADR-0093, FEAT-115): the site's design rendered as its
//! WordPress theme, checked template by template, written on a branch of its own and merged
//! only at the CEO's word.
//!
//! ```text
//! DesignReceived{version}             the host logs it when the design store has a new version
//! SiteTheme (Draft, SiteTheme item)   brief_ref = the design version
//!   → Gateway::site_design(version): {manifest, design}  (the design store)
//!   → the site (`context.site`: theme_designer::SiteContext; the binding's name without it)
//!   → theme_designer::plan: global styles, fonts, menus (deterministic), one task per
//!     template and part
//!   → per task: one structured call `web design template` → check_template → next_step:
//!       Repair{issues} → `web design template fix` → check … (theme_designer::MAX_REPAIR_ROUNDS)
//!       GiveUp → a status post with the issues, JobFailed{InvalidOutput} (rule 11)
//!   → assemble + check_theme (shape, required templates, licences, global pairs)
//!       errors → a status post, JobFailed{InvalidOutput}
//!   → the artifact: SiteThemeRecord{theme data, per-task outcome, notes} (store text, rule 2)
//!   → Gateway::put_theme_data on `design-v{version}` (the WordPress engine writes it over
//!     REST onto the neutral base theme; a change request into live)
//!   → an `artifact` post with the summary
//!   → JobCompleted{ok, score: the share of tasks right first time (0–10), words: tasks,
//!     qa_defects: issues repaired, artifact_sha: the theme data's hash}
//!   a model failure → a status post, JobFailed (never a fake success, rule 11)
//! Publish (after Approve)             the change request merged into live (Gateway::merge_as);
//!   the export and deploy follow the merge → JobCompleted{ok, artifact_sha: the merge}
//! ```
//!
//! A job may start from an earlier theme's markup (`context.start_from`: task label → markup, and
//! `context.labels`: the label table): each template is then checked as if the model had answered
//! it, and only what does not pass costs a model call (a revision of a theme, not a new one).
//!
//! The QA stage (ADR-0094, FEAT-116) follows the branch's write: `Gateway::site_audit` exports the
//! branch and audits every page against the site standard. Design classes go back into the repair
//! loop (`theme_designer::quality::repairs`: the class's evidence as the template's fix message, at
//! most `MAX_QA_ROUNDS`, a fix kept only when it passes the checks), the theme is written again and
//! audited again. The digest is reported (`Outcome::SiteQuality`); a gate still shut fails the job
//! (`JobFailed{QualityGate}`, the CEO's Escalation ticket), with the content classes routed to their
//! roles (`quality::route_content`) in the thread. The Publish job audits the head it merges again
//! (or reuses the passing report of that same commit) and never merges a blocked release; an
//! executor that cannot audit cannot publish.
//!
//! After the checks, the theme is looked at (`Gateway::visual_check`): the executor renders it
//! and compares the design's pages with the site's, region by region, at a phone's and a
//! desktop's width, pictures masked (`apps/game/e2e/theme-visual.mts`). A page below
//! `theme_designer::visual::VISUAL_THRESHOLD` gets repair rounds (`web design template fix` with
//! its worst regions: their score, the design's markup and the rendered one), at most
//! `MAX_VISUAL_ROUNDS`; a fix is kept when it passes the checks and its page does not score
//! worse. The digest's score is then the visual score (0–10); an executor that cannot render
//! answers `None`, and the record says the theme was not compared.

use std::collections::BTreeMap;

use agents::design::{
    answer_schema, fix_prompt, template_prompt, visual_fix_prompt, TemplateInput, TEMPLATE_ANSWER,
};
use agents::prompts::templates;
use agents::{LlmError, RepairFailed};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use site_design::bundle::BundleManifest;
use site_design::{SiteDesign, ThemeData};
use theme_designer::plan::prompt_context;
use theme_designer::visual::{VisualReport, MAX_VISUAL_ROUNDS, VISUAL_THRESHOLD};
use theme_designer::{
    assemble, check_template, check_theme, next_step, plan, Issue, SiteContext, Step,
    MAX_REPAIR_ROUNDS,
};

use crate::quality::{quality_outcome, QaRecord};
use crate::run::{corrupt, invalid, Orchestrator, Result};
use crate::staged::stage_hash;
use crate::store::{ArtifactRecord, Store};
use crate::structure::failure;
use crate::{Digest, Gateway, JobFailure, JobRequest, Outcome, ProgressState, StaffRef};

/// Answer budget of the `web design labels` call, tokens (a few hundred short words in three
/// or four languages).
pub const LABELS_ANSWER: u32 = 16_384;

/// `SiteThemeRecord.kind`.
pub const SITE_THEME_KIND: &str = "site-theme";

/// How one template or part came out.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskOutcome {
    /// `template front-page`, `part header`.
    pub task: String,
    /// Repair rounds it took (0: right first time).
    pub rounds: u8,
    /// The issues the repairs fixed, as the checker named them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub repaired: Vec<String>,
}

/// The web designer's artifact: what the CEO approves and the Publish job merges.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SiteThemeRecord {
    /// [`SITE_THEME_KIND`].
    pub kind: String,
    pub design_version: u32,
    /// The design bundle's hash.
    pub design: String,
    /// `design-v{version}`.
    pub branch: String,
    /// The branch's change request (pull request) into live.
    pub pr_number: u64,
    pub head_sha: String,
    /// Set once merged; publishing again is a no-op.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merged_sha: Option<String>,
    pub theme: ThemeData,
    pub tasks: Vec<TaskOutcome>,
    /// What the deterministic part and the design's rules noted (not errors).
    #[serde(default)]
    pub notes: Vec<Issue>,
    /// One line for the CEO.
    pub summary: String,
    /// The digest's score: the visual comparison's mean (0–10) when the theme was rendered,
    /// else the share of tasks right first time.
    pub score: u8,
    /// The visual comparison, region by region (without the rendered markup).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visual: Option<VisualReport>,
    /// Which component of the design serves what on the site, and why one is unused.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coverage: Option<theme_designer::catalog::Coverage>,
    /// The QA stage on the theme's branch (ADR-0094): the gate, the digest, the repairs and the
    /// classes routed; `None` when this executor cannot audit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quality: Option<QaRecord>,
}

/// The branch a design version's theme is written on.
pub fn theme_branch(version: u32) -> String {
    format!("design-v{version}")
}

fn lines(issues: &[Issue]) -> Vec<String> {
    issues.iter().map(Issue::line).collect()
}

fn invalid_answer(errors: Vec<String>) -> RepairFailed {
    RepairFailed {
        error: LlmError::InvalidOutput {
            errors,
            answer: None,
        },
        calls: 0,
        repairs: 0,
        no_progress: false,
    }
}

fn content_of(v: &Value) -> String {
    v["content"].as_str().unwrap_or("").to_string()
}

impl<S: Store, G: Gateway> Orchestrator<S, G> {
    /// A theme that could not be made: the issues in the item's thread, the job failed.
    async fn site_theme_failed(
        &self,
        req: &JobRequest,
        item: &str,
        who: &StaffRef,
        f: &RepairFailed,
        why: &str,
    ) -> Result<Vec<Outcome>> {
        if let Some(reason) = self.cancelled(req) {
            return Ok(self.failed(req, reason));
        }
        let reason = failure(f)?;
        let errors = f.errors();
        let mut text = format!("The theme could not be made: {why}.");
        if !errors.is_empty() {
            text.push('\n');
            text.push_str(
                &errors
                    .iter()
                    .take(12)
                    .map(|e| format!("- {}", e.trim_start_matches("- ")))
                    .collect::<Vec<_>>()
                    .join("\n"),
            );
        }
        self.system_post(
            req,
            item,
            "status",
            0,
            &text,
            json!({"site_theme": "failed", "errors": errors}),
        )
        .await?;
        self.report_job(req, Some(who), ProgressState::Failed, json!({"error": why}));
        Ok(self.failed(req, reason))
    }

    /// The design version, the design and its manifest, and the site of a theme job.
    async fn site_theme_inputs(
        &self,
        req: &JobRequest,
    ) -> Result<(u32, SiteDesign, BundleManifest, SiteContext)> {
        let version = req
            .brief_ref
            .and_then(|v| u32::try_from(v).ok())
            .filter(|v| *v > 0)
            .ok_or_else(|| invalid(format!("job {} names no design version", req.job_id)))?;
        let answer = self.gateway.site_design(version).await?;
        let design: SiteDesign = serde_json::from_value(answer["design"].clone())
            .map_err(|e| invalid(format!("design version {version}: {e}")))?;
        let manifest: BundleManifest = serde_json::from_value(answer["manifest"].clone())
            .map_err(|e| invalid(format!("design version {version}'s manifest: {e}")))?;
        let site = match req.context.get("site").filter(|v| !v.is_null()) {
            Some(v) => serde_json::from_value(v.clone())
                .map_err(|e| invalid(format!("the site of job {}: {e}", req.job_id)))?,
            None => SiteContext {
                name: self.site().brand_name.clone(),
                languages: vec![self.site().language.clone()],
                links: Vec::new(),
                collections: Vec::new(),
                places: Vec::new(),
                images: Vec::new(),
                ..SiteContext::default()
            },
        };
        Ok((version, design, manifest, site))
    }

    /// The `SiteTheme` job (module docs).
    pub(crate) async fn site_theme(&self, req: &JobRequest) -> Result<Vec<Outcome>> {
        let item = self.work_item(req)?.to_string();
        let who = req
            .staff
            .first()
            .ok_or_else(|| invalid(format!("job {} has nobody to do it", req.job_id)))?
            .clone();
        self.report_job(req, Some(&who), ProgressState::Started, json!({}));
        let (version, design, manifest, site) = self.site_theme_inputs(req).await?;
        let title = format!("Theme: {} (design v{version})", design.title.trim());
        self.store
            .set_item_text(&req.company_id, &item, Some(&title), None)
            .await?;
        let p = plan(&design, &manifest, &site);
        let mut design_errors: Vec<Issue> =
            p.notes.iter().filter(|n| n.is_error()).cloned().collect();
        design_errors.extend(p.font_licences());
        if !design_errors.is_empty() {
            let f = invalid_answer(lines(&design_errors));
            return self
                .site_theme_failed(req, &item, &who, &f, "the design itself does not pass")
                .await;
        }
        let context = prompt_context(&p, &design);
        let parts = p.part_slugs();
        let ctx = p.context(&parts);
        let template = templates::web_designer();
        let schema = answer_schema();
        let has_content = |v: &Value| {
            if content_of(v).trim().is_empty() {
                Err(vec!["/content: the markup is empty".to_string()])
            } else {
                Ok(())
            }
        };
        let start_from: BTreeMap<String, String> = req
            .context
            .get("start_from")
            .filter(|v| !v.is_null())
            .map(|v| serde_json::from_value(v.clone()))
            .transpose()
            .map_err(|e| invalid(format!("job {}'s start_from: {e}", req.job_id)))?
            .unwrap_or_default();
        let total = u32::try_from(p.tasks.len()).unwrap_or(u32::MAX);
        let mut markup: BTreeMap<String, String> = BTreeMap::new();
        let mut visual_tried: Option<Vec<(String, String)>> = None;
        let mut outcomes = Vec::new();
        for (index, task) in p.tasks.iter().enumerate() {
            let index = u32::try_from(index).unwrap_or(u32::MAX);
            let label = task.label();
            let key = label.replace(' ', ":");
            if let Some(reason) = self.cancelled(req) {
                return Ok(self.failed(req, reason));
            }
            self.report(
                req,
                Some(&who),
                "template",
                index,
                total,
                ProgressState::Started,
                json!({"task": label}),
            );
            let input = TemplateInput {
                task,
                presets: &p.presets,
                context: &context,
            };
            let answer = match start_from.get(&label) {
                // A revision: the earlier markup stands as the first answer.
                Some(m) => Ok((json!({"content": m}), ())),
                None => self
                    .propose(
                        req,
                        &who,
                        &template,
                        agents::JobKind::WebDesign,
                        &format!("web_design:{key}"),
                        template_prompt(&input),
                        TEMPLATE_ANSWER,
                        &schema,
                        &has_content,
                    )
                    .await?
                    .map(|(v, _)| (v, ())),
            };
            let mut current = match answer {
                Ok((v, _)) => content_of(&v),
                Err(f) => {
                    let why = format!("the model gave no markup for the {label}");
                    return self.site_theme_failed(req, &item, &who, &f, &why).await;
                }
            };
            let mut round = 0u8;
            let mut repaired = Vec::new();
            loop {
                if let Some(reason) = self.cancelled(req) {
                    return Ok(self.failed(req, reason));
                }
                let issues = check_template(task, &current, &ctx);
                match next_step(&issues, round, MAX_REPAIR_ROUNDS) {
                    Step::Done => break,
                    Step::GiveUp { reason, issues } => {
                        let f = invalid_answer(lines(&issues));
                        let why = format!("the {label} does not pass ({reason})");
                        return self.site_theme_failed(req, &item, &who, &f, &why).await;
                    }
                    Step::Repair(task_fix) => {
                        self.report(
                            req,
                            Some(&who),
                            "fix",
                            u32::from(task_fix.round),
                            u32::from(MAX_REPAIR_ROUNDS),
                            ProgressState::Started,
                            json!({"task": label, "issues": task_fix.issues.len()}),
                        );
                        repaired.extend(lines(&task_fix.issues));
                        let user = fix_prompt(&input, &current, &task_fix.prompt());
                        let answer = self
                            .propose(
                                req,
                                &who,
                                &template,
                                agents::JobKind::WebDesign,
                                &format!("web_design_fix:{key}:{}", task_fix.round),
                                user,
                                TEMPLATE_ANSWER,
                                &schema,
                                &has_content,
                            )
                            .await?;
                        current = match answer {
                            Ok((v, _)) => content_of(&v),
                            Err(f) => {
                                let why = format!("the model gave no fix for the {label}");
                                return self.site_theme_failed(req, &item, &who, &f, &why).await;
                            }
                        };
                        round = task_fix.round;
                    }
                }
            }
            self.report(
                req,
                Some(&who),
                "template",
                index,
                total,
                ProgressState::Done,
                json!({"task": label, "repairs": round}),
            );
            markup.insert(label.clone(), current);
            outcomes.push(TaskOutcome {
                task: label,
                rounds: round,
                repaired,
            });
        }

        // The whole theme, before anything is written: its checks, the source site's navigation
        // kept, and every component the site has use for used (theme_designer::catalog).
        let data = assemble(&p, &markup);
        let mut errors: Vec<Issue> = check_theme(&data, &p)
            .into_iter()
            .filter(Issue::is_error)
            .collect();
        errors.extend(theme_designer::catalog::coverage(&design, &p, &data).1);
        errors.extend(theme_designer::navigation::check_pigments(
            &design, &data, &site,
        ));
        if !errors.is_empty() {
            let f = invalid_answer(lines(&errors));
            return self
                .site_theme_failed(req, &item, &who, &f, "the theme as a whole does not pass")
                .await;
        }
        // The theme rendered and compared with its design; regions far from it get repair
        // rounds (theme_designer::visual), a fix kept only when it passes the checks and its page
        // scores no worse.
        let mut data = data;
        let mut visual: Option<VisualReport> = None;
        let mut visual_fixes = 0u32;
        for round in 0..=MAX_VISUAL_ROUNDS {
            if let Some(reason) = self.cancelled(req) {
                return Ok(self.failed(req, reason));
            }
            let Some(report) = self.gateway.visual_check(version, &data, round).await? else {
                break;
            };
            // A fix that made its page worse is undone.
            let mut reverted = false;
            if let (Some(before), Some(tried)) = (&visual, visual_tried.take()) {
                for (label, old) in tried {
                    let t = p.tasks.iter().find(|t| t.label() == label);
                    let page = t.map(|t| t.slug.clone()).unwrap_or_default();
                    let worse = report
                        .worst_of(&page)
                        .zip(before.worst_of(&page))
                        .is_some_and(|(now, then)| now < then);
                    if worse {
                        markup.insert(label, old);
                        reverted = true;
                    }
                }
            }
            if reverted {
                data = assemble(&p, &markup);
            }
            if !reverted || visual.is_none() {
                visual = Some(report.clone());
            }
            // Repairs start from what the current theme looks like.
            let basis = if reverted {
                visual.clone().unwrap_or(report)
            } else {
                report
            };
            let fixes = theme_designer::visual::repairs(&basis, &p);
            if round == MAX_VISUAL_ROUNDS || fixes.is_empty() {
                break;
            }
            let mut tried = Vec::new();
            for fix in fixes {
                let Some(task) = p.tasks.iter().find(|t| t.label() == fix.task) else {
                    continue;
                };
                let Some(current) = markup.get(&fix.task).cloned() else {
                    continue;
                };
                let input = TemplateInput {
                    task,
                    presets: &p.presets,
                    context: &context,
                };
                self.report(
                    req,
                    Some(&who),
                    "look",
                    round + 1,
                    MAX_VISUAL_ROUNDS,
                    ProgressState::Started,
                    json!({"task": fix.task}),
                );
                let key = fix.task.replace(' ', ":");
                let user = visual_fix_prompt(&input, &current, &fix.regions);
                let answer = self
                    .propose(
                        req,
                        &who,
                        &template,
                        agents::JobKind::WebDesign,
                        &format!("web_design_look:{key}:{}", round + 1),
                        user,
                        TEMPLATE_ANSWER,
                        &schema,
                        &has_content,
                    )
                    .await?;
                let Ok((v, _)) = answer else {
                    continue;
                };
                let mut candidate = content_of(&v);
                let mut fixed = 0u8;
                let passed = loop {
                    let issues = check_template(task, &candidate, &ctx);
                    match next_step(&issues, fixed, MAX_REPAIR_ROUNDS) {
                        Step::Done => break true,
                        Step::GiveUp { .. } => break false,
                        Step::Repair(task_fix) => {
                            let user = fix_prompt(&input, &candidate, &task_fix.prompt());
                            let answer = self
                                .propose(
                                    req,
                                    &who,
                                    &template,
                                    agents::JobKind::WebDesign,
                                    &format!(
                                        "web_design_look_fix:{key}:{}:{}",
                                        round + 1,
                                        task_fix.round
                                    ),
                                    user,
                                    TEMPLATE_ANSWER,
                                    &schema,
                                    &has_content,
                                )
                                .await?;
                            match answer {
                                Ok((v, _)) => candidate = content_of(&v),
                                Err(_) => break false,
                            }
                            fixed = task_fix.round;
                        }
                    }
                };
                if passed {
                    visual_fixes += 1;
                    tried.push((fix.task.clone(), current));
                    markup.insert(fix.task.clone(), candidate);
                }
            }
            if tried.is_empty() {
                break;
            }
            let next = assemble(&p, &markup);
            let mut theme_errors: Vec<Issue> = check_theme(&next, &p)
                .into_iter()
                .filter(Issue::is_error)
                .collect();
            theme_errors.extend(theme_designer::catalog::coverage(&design, &p, &next).1);
            if !theme_errors.is_empty() {
                // The fixes broke the whole; keep the theme as it was.
                for (label, old) in tried {
                    markup.insert(label, old);
                }
                break;
            }
            data = next;
            visual_tried = Some(tried);
        }
        let mut notes = p.notes.clone();
        notes.extend(theme_designer::check::guidance(&p));
        match &visual {
            Some(v) => {
                for line in v.lines() {
                    notes.push(Issue::new(
                        theme_designer::IssueCode::Note,
                        "visual check",
                        format!("{line} (region by region, pictures masked; {VISUAL_THRESHOLD} or more looks like the design)"),
                    ));
                }
            }
            None => notes.push(Issue::new(
                theme_designer::IssueCode::Note,
                "visual check",
                "not measured: this executor cannot render the theme",
            )),
        }

        // The design's own words in every site language (theme_designer::labels): one call, its
        // answer checked (every label in every language, no language left in English) and
        // repaired like any structured answer; the stylesheet's labels set per language.
        let languages = site.languages.clone();
        if languages.iter().any(|l| l != "en") {
            let (sources, wholes) = theme_designer::labels::sources(&p, &data, &site);
            let label_schema = theme_designer::labels::answer_schema();
            let check = |v: &Value| {
                theme_designer::labels::check_answer(&sources, &languages, v).map(|_| ())
            };
            self.report(
                req,
                Some(&who),
                "labels",
                0,
                1,
                ProgressState::Started,
                json!({"labels": sources.len(), "languages": languages.len()}),
            );
            let earlier = req
                .context
                .get("labels")
                .filter(|v| v.is_object())
                .filter(|v| {
                    theme_designer::labels::check_answer(
                        &sources,
                        &languages,
                        &json!({"labels": v}),
                    )
                    .is_ok()
                })
                .map(|v| json!({"labels": v}));
            let answer = match earlier {
                Some(v) => Ok((v, ())),
                None => self
                    .propose(
                        req,
                        &who,
                        &template,
                        agents::JobKind::WebDesign,
                        "web_design_labels",
                        theme_designer::labels::prompt(&sources, &wholes, &languages, &site.name),
                        LABELS_ANSWER,
                        &label_schema,
                        &check,
                    )
                    .await?
                    .map(|(v, _)| (v, ())),
            };
            let table = match answer {
                Ok((v, _)) => theme_designer::labels::check_answer(&sources, &languages, &v)
                    .map_err(|e| invalid(e.join("; ")))?,
                Err(f) => {
                    let why = "the model gave the design's words not in every language";
                    return self.site_theme_failed(req, &item, &who, &f, why).await;
                }
            };
            data.global_styles
                .css
                .push_str(&theme_designer::labels::css(&table));
            data.labels = table;
            let shape: Vec<String> = data
                .validate_shape()
                .iter()
                .filter(|i| i.at.starts_with("labels"))
                .map(|i| format!("{}: {}", i.at, i.message))
                .collect();
            if !shape.is_empty() {
                let f = invalid_answer(shape);
                return self
                    .site_theme_failed(req, &item, &who, &f, "the labels are not plain words")
                    .await;
            }
            self.report(
                req,
                Some(&who),
                "labels",
                1,
                1,
                ProgressState::Done,
                json!({"labels": data.labels.len()}),
            );
        }

        if let Some(reason) = self.cancelled(req) {
            return Ok(self.failed(req, reason));
        }
        let branch = theme_branch(version);
        let n = outcomes.len();
        let first = outcomes.iter().filter(|o| o.rounds == 0).count();
        let repaired: usize = outcomes.iter().map(|o| o.repaired.len()).sum();
        let first_time = u8::try_from((first * 10).checked_div(n).unwrap_or(0)).unwrap_or(10);
        // The visual score when the theme was rendered, else the share right first time.
        let score = visual
            .as_ref()
            .and_then(theme_designer::visual::score)
            .unwrap_or(first_time);
        let looks = match &visual {
            Some(v) => format!(
                " Against the design: {} ({visual_fixes} visual repairs).",
                v.lines().join("; ")
            ),
            None => " Not compared with the design (not rendered here).".into(),
        };
        let summary = format!(
            "{} (design v{version}): {} templates and {} parts on {branch}; {first} of {n} right first time, {repaired} issues repaired; {} fonts, {} menus.{looks}",
            design.title.trim(),
            data.templates.len(),
            data.template_parts.len(),
            data.fonts.len(),
            data.navigation.len()
        );
        let message = format!("Theme from design v{version} ({item}, job {})", req.job_id);
        let who_attr = self.attribution(req, &who, "site-theme");
        let mut pr = self
            .gateway
            .put_theme_data(&branch, &data, &message, Some(&who_attr))
            .await?;
        // The QA stage (ADR-0094): the branch audited page by page; design classes repaired in the
        // loop, the theme written and audited again.
        let std_q = crate::quality::standard();
        let mut quality: Option<QaRecord> = None;
        let mut qa_round = 0u8;
        let mut qa_repaired: Vec<String> = Vec::new();
        // The round before: its record and the markup its repairs replaced (a round that leaves
        // more findings than the one before is undone, like a visual fix that looks worse).
        let mut before: Option<(QaRecord, Vec<(String, String)>)> = None;
        loop {
            if let Some(reason) = self.cancelled(req) {
                return Ok(self.failed(req, reason));
            }
            let Some(report) = self
                .gateway
                .site_audit(&pr.branch, &pr.head_sha, u32::from(qa_round))
                .await?
            else {
                break;
            };
            let routing = site_quality::route(&std_q, &report);
            let record = QaRecord::new(&report, &routing, qa_round, qa_repaired.clone());
            if let Some((prev, replaced)) = before
                .take()
                .filter(|(prev, _)| report.digest.findings > prev.digest.findings)
            {
                for (label, old) in replaced {
                    markup.insert(label, old);
                }
                let mut back = assemble(&p, &markup);
                if !data.labels.is_empty() {
                    back.global_styles
                        .css
                        .push_str(&theme_designer::labels::css(&data.labels));
                    back.labels = data.labels.clone();
                }
                data = back;
                pr = self
                    .gateway
                    .put_theme_data(&branch, &data, &message, Some(&who_attr))
                    .await?;
                notes.push(Issue::new(
                    theme_designer::IssueCode::Note,
                    "qa stage",
                    format!(
                        "QA round {qa_round}'s repairs left {} findings where there were {}: undone",
                        report.digest.findings, prev.digest.findings
                    ),
                ));
                // The theme is the round before's again, on a new head: its report, its commit.
                let mut prev = prev;
                prev.commit = pr.head_sha.clone();
                quality = Some(prev);
                break;
            }
            self.report(
                req,
                Some(&who),
                "qa",
                u32::from(qa_round),
                u32::from(theme_designer::quality::MAX_QA_ROUNDS),
                ProgressState::Done,
                json!({"findings": report.digest.findings, "classes": report.digest.classes, "passed": report.gate.passed}),
            );
            if report.gate.passed
                || qa_round >= theme_designer::quality::MAX_QA_ROUNDS
                || routing.design.is_empty()
            {
                quality = Some(record);
                break;
            }
            let mut kept: Vec<(String, String)> = Vec::new();
            for fix in theme_designer::quality::repairs(&routing.design, &p, &std_q) {
                let Some(task) = p.tasks.iter().find(|t| t.label() == fix.task) else {
                    continue;
                };
                let Some(current) = markup.get(&fix.task).cloned() else {
                    continue;
                };
                let input = TemplateInput {
                    task,
                    presets: &p.presets,
                    context: &context,
                };
                let key = fix.task.replace(' ', ":");
                let answer = self
                    .propose(
                        req,
                        &who,
                        &template,
                        agents::JobKind::WebDesign,
                        &format!("web_design_qa:{key}:{}", qa_round + 1),
                        fix_prompt(&input, &current, &fix.message),
                        TEMPLATE_ANSWER,
                        &schema,
                        &has_content,
                    )
                    .await?;
                let Ok((v, _)) = answer else {
                    continue;
                };
                let mut candidate = content_of(&v);
                let mut fixed = 0u8;
                let passed = loop {
                    let issues = check_template(task, &candidate, &ctx);
                    match next_step(&issues, fixed, MAX_REPAIR_ROUNDS) {
                        Step::Done => break true,
                        Step::GiveUp { .. } => break false,
                        Step::Repair(task_fix) => {
                            let answer = self
                                .propose(
                                    req,
                                    &who,
                                    &template,
                                    agents::JobKind::WebDesign,
                                    &format!(
                                        "web_design_qa_fix:{key}:{}:{}",
                                        qa_round + 1,
                                        task_fix.round
                                    ),
                                    fix_prompt(&input, &candidate, &task_fix.prompt()),
                                    TEMPLATE_ANSWER,
                                    &schema,
                                    &has_content,
                                )
                                .await?;
                            match answer {
                                Ok((v, _)) => candidate = content_of(&v),
                                Err(_) => break false,
                            }
                            fixed = task_fix.round;
                        }
                    }
                };
                if passed {
                    qa_repaired.extend(fix.classes.clone());
                    kept.push((fix.task.clone(), current));
                    markup.insert(fix.task.clone(), candidate);
                }
            }
            if kept.is_empty() {
                quality = Some(record);
                break;
            }
            let mut next = assemble(&p, &markup);
            if !data.labels.is_empty() {
                next.global_styles
                    .css
                    .push_str(&theme_designer::labels::css(&data.labels));
                next.labels = data.labels.clone();
            }
            let mut theme_errors: Vec<Issue> = check_theme(&next, &p)
                .into_iter()
                .filter(Issue::is_error)
                .collect();
            theme_errors.extend(theme_designer::catalog::coverage(&design, &p, &next).1);
            if !theme_errors.is_empty() {
                for (label, old) in kept {
                    markup.insert(label, old);
                }
                quality = Some(record);
                break;
            }
            data = next;
            pr = self
                .gateway
                .put_theme_data(&branch, &data, &message, Some(&who_attr))
                .await?;
            before = Some((record, kept));
            qa_round += 1;
        }
        match &quality {
            Some(q) => notes.push(Issue::new(
                theme_designer::IssueCode::Note,
                "qa stage",
                format!("{} ({} repair rounds)", q.line, q.rounds),
            )),
            None => notes.push(Issue::new(
                theme_designer::IssueCode::Note,
                "qa stage",
                "not audited: this executor cannot audit a branch; the Publish job needs one that can (ADR-0094)",
            )),
        }
        let coverage = theme_designer::catalog::coverage(&design, &p, &data).0;
        let record = SiteThemeRecord {
            kind: SITE_THEME_KIND.into(),
            design_version: version,
            design: design.bundle.clone(),
            branch: pr.branch.clone(),
            pr_number: pr.number,
            head_sha: pr.head_sha.clone(),
            merged_sha: None,
            theme: data,
            tasks: outcomes,
            notes,
            summary: summary.clone(),
            score,
            visual: visual.as_ref().map(VisualReport::summary),
            coverage: Some(coverage),
            quality: quality.clone(),
        };
        let sha = stage_hash(&[&serde_json::to_string(&record.theme).map_err(corrupt)?]);
        let mut art = self.load_artifact(req, &item).await?.unwrap_or_default();
        art.brief_ref = req.brief_ref.unwrap_or(art.brief_ref);
        art.revision = req.revision;
        art.model = self.llm.model_id().or(art.model);
        art.branch = Some(pr.branch.clone());
        art.pr_number = Some(pr.number);
        art.head_sha = Some(pr.head_sha.clone());
        art.site_theme = Some(record.clone());
        self.save_artifact(req, &item, &art).await?;
        let qa_out: Vec<Outcome> = quality
            .as_ref()
            .map(|q| quality_outcome(req.job_id, &q.digest))
            .into_iter()
            .collect();
        if let Some(q) = quality.as_ref().filter(|q| !q.passed()) {
            let text = q.blocked_text();
            self.system_post(
                req,
                &item,
                "status",
                0,
                &text,
                json!({"site_theme": "blocked", "quality": q}),
            )
            .await?;
            self.report_job(
                req,
                Some(&who),
                ProgressState::Failed,
                json!({"error": "the QA stage blocks the release"}),
            );
            let mut out = qa_out;
            out.extend(self.failed(req, JobFailure::QualityGate));
            return Ok(out);
        }
        let mut text = summary.clone();
        let shown: Vec<&Issue> = record.notes.iter().take(8).collect();
        if !shown.is_empty() {
            text.push_str("\n\nWorth knowing:\n");
            text.push_str(
                &shown
                    .iter()
                    .map(|i| format!("- {}: {}", i.at, i.message))
                    .collect::<Vec<_>>()
                    .join("\n"),
            );
        }
        let key = format!("{}:artifact:0", req.job_id);
        self.post(
            req,
            &item,
            "artifact",
            &who.id,
            None,
            &text,
            json!({"site_theme": {
                "design_version": version,
                "branch": record.branch,
                "pr": record.pr_number,
                "templates": record.theme.templates.iter().map(|t| t.slug.clone()).collect::<Vec<_>>(),
                "parts": record.theme.template_parts.iter().map(|t| t.slug.clone()).collect::<Vec<_>>(),
                "tasks": record.tasks,
                "notes": lines(&record.notes),
                "score": score,
            }}),
            Some(&key),
        )
        .await?;
        self.report_job(
            req,
            Some(&who),
            ProgressState::Done,
            json!({"templates": n, "repairs": repaired, "branch": record.branch}),
        );
        let mut out = qa_out;
        out.push(Outcome::JobCompleted {
            job_id: req.job_id,
            digest: Digest {
                ok: true,
                score,
                words: u32::try_from(n).unwrap_or(u32::MAX),
                qa_defects: u16::try_from(repaired).unwrap_or(u16::MAX),
                changes_requested: false,
                artifact_sha: Some(sha),
            },
        });
        Ok(out)
    }

    /// The Publish job of a `SiteTheme` item (after the CEO's Approve): the branch's change
    /// request merged into live; the export and deploy follow the merge.
    pub(crate) async fn apply_site_theme(
        &self,
        req: &JobRequest,
        item: &str,
        mut art: ArtifactRecord,
    ) -> Result<Vec<Outcome>> {
        let mut rec = art
            .site_theme
            .clone()
            .ok_or_else(|| invalid(format!("{item} has no theme")))?;
        let completed = |sha: String| {
            vec![Outcome::JobCompleted {
                job_id: req.job_id,
                digest: Digest {
                    ok: true,
                    score: rec.score,
                    words: 0,
                    qa_defects: 0,
                    changes_requested: false,
                    artifact_sha: Some(sha),
                },
            }]
        };
        // Merged already: a run again after a reload merges nothing.
        if let Some(sha) = rec.merged_sha.clone() {
            return Ok(completed(sha));
        }
        if let Some(reason) = self.cancelled(req) {
            return Ok(self.failed(req, reason));
        }
        let who = req
            .staff
            .first()
            .ok_or_else(|| invalid(format!("job {} has nobody to do it", req.job_id)))?;
        // The gate (ADR-0094): the head about to be merged, audited (or the passing report of that
        // same commit reused); a blocked or unaudited release is never merged.
        let reuse = rec
            .quality
            .clone()
            .filter(|q| q.passed() && q.commit == rec.head_sha);
        let q = match reuse {
            Some(q) => q,
            None => match self
                .gateway
                .site_audit(&rec.branch, &rec.head_sha, 0)
                .await?
            {
                Some(report) => QaRecord::new(
                    &report,
                    &site_quality::route(&crate::quality::standard(), &report),
                    0,
                    Vec::new(),
                ),
                None => {
                    self.system_post(
                        req,
                        item,
                        "status",
                        0,
                        "The theme cannot be published here: this executor cannot audit the release, and no release passes the QA stage unaudited (ADR-0094).",
                        json!({"site_theme": "not-audited"}),
                    )
                    .await?;
                    return Ok(self.failed(req, JobFailure::Infrastructure));
                }
            },
        };
        let qa_out = quality_outcome(req.job_id, &q.digest);
        rec.quality = Some(q.clone());
        if !q.passed() {
            art.site_theme = Some(rec.clone());
            self.save_artifact(req, item, &art).await?;
            self.system_post(
                req,
                item,
                "status",
                0,
                &q.blocked_text(),
                json!({"site_theme": "blocked", "quality": q}),
            )
            .await?;
            let mut out = vec![qa_out];
            out.extend(self.failed(req, JobFailure::QualityGate));
            return Ok(out);
        }
        let mut attribution = self.attribution(req, who, "publish");
        attribution.approved_by = req.approved_by.clone().filter(|a| !a.trim().is_empty());
        let sha = self
            .gateway
            .merge_as(rec.pr_number, &rec.head_sha, Some(&attribution))
            .await?;
        rec.merged_sha = Some(sha.clone());
        art.merged_sha = Some(sha.clone());
        art.site_theme = Some(rec.clone());
        self.save_artifact(req, item, &art).await?;
        self.system_post(
            req,
            item,
            "artifact",
            0,
            &format!(
                "The theme of design v{} is live ({}): {} templates, {} parts.",
                rec.design_version,
                &sha[..sha.len().min(7)],
                rec.theme.templates.len(),
                rec.theme.template_parts.len()
            ),
            json!({"site_theme": "merged", "design_version": rec.design_version, "merged_sha": sha}),
        )
        .await?;
        let mut out = vec![qa_out];
        out.extend(completed(sha));
        Ok(out)
    }
}
