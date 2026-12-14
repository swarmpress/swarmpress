//! The orchestrator: turns sim job requests into agent work, repo changes and
//! plan posts, and reports outcomes back (docs/mvp.md, ADR-0011, ADR-0038).
//!
//! The sim owns every state transition (ADR-0011). The orchestrator never
//! decides what happens next to a work item; it runs exactly the job it is
//! given and reports a typed [`Outcome`] that the caller turns into a
//! `ServerCommand` for the sim.
//!
//! It is decoupled from any runtime or database so that it compiles to
//! `wasm32-unknown-unknown` and runs in the browser (ADR-0038):
//!
//! - [`Store`] holds text: briefs, artifacts, transcripts and the plan thread.
//!   [`MemStore`] is the in-memory implementation; the browser plugs in its
//!   Turso/sqlite-wasm store through the JS bridge (`crates/orchestrator-wasm`),
//!   the server a SQLite one.
//! - [`Gateway`] performs repo operations: open a draft PR, merge it.
//!   [`FakeGateway`] is in-memory; [`GithubGateway`] (native only) wraps
//!   `github::ContentRepo`; the browser uses an HTTP gateway to the central
//!   service.
//! - The LLM is the agents crate's [`agents::Llm`].
//! - [`Progress`] (optional) hears what a job is doing, stage by stage
//!   ([`ProgressEvent`]): the browser's HUD and activity log (ADR-0058).
//! - [`CancelToken`] stops a running job between stages (P6): the host
//!   cancels a job past its wall-clock limit; it ends with `JobFailed`.
//!
//! Repo writes carry an [`Attribution`] (ADR-0056 decision 8, as narrowed by
//! ADR-0058 decision 10): the draft commit names the writer's persona, the
//! squash commit the writer, the editor and the approver.
//!
//! The Draft and Review jobs run in bounded stages (ADR-0058, `staged`):
//! each stage is one model call that fits the model's context
//! ([`agents::article_prompts::LlmProfile`]) and is stored by
//! `(company, job, stage, index)`, so a re-run job repeats no completed call.
//!
//! Async traits are `Send` on native targets and `?Send` on wasm32, matching
//! [`agents::Llm`] (see [`agents::MaybeSendSync`]).

mod analysis;
mod article;
mod board;
pub mod build;
pub mod eval;
mod gateway;
mod maintain;
pub mod quality;
mod run;
mod site;
pub mod site_theme;
mod staged;
mod standup;
mod store;
mod structure;
mod tool_facts;
pub mod wordpress;

pub use agents::article_prompts::LlmProfile;
pub use analysis::{performance_score, PageNumbers, PerformanceContext};
pub use article::{
    article_context, article_schema, blog_categories, brief_entities, brief_ref_for, entity_facts,
    hero_shortlist, link_shortlist, related_titles, site_validator, site_validator_v2, slugify,
    used_hero_images, word_count, ArticleContext, SiteValidatorV2, ARTICLE_BLOCK_DOCS,
    ENTITY_FACTS, HERO_SHORTLIST, LINK_SHORTLIST, RELATED_TITLES,
};
pub use board::{
    workstream_ref_for, BoardContext, BrokenPage, SiteHealth, StalePage, Underperforming,
    UntranslatedPage, PLAN_REPAIRS,
};
pub use build::{interior_brief, OnDesk, RoomPlan, RoomPlanItem, ROOM_PLAN_KIND};
#[cfg(not(target_arch = "wasm32"))]
pub use gateway::GithubGateway;
pub use gateway::{
    Attribution, AuditFn, AuditHook, DeployState, DraftPr, FakeGateway, FakePr, FakeSite, Gateway,
    GatewayError, ModelsPut, PageFile, Redeploy, ThemePr, VisualFn, VisualHook,
};
pub use run::{CancelToken, Orchestrator, OrchestratorError, SiteBinding};
pub use site::{
    ConfigSource, SeoSuffixSource, SiteKnowledge, STYLE_GUIDE_PATH, WRITER_PROMPT_PATH,
};
pub use site_theme::{theme_branch, SiteThemeRecord, TaskOutcome, SITE_THEME_KIND};
pub use staged::{
    measured_checks, send_back_issues, stage_hash, JOB_REPAIRS, REVIEW_SINGLE_TOKENS,
    SECTION_REPAIRS,
};
pub use standup::{
    context_pack, ContextPack, InFlight, StandupContext, Wip, CONTEXT_PACK_TOKENS, PITCH_REPAIRS,
    TOPIC_OVERLAP,
};
pub use store::{
    ArtifactRecord, BriefRecord, MemStore, StageRow, Store, StoreError, StoredParts, StoredSection,
    PLAN_POSTS_PER_ITEM, POST_TYPES,
};
pub use structure::{structure_brief, Proposal, STRUCTURE_KINDS};

use agents::MaybeSendSync;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The jobs of the MVP article loop.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum JobKind {
    Standup,
    Draft,
    Review,
    Publish,
    /// The weekly editorial board (ADR-0069).
    Board,
    /// The data scientist's follow-up of a published item (ADR-0071).
    Performance,
    /// The data scientist's weekly KPI report (ADR-0071).
    KpiReport,
    /// Promotion copy for a page that went live (ADR-0073).
    Promotion,
    /// The Information Architect's blueprint proposal: the Draft of a
    /// `Structure` item (ADR-0072, FEAT-095).
    Architect,
    /// The Web Developer's tool graph: the Draft of a `Tool` item.
    ToolBuild,
    /// The theme from the blueprint: the Draft of a `Theme` item (FEAT-094;
    /// not built: it fails loudly).
    ThemeCode,
    /// One run of an installed tool (FEAT-091; not run by the orchestrator
    /// yet: it fails loudly).
    ToolRun,
    /// The office designer's room plan: the Draft of an `Interior` item
    /// (ADR-0087 decision 6, FEAT-084; [`crate::build`]).
    InteriorDesign,
    /// The construction of an approved room plan: the sim places the items;
    /// the job reports the build.
    Construct,
    /// The web designer's theme from a design version: the Draft of a
    /// `SiteTheme` item (ADR-0093, FEAT-115; [`crate::site_theme`]). Its
    /// `brief_ref` is the design version.
    SiteTheme,
}

/// Someone taking part in a job, as the sim knows them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StaffRef {
    /// Sim id, e.g. "staff-1".
    pub id: String,
    /// Persona catalog slug, e.g. "giulia".
    pub persona: String,
    /// Kebab-case role, e.g. "writer", "editor", "editor-in-chief".
    pub role: String,
}

/// One `Effect::RequestJob` from the sim, resolved to names.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobRequest {
    /// Company id (opaque to the orchestrator; used to key the store).
    pub company_id: String,
    pub job_id: u64,
    pub kind: JobKind,
    /// Sim project id, e.g. "project-1".
    pub project: String,
    /// Sim work item id (absent for standups).
    pub work_item: Option<String>,
    pub brief_ref: Option<u64>,
    /// 0 for the first draft; n for the nth revision (and the review of it).
    pub revision: u8,
    pub staff: Vec<StaffRef>,
    /// The meeting a standup runs (`meeting-3`, the sim's
    /// `Effect::RequestJob.meeting`): its turns become the meeting's
    /// `Utterance`s in the browser (the `turn` progress event carries it).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub meeting: Option<String>,
    /// What the host knows that the sim's request does not carry: for a
    /// standup, [`StandupContext`] (work in progress, items in flight, the
    /// wall-clock date, measured throughput). `null` without.
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub context: Value,
    /// Publish jobs: who approved the publish at the CEO's gate (ADR-0059),
    /// as the `Approved-by` of the squash commit. Never from the sim (its
    /// effects carry no names): the host fills it in at job time from the
    /// answered `PublishApproval` ticket and the signed-in CEO
    /// (`apps/game/src/orchestration/approver.ts`). Absent when nobody
    /// approved (an autonomous policy) or the host does not know.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approved_by: Option<String>,
}

/// What a finished job reports back to the sim.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Digest {
    pub ok: bool,
    pub score: u8,
    pub words: u32,
    pub qa_defects: u16,
    /// Commit sha of the artifact (hex), if any.
    pub artifact_sha: Option<String>,
    /// Review jobs: the editor asked for changes (the sim's `JobDigest::changes_requested`): an
    /// editor's "no" binds at any score. Left out of the JSON when false.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub changes_requested: bool,
}

impl Digest {
    /// The digest of an editor's review, the article's and a refresh's alike. A rejection or a
    /// high risk is not ok: the sim blocks the item and asks the CEO. "Needs changes" binds at
    /// any score (`changes_requested`); the sim holds the score to the company's quality bar.
    pub fn of_review(
        decision: agents::pipeline::ReviewDecision,
        high_risk: bool,
        score: u8,
        words: u32,
        issues: usize,
    ) -> Digest {
        use agents::pipeline::ReviewDecision;
        Digest {
            ok: !high_risk && decision != ReviewDecision::Reject,
            score,
            words,
            qa_defects: u16::try_from(issues).unwrap_or(u16::MAX),
            artifact_sha: None,
            changes_requested: decision == ReviewDecision::NeedsChanges,
        }
    }
}

/// A brief agreed in a standup, as the sim needs it to create a work item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BriefOut {
    pub brief_ref: u64,
    pub writer: String,
    pub editor: String,
}

/// Alias used by the sim-side contract (docs/mvp.md).
pub type BriefStub = BriefOut;

/// Why a job failed (`ServerCommand::JobFailed`; the names are the sim's
/// `JobFailure`, which also accepts the kebab-case slugs). The executor's
/// error text stays outside the sim.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum JobFailure {
    Model,
    InvalidOutput,
    /// The closed world has no media for the job (rule 5): an empty hero
    /// shortlist.
    NeedsMedia,
    NeedsPage,
    Timeout,
    Cancelled,
    Infrastructure,
    /// The release's QA stage blocks it (ADR-0094).
    QualityGate,
}

/// What a job reports; each becomes a `ServerCommand` for the sim.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Outcome {
    MeetingOutcome {
        job_id: u64,
        briefs: Vec<BriefOut>,
    },
    JobCompleted {
        job_id: u64,
        digest: Digest,
    },
    /// The job cannot finish; the sim blocks the item with the ticket the
    /// reason calls for (`NeedsMedia`, `NeedsPage`, else `Escalation`).
    JobFailed {
        job_id: u64,
        reason: JobFailure,
    },
    DeployLanded {
        work_item: String,
    },
    /// The editorial board's plan (ADR-0069): `workstreams` are store refs
    /// whose titles are plan text under `workstream:<ref>`; items name them
    /// by index.
    BoardOutcome {
        job_id: u64,
        workstreams: Vec<u64>,
        items: Vec<PlannedOut>,
    },
    /// The office designer's room plan as the sim's placements (ADR-0087
    /// decision 6): numbers only, before the job's `JobCompleted`.
    InteriorPlan {
        job_id: u64,
        items: Vec<PlannedItemOut>,
    },
    /// The QA stage's digest of a site theme's release (ADR-0094): numbers only, before the
    /// job's `JobCompleted` or `JobFailed`.
    SiteQuality {
        job_id: u64,
        quality: QualityOut,
    },
}

/// The sim's `SiteQualityDigest` (same field names): a QA report's digest as numbers.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct QualityOut {
    pub standard: u16,
    pub pages: u32,
    pub audits: u32,
    pub findings: u32,
    pub exceptions: u32,
    pub classes: u16,
    pub passed: bool,
    pub layout: u16,
    pub links: u16,
    pub media: u16,
    pub accessibility: u16,
    pub seo: u16,
    pub content: u16,
    pub design: u16,
    pub performance: u16,
}

impl From<&site_quality::QaDigest> for QualityOut {
    fn from(d: &site_quality::QaDigest) -> QualityOut {
        let s = &d.scores;
        QualityOut {
            standard: d.standard,
            pages: d.pages,
            audits: d.audits,
            findings: d.findings,
            exceptions: d.exceptions,
            classes: d.classes,
            passed: d.passed,
            layout: s.layout,
            links: s.links,
            media: s.media,
            accessibility: s.accessibility,
            seo: s.seo,
            content: s.content,
            design: s.design,
            performance: s.performance,
        }
    }
}

/// One item of a room plan in the sim's `PlannedEquipment` shape:
/// `{"kind": "Desk", "at": {"Floor": {"pos": {"x": 31500, "z": 9250}, "rot": 1}}}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlannedItemOut {
    /// The sim's `EquipmentKind` variant name.
    pub kind: String,
    pub at: PlannedAtOut,
}

/// Where a planned item goes (the sim's `PlannedAt`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum PlannedAtOut {
    Floor {
        pos: PosOut,
        rot: u8,
    },
    /// On the desk at this index of the same plan.
    OnPlanned(u16),
    /// On a desk already in the room (`equip-3`).
    OnDesk(String),
}

/// A floor position, millimetres.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PosOut {
    pub x: i32,
    pub z: i32,
}

fn article_kind() -> String {
    "Article".into()
}

/// One item the board planned, in the sim's `PlannedStub` field names (its
/// `kind` defaults to an article; `priority` is the sim's variant name).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlannedOut {
    /// `Article`, `Refresh` or `Fix` (the sim's `WorkItemKind`, ADR-0070).
    #[serde(default = "article_kind")]
    pub kind: String,
    pub brief_ref: u64,
    /// Who reviews and owns it (a staff id); the writer is the sim's choice.
    pub editor: String,
    pub priority: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workstream: Option<u8>,
    pub start_offset: u8,
    pub publish_offset: u8,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub depends_on: Vec<u8>,
}

/// Where a stage is ([`ProgressEvent::state`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProgressState {
    /// The stage (or the job, `stage: "job"`) began.
    Started,
    /// Finished; `detail` says what came out.
    Done,
    /// Taken from the stage store: no model call.
    Reused,
    Failed,
}

/// What a job is doing, as counts (ADR-0058 decision 8: "writing section 3
/// of 5", never a percentage).
///
/// `stage` is `job` for the job as a whole, else one of `context`,
/// `outline`, `section` (index 0 is the intro, 1…`total` the body
/// sections), `closing`, `fix`, `retitle`, `revise`, `review`,
/// `review_section`, `review_summary` or `commit`; a standup's are
/// `opening`, `pitch` (1…`total`, one per free writer) and `commission`.
/// `index`/`total` count within the stage. `detail` carries what an
/// activity record keeps: words, repairs, errors, score, PR, branch, sha.
///
/// `turn` is not a stage but a meeting turn just written to the transcript
/// (`TurnFinished`, ADR-0062 decision 8): `state` is `done`, `staff` the
/// speaker, `index` the transcript seq and `detail`
/// `{seq, speaker, chars, meeting}`. The browser turns it into an
/// `Utterance` command; the text stays in the store.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProgressEvent {
    pub job_id: u64,
    pub kind: JobKind,
    pub revision: u8,
    pub work_item: Option<String>,
    /// Sim id of who does the stage.
    pub staff: Option<String>,
    pub persona: Option<String>,
    pub role: Option<String>,
    pub stage: String,
    pub index: u32,
    pub total: u32,
    pub state: ProgressState,
    #[serde(default)]
    pub detail: Value,
}

/// Hears [`ProgressEvent`]s ([`Orchestrator::with_progress`]).
pub trait Progress: MaybeSendSync {
    fn report(&self, event: &ProgressEvent);
}

impl<F: Fn(&ProgressEvent) + MaybeSendSync> Progress for F {
    fn report(&self, event: &ProgressEvent) {
        self(event)
    }
}
