//! Canned worlds and scripts.
//!
//! [`demo_office`] is the cinqueterre.travel starting company
//! (docs/game-design/organization.md §10): the player is the CEO (not a
//! `Staff` entity, but with an office), plus 13 people in seven departments
//! and one active project, `cinqueterre-travel`.
//!
//! The building is one floor on a 24×16 m lot, entrance on the south side:
//!
//! ```text
//!   x: 0       8     12    16    20    24
//! z 0 ┌───────┬─────┬─────┬─────┬─────┐
//!     │Newsrm │Edit.│Kitch│ CEO │Finan│  north row (windows north;
//!     │3 desks│ off.│ en  │ off.│ ce  │  newsroom west, finance east)
//!     │+3 spar│     │     │Paolo│Elena│
//!   6 ├───────┴─────┴─────┴─────┴─────┤  corridor (z 6..8)
//!   8 ├─────┬────┬──┬─────┬───┬──────┤
//!     │Meet-│Pho-│  │Stra-│De-│ SEO  │  south row (windows south;
//!     │ ing │ to │co│tegy │sig│ lab  │  meeting west, SEO east)
//!     │room │stu-│rr│room │ n │──────┤
//!     │     │dio │  │     │   │Server│  server room opens into the SEO lab
//!  16 └─────┴────┴▲─┴─────┴───┴──────┘
//!                 entrance (10,15) south
//! ```
//!
//! Room choices: the CFO works in a new `finance-office` kind; Strategy has
//! its own `strategy-room` kind (strategist and data-scientist desks around a
//! planning table), which also serves as the second meeting room when two
//! project standups overlap. The CEO office has the Secretary's desk (the
//! front door of the Inbox) and no desk for the CEO, who is the player.
//!
//! cinqueterre.travel starts as a legacy publication at company level 3
//! (rooms-and-progression.md); its building predates the progression gates,
//! so the scenario builds at level 4 (design studio) and then sets level 3.
//!
//! The demo is built through [`World::apply`] (construction and staffing are
//! validated and booked); only people ([`World::add_staff`]) and the imported
//! project ([`World::add_project`]) are inserted directly.

use crate::building::{Building, Door, Entrance, RoomKind, Window};
use crate::clock::{hm, SimConfig};
use crate::commands::{
    AutonomyPolicy, Command, DemolishTarget, Input, JobDigest, JobFailure, OvertimePolicy,
    Placement, Policy, ServerCommand, SiteSignals,
};
use crate::economy::{BuildMode, Company};
use crate::equipment::EquipmentKind;
use crate::geom::{PosMm, Side, Tile, TileRect};
use crate::ids::{
    CandidateId, EquipId, MeetingId, ObjectId, ProjectId, RoomId, StaffId, TicketId, TownItemId,
    WorkItemId,
};
use crate::inbox::{DelegationPolicy, FollowUpTopic, SecretaryTaskKind, TicketOption};
use crate::objects::{Mount, ObjectSummary};
use crate::plan::{BriefStub, PlannedStub, WorkItemKind, WorkPriority};
use crate::projects::ProjectStatus;
use crate::staff::{persona, persona_by_key, Schedule, Station, Traits, PERSONAS};
use crate::town::TownKind;
use crate::world::World;

/// Starting cash of the cinqueterre.travel company before construction,
/// cents (€300 000).
pub const DEMO_START_CASH: i64 = 30_000_000;
/// Company level of the demo: a legacy publication (level 3).
pub const DEMO_LEVEL: u8 = 3;
/// Monthly budget of the cinqueterre.travel project, cents (€80 000; the
/// team costs about €71 000 a month with overtime and its share of rent and
/// upkeep).
pub const DEMO_BUDGET_CENTS: i64 = 8_000_000;
/// The demo's project.
pub const DEMO_PROJECT: ProjectId = ProjectId(1);

/// Steps the golden determinism test runs.
pub const GOLDEN_STEPS: u64 = 50_000;
/// Seed of the golden determinism test.
pub const GOLDEN_SEED: u64 = 42;

/// `(persona slug, room kind, desk position, rotation, (arrive, leave,
/// lunch), traits, allocation % on cinqueterre.travel)`
type DemoPerson = (&'static str, PosMm, u8, (u16, u16, u16), Traits, u8);

fn t(
    rigor: u16,
    speed: u16,
    creativity: u16,
    sociability: u16,
    resilience: u16,
    ambition: u16,
) -> Traits {
    Traits {
        rigor,
        speed,
        creativity,
        sociability,
        resilience,
        ambition,
    }
}

/// The staff in persona-id order (so `staff-N` plays persona `N`).
fn demo_people() -> [DemoPerson; 13] {
    [
        (
            "giulia",
            PosMm::new(1_500, 1_500),
            0,
            (hm(8, 45), hm(18, 30), hm(12, 30)),
            t(650, 550, 850, 750, 600, 600),
            100,
        ),
        (
            "isabella",
            PosMm::new(4_000, 1_500),
            0,
            (hm(8, 10), hm(18, 0), hm(12, 30)),
            t(600, 750, 800, 700, 650, 700),
            100,
        ),
        (
            "lorenzo",
            PosMm::new(6_500, 1_500),
            0,
            (hm(8, 40), hm(17, 30), hm(12, 45)),
            t(850, 450, 700, 500, 600, 500),
            100,
        ),
        (
            "sophia",
            PosMm::new(9_000, 2_000),
            0,
            (hm(8, 30), hm(19, 30), hm(13, 0)),
            t(700, 600, 600, 800, 700, 650),
            100,
        ),
        (
            "marco",
            PosMm::new(11_000, 2_000),
            0,
            (hm(8, 0), hm(23, 15), hm(13, 0)),
            t(900, 600, 500, 550, 800, 750),
            100,
        ),
        (
            "francesca",
            PosMm::new(8_000, 9_500),
            0,
            (hm(8, 35), hm(18, 0), hm(12, 30)),
            t(650, 600, 900, 650, 600, 600),
            100,
        ),
        (
            "elena",
            PosMm::new(21_500, 2_000),
            0,
            (hm(8, 20), hm(18, 0), hm(12, 30)),
            t(950, 650, 450, 550, 800, 700),
            0,
        ),
        (
            "paolo",
            PosMm::new(17_000, 4_000),
            0,
            (hm(8, 10), hm(17, 30), hm(12, 15)),
            t(850, 750, 450, 850, 700, 450),
            0,
        ),
        (
            "chiara",
            PosMm::new(13_000, 9_500),
            0,
            (hm(8, 30), hm(18, 0), hm(12, 45)),
            t(750, 600, 850, 700, 650, 750),
            0,
        ),
        (
            "luca",
            PosMm::new(17_500, 9_500),
            0,
            (hm(8, 50), hm(18, 30), hm(13, 0)),
            t(750, 700, 700, 500, 650, 650),
            100,
        ),
        (
            "davide",
            PosMm::new(21_500, 13_500),
            0,
            (hm(8, 25), hm(17, 30), hm(12, 30)),
            t(900, 650, 450, 400, 800, 550),
            100,
        ),
        (
            "alessia",
            PosMm::new(21_500, 9_500),
            0,
            (hm(8, 45), hm(18, 0), hm(12, 30)),
            t(700, 700, 650, 750, 600, 700),
            100,
        ),
        (
            "matteo",
            PosMm::new(15_000, 9_500),
            0,
            (hm(8, 40), hm(18, 0), hm(13, 0)),
            t(950, 600, 600, 450, 700, 650),
            0,
        ),
    ]
}

/// Spare newsroom desks for hires.
const SPARE_DESKS: [PosMm; 3] = [
    PosMm::new(1_500, 4_000),
    PosMm::new(4_000, 4_000),
    PosMm::new(6_500, 4_000),
];

fn window(side: Side, at_mm: i32, width_mm: i32) -> Window {
    Window {
        side,
        at_mm,
        width_mm,
    }
}

fn door(side: Side, at: i32) -> Door {
    Door { side, at }
}

/// `(kind, rect, doors, windows)` of every room, in build order.
fn demo_rooms() -> Vec<(RoomKind, TileRect, Vec<Door>, Vec<Window>)> {
    use Side::*;
    vec![
        (
            RoomKind::Newsroom,
            TileRect::new(0, 0, 8, 6),
            vec![door(South, 3)],
            vec![
                window(North, 1_000, 2_500),
                window(North, 4_500, 2_500),
                window(West, 1_500, 3_000),
            ],
        ),
        (
            RoomKind::EditorOffice,
            TileRect::new(8, 0, 4, 6),
            vec![door(South, 1)],
            vec![window(North, 1_000, 2_000)],
        ),
        (
            RoomKind::Kitchen,
            TileRect::new(12, 0, 4, 6),
            vec![door(South, 1)],
            vec![window(North, 1_000, 2_000)],
        ),
        (
            RoomKind::CeoOffice,
            TileRect::new(16, 0, 4, 6),
            vec![door(South, 1)],
            vec![window(North, 1_000, 2_000)],
        ),
        (
            RoomKind::FinanceOffice,
            TileRect::new(20, 0, 4, 6),
            vec![door(South, 1)],
            vec![window(North, 1_000, 2_000), window(East, 1_500, 3_000)],
        ),
        (
            RoomKind::MeetingRoom,
            TileRect::new(0, 8, 6, 8),
            vec![door(North, 3)],
            vec![window(West, 2_000, 3_000), window(South, 1_500, 3_000)],
        ),
        (
            RoomKind::PhotoStudio,
            TileRect::new(6, 8, 4, 8),
            vec![door(North, 2)],
            vec![window(South, 1_000, 2_000)],
        ),
        (
            RoomKind::StrategyRoom,
            TileRect::new(12, 8, 4, 8),
            vec![door(North, 1), door(West, 2)],
            vec![window(South, 1_000, 2_000)],
        ),
        (
            RoomKind::DesignStudio,
            TileRect::new(16, 8, 3, 8),
            vec![door(North, 1)],
            vec![window(South, 500, 2_000)],
        ),
        (
            RoomKind::SeoLab,
            TileRect::new(19, 8, 5, 4),
            vec![door(North, 2)],
            vec![window(East, 1_000, 2_000)],
        ),
        (
            RoomKind::ServerRoom,
            TileRect::new(19, 12, 5, 4),
            vec![door(North, 2)],
            vec![],
        ),
    ]
}

/// Props: `(kind, position)`.
fn demo_props() -> [(EquipmentKind, PosMm); 8] {
    [
        (EquipmentKind::CoffeeMachine, PosMm::new(15_300, 700)),
        (EquipmentKind::Plant, PosMm::new(19_400, 600)),
        (EquipmentKind::ArchiveShelf, PosMm::new(16_800, 800)),
        (EquipmentKind::Plant, PosMm::new(23_400, 5_400)),
        // On the meeting room's north wall, west of its door (x 3 to 4 m) and its 1 m clear zone.
        (EquipmentKind::Whiteboard, PosMm::new(1_500, 8_600)),
        (EquipmentKind::CameraRig, PosMm::new(8_000, 13_500)),
        (EquipmentKind::Whiteboard, PosMm::new(14_000, 15_300)),
        (EquipmentKind::MoodBoardWall, PosMm::new(17_500, 14_500)),
    ]
}

/// Scenario names accepted by [`scenario`].
pub const SCENARIOS: [&str; 4] = ["cinqueterre", "demo", "designer", "empty"];

/// A world by scenario name: `"cinqueterre"` (alias `"demo"`) is the
/// cinqueterre.travel starting company ([`demo_office`], 13 people,
/// staff-1..staff-13); `"designer"` is that company with an office designer
/// on the staff (staff-14, [`hire_office_designer`], ADR-0087 decision 6);
/// `"empty"` is an empty company on the default lot.
pub fn scenario(name: &str, seed: u64) -> Option<World> {
    scenario_with_mode(name, seed, BuildMode::Economic)
}

/// [`scenario`], founded in a build mode (ADR-0087 decision 3). A sandbox
/// company also builds its starting office for free, so it starts with the
/// construction money an economic one spent; `Economic` is [`scenario`].
pub fn scenario_with_mode(name: &str, seed: u64, mode: BuildMode) -> Option<World> {
    match name {
        "cinqueterre" | "demo" => Some(demo_office_with_mode(seed, SimConfig::default(), mode)),
        "designer" => {
            let mut w = demo_office_with_mode(seed, SimConfig::default(), mode);
            hire_office_designer(&mut w);
            Some(w)
        }
        "empty" => Some(World::with_parts(
            seed,
            SimConfig::default(),
            Building::default_lot(),
            Company::new(crate::world::DEFAULT_START_CASH, 1).with_build_mode(mode),
        )),
        _ => None,
    }
}

/// Puts the catalogue's office designer (Ottavia, ADR-0087 decision 6) on
/// the staff at the lowest free desk, unstaffed on projects (the designer
/// works for the company). A scenario builder, like [`World::add_staff`].
pub fn hire_office_designer(w: &mut World) -> StaffId {
    let pid = PERSONAS
        .iter()
        .find(|p| p.role == crate::roles::Role::OfficeDesigner)
        .map(crate::personas::Persona::persona_id)
        .expect("the catalogue has an office designer");
    let p = persona(pid).expect("persona exists");
    let home = w.free_stations().first().copied();
    w.add_staff(
        pid,
        p.role,
        p.seniority,
        Traits::even(650),
        p.salary_cents_per_day(),
        p.role.base_schedule(),
        home,
    )
}

/// Puts the catalogue's web designer (Serena, ADR-0093, FEAT-115) on the
/// staff at the lowest free desk, unstaffed on projects (the designer works
/// for the site). A scenario builder, like [`hire_office_designer`].
pub fn hire_web_designer(w: &mut World) -> StaffId {
    let pid = PERSONAS
        .iter()
        .find(|p| p.role == crate::roles::Role::WebDesigner)
        .map(crate::personas::Persona::persona_id)
        .expect("the catalogue has a web designer");
    let p = persona(pid).expect("persona exists");
    let home = w.free_stations().first().copied();
    w.add_staff(
        pid,
        p.role,
        p.seniority,
        Traits::even(650),
        p.salary_cents_per_day(),
        p.role.base_schedule(),
        home,
    )
}

/// The demo office with the default clock (20 real minutes per day, 07:00 start).
pub fn demo_office(seed: u64) -> World {
    demo_office_with_config(seed, SimConfig::default())
}

/// The cinqueterre.travel starting company with a custom clock.
pub fn demo_office_with_config(seed: u64, config: SimConfig) -> World {
    demo_office_with_mode(seed, config, BuildMode::Economic)
}

/// The cinqueterre.travel starting company with a custom clock, founded in
/// a build mode.
pub fn demo_office_with_mode(seed: u64, config: SimConfig, mode: BuildMode) -> World {
    let building = Building::new(
        TileRect::new(0, 0, 24, 16),
        Entrance {
            tile: Tile::new(10, 15),
            side: Side::South,
        },
    );
    // Built at level 4 (design studio), then set to the legacy level 3.
    let mut w = World::with_parts(
        seed,
        config,
        building,
        Company::new(DEMO_START_CASH, 4).with_build_mode(mode),
    );
    let must = |w: &mut World, c: Command| {
        w.apply(c).expect("demo command is valid");
    };
    for (kind, rect, doors, windows) in demo_rooms() {
        must(
            &mut w,
            Command::PlaceRoom {
                kind,
                rect,
                floor: 0,
                doors,
                windows,
            },
        );
    }
    let desk_at = |w: &mut World, pos: PosMm, rot: u8, screen: EquipmentKind| -> EquipId {
        let desk = w.ids.peek_equip();
        must(
            w,
            Command::PlaceEquipment {
                kind: EquipmentKind::Desk,
                placement: Placement::Floor { pos, rot },
            },
        );
        for kind in [screen, EquipmentKind::DeskLamp] {
            must(
                w,
                Command::PlaceEquipment {
                    kind,
                    placement: Placement::OnDesk(desk),
                },
            );
        }
        desk
    };
    let project = w.add_project(
        "cinqueterre-travel",
        "cinqueterre.travel",
        "cinqueterre.travel",
        ProjectStatus::Active,
    );
    let mut staffed = Vec::new();
    for (key, pos, rot, (arrive, leave, lunch), traits, allocation) in demo_people() {
        let pid = persona_by_key(key).expect("demo persona exists");
        let p = persona(pid).expect("demo persona exists");
        let screen = if p.role == crate::roles::Role::WebDeveloper {
            EquipmentKind::ColorMonitor
        } else {
            EquipmentKind::Monitor
        };
        let desk = desk_at(&mut w, pos, rot, screen);
        let id = w.add_staff(
            pid,
            p.role,
            p.seniority,
            traits,
            p.salary_cents_per_day(),
            Schedule::new(arrive, leave, lunch),
            Some(Station::Desk(desk)),
        );
        if allocation > 0 {
            staffed.push((id, allocation));
        }
    }
    for pos in SPARE_DESKS {
        desk_at(&mut w, pos, 0, EquipmentKind::Monitor);
    }
    for (kind, pos) in demo_props() {
        must(
            &mut w,
            Command::PlaceEquipment {
                kind,
                placement: Placement::Floor { pos, rot: 0 },
            },
        );
    }
    for (staff, allocation_pct) in staffed {
        must(
            &mut w,
            Command::AssignToProject {
                staff,
                project,
                allocation_pct,
            },
        );
    }
    let sophia = StaffId(4);
    must(
        &mut w,
        Command::SetProjectLead {
            project,
            staff: sophia,
        },
    );
    must(
        &mut w,
        Command::SetProjectBudget {
            project,
            monthly_cents: DEMO_BUDGET_CENTS,
        },
    );
    must(
        &mut w,
        Command::SetDelegation {
            policy: DelegationPolicy::Low,
        },
    );
    w.company.level = DEMO_LEVEL;
    // Shortlist without the people already on staff.
    w.refresh_candidates();
    w
}

/// The fixed command log of the golden determinism test, as
/// `(step, input)`. Each entry is enqueued at `(step, 0)`.
///
/// Covers: budgets, buying land, building an archive with a shelf, hiring
/// (CFO affordability ticket, auto-answered under Low delegation), staffing
/// the hire, praise, promotion, a salary change, proposing a second project,
/// delegated tasks (draft reply, meeting, follow-up), standup utterances,
/// the job contract (a standup outcome with two briefs, drafts, a passing
/// and a failing review, a revision), the publish gate (ADR-0059: an
/// approval answered `Publish`, a failed deploy retried and landed, an
/// approval under `ApproveMajor` deferred, re-raised at 08:30 and sent
/// back), failures (a failed standup retried, a draft without media, a
/// draft that timed out, standups nobody answered),
/// site and analytics signals, overtime policy changes, firing the
/// photographer mid-shift (missing-role ticket) and answering it, activating
/// the second project and splitting a writer across both, placing and
/// removing a plant, demolishing the archive at night, rearranging the
/// office and the town (ADR-0087: a desk moved, a tree planted, a house
/// moved, a tree removed), a room commissioned from an office designer the
/// company does not have yet (it waits, with a missing-role ticket) and
/// widening the delegation.
pub fn golden_script() -> Vec<(u64, Input)> {
    let p = |c: Command| Input::Player(c);
    let s = |c: ServerCommand| Input::Server(c);
    let amalfi = ProjectId(2);
    vec![
        (
            100,
            p(Command::SetProjectBudget {
                project: DEMO_PROJECT,
                monthly_cents: 8_500_000,
            }),
        ),
        (
            200,
            p(Command::BuyFloorSpace {
                side: Side::East,
                tiles: 4,
            }),
        ),
        (
            300,
            p(Command::PlaceRoom {
                kind: RoomKind::Archive,
                rect: TileRect::new(24, 4, 4, 4),
                floor: 0,
                doors: vec![Door {
                    side: Side::West,
                    at: 2,
                }],
                windows: vec![Window {
                    side: Side::East,
                    at_mm: 1_000,
                    width_mm: 2_000,
                }],
            }),
        ),
        (
            400,
            p(Command::PlaceEquipment {
                kind: EquipmentKind::ArchiveShelf,
                placement: Placement::Floor {
                    pos: PosMm::new(26_000, 6_000),
                    rot: 0,
                },
            }),
        ),
        (
            500,
            p(Command::Hire {
                candidate: CandidateId(6),
            }),
        ),
        (
            600,
            p(Command::AssignToProject {
                staff: StaffId(14),
                project: DEMO_PROJECT,
                allocation_pct: 50,
            }),
        ),
        (700, p(Command::Praise { staff: StaffId(1) })),
        (800, p(Command::Promote { staff: StaffId(12) })),
        (
            900,
            p(Command::SetSalary {
                staff: StaffId(8),
                cents_per_day: 12_000,
            }),
        ),
        (
            1_000,
            p(Command::CreateProject {
                slug: "amalfi-dispatch".into(),
                name: "Amalfi Dispatch".into(),
                domain: "amalfi.travel".into(),
            }),
        ),
        (
            1_100,
            p(Command::Delegate {
                task: SecretaryTaskKind::DraftReply {
                    ticket: TicketId(2),
                },
            }),
        ),
        (
            1_200,
            p(Command::Delegate {
                task: SecretaryTaskKind::ScheduleMeeting {
                    attendees: vec![StaffId(1), StaffId(2), StaffId(3)],
                    project: Some(DEMO_PROJECT),
                },
            }),
        ),
        (
            1_300,
            p(Command::Delegate {
                task: SecretaryTaskKind::FollowUp {
                    staff: StaffId(3),
                    topic: FollowUpTopic::Morale,
                },
            }),
        ),
        // day 1, 09:12: standup turns
        (
            13_100,
            s(ServerCommand::Utterance {
                meeting: MeetingId(4),
                seq: 0,
                speaker: StaffId(4),
                chars: 140,
            }),
        ),
        (
            13_140,
            s(ServerCommand::Utterance {
                meeting: MeetingId(4),
                seq: 1,
                speaker: StaffId(9),
                chars: 80,
            }),
        ),
        // day 1, 09:20: the standup (job 2) agrees two briefs: work items 1
        // (Giulia → Marco) and 2 (Lorenzo → Sophia), draft jobs 3 and 4
        (
            13_200,
            s(ServerCommand::MeetingOutcome {
                job_id: 2,
                briefs: vec![
                    BriefStub {
                        kind: WorkItemKind::Article,
                        writer: StaffId(1),
                        editor: StaffId(5),
                        brief_ref: 501,
                    },
                    BriefStub {
                        kind: WorkItemKind::Article,
                        writer: StaffId(3),
                        editor: StaffId(4),
                        brief_ref: 502,
                    },
                ],
            }),
        ),
        (13_300, s(job_done(3, true, 0))),
        (13_310, s(job_done(4, true, 0))),
        // drafts done at 14_200: reviews 5 and 6; item 1 scores 8, item 2 4
        (14_300, s(job_done(5, true, 8))),
        (14_310, s(job_done(6, true, 4))),
        // reviews done at 14_700. Item 1 passed: under ApproveAll it is
        // parked with a PublishApproval ticket (4) and no Publish job. Item 2
        // failed: redraft job 7.
        // The CEO says yes: publish job 8.
        (
            14_750,
            p(Command::AnswerTicket {
                ticket: TicketId(4),
                option: TicketOption::Publish,
            }),
        ),
        (14_800, s(job_done(7, true, 0))),
        (14_900, s(job_done(8, true, 0))),
        // day 1, 11:00: the CEO approves the proposal directly
        (
            15_000,
            p(Command::SetProjectStatus {
                project: amalfi,
                status: ProjectStatus::Active,
            }),
        ),
        // item 1 merged at 14_901, but its deploy fails: blocked, ticket 10.
        // Retry: publish job 9, merged again at 15_326.
        (
            15_100,
            s(ServerCommand::DeployFailed {
                work_item: WorkItemId(1),
            }),
        ),
        (
            15_200,
            p(Command::AnswerTicket {
                ticket: TicketId(10),
                option: TicketOption::Retry,
            }),
        ),
        (15_300, s(job_done(9, true, 0))),
        // this time the deploy lands
        (
            15_500,
            s(ServerCommand::DeployLanded {
                work_item: WorkItemId(1),
            }),
        ),
        // item 2's redraft is done at 15_700: review job 10. Under
        // ApproveMajor a 9 would publish a first draft unasked, but this is
        // revision 1: parked at 16_200 with ticket 11, which the CEO defers.
        (
            15_750,
            p(Command::SetPolicy(Policy::Autonomy(
                AutonomyPolicy::ApproveMajor,
            ))),
        ),
        (15_800, s(job_done(10, true, 9))),
        (
            16_300,
            p(Command::AnswerTicket {
                ticket: TicketId(11),
                option: TicketOption::Defer,
            }),
        ),
        // day 1, 23:00
        (
            20_000,
            p(Command::SetPolicy(Policy::Overtime(OvertimePolicy::Crunch))),
        ),
        // day 2, 07:00
        (
            24_000,
            s(ServerCommand::SiteSignals(SiteSignals {
                live_pages: 61,
                languages: 4,
                broken_links: 3,
                media_count: 338,
                lighthouse_performance: 91,
                lighthouse_accessibility: 96,
                lighthouse_seo: 100,
            })),
        ),
        (
            24_100,
            s(ServerCommand::AnalyticsSignals {
                project: DEMO_PROJECT,
                day: 1,
                sessions: 1_840,
                visitors: 1_420,
                pageviews: 4_610,
                engagement_pm: 640,
                top_pages_digest: 0x5eed_cafe,
            }),
        ),
        // day 2, 08:30 (24_750): item 2 is still parked, so a fresh
        // PublishApproval ticket (12) is raised.
        // day 2, 09:00: the standup (job 11) fails: the meeting ends, ticket
        // 13. Retry: a standup from 09:12 (job 12), which agrees one brief:
        // work item 3 (Isabella → Marco), draft job 13.
        (
            25_050,
            s(ServerCommand::JobFailed {
                job_id: 11,
                reason: JobFailure::Infrastructure,
            }),
        ),
        (
            25_100,
            p(Command::AnswerTicket {
                ticket: TicketId(13),
                option: TicketOption::Retry,
            }),
        ),
        (
            25_150,
            s(ServerCommand::MeetingOutcome {
                job_id: 12,
                briefs: vec![BriefStub {
                    kind: WorkItemKind::Article,
                    writer: StaffId(2),
                    editor: StaffId(5),
                    brief_ref: 503,
                }],
            }),
        ),
        // the CEO sends item 2 back: revision 2, draft job 14
        (
            25_200,
            p(Command::AnswerTicket {
                ticket: TicketId(12),
                option: TicketOption::SendBack,
            }),
        ),
        // item 3 has no media: blocked with a NeedsMedia ticket (14), killed
        // by default two days later. Item 2's draft times out: blocked with
        // its first Escalation (15), retried by default a day later (37_400).
        (
            25_300,
            s(ServerCommand::JobFailed {
                job_id: 13,
                reason: JobFailure::NeedsMedia,
            }),
        ),
        (
            25_400,
            s(ServerCommand::JobFailed {
                job_id: 14,
                reason: JobFailure::Timeout,
            }),
        ),
        // day 2, 19:00
        (
            30_000,
            p(Command::SetPolicy(Policy::Overtime(OvertimePolicy::Allow))),
        ),
        // day 3, 10:00: Francesca (the only photographer) walks out mid-shift
        (37_500, p(Command::Fire { staff: StaffId(6) })),
        (
            37_600,
            p(Command::AnswerTicket {
                ticket: TicketId(8),
                option: TicketOption::ArrangeHiring,
            }),
        ),
        (
            38_100,
            p(Command::AssignToProject {
                staff: StaffId(2),
                project: DEMO_PROJECT,
                allocation_pct: 60,
            }),
        ),
        (
            38_200,
            p(Command::AssignToProject {
                staff: StaffId(2),
                project: amalfi,
                allocation_pct: 40,
            }),
        ),
        (
            39_000,
            p(Command::PlaceEquipment {
                kind: EquipmentKind::Plant,
                placement: Placement::Floor {
                    pos: PosMm::new(12_600, 15_400),
                    rot: 0,
                },
            }),
        ),
        (
            40_000,
            p(Command::Demolish(DemolishTarget::Equipment(EquipId(75)))),
        ),
        // a player's own design in the archive (ADR-0065 §4): it goes with the room
        (
            45_900,
            p(Command::PlaceObject {
                design: "8d".repeat(32),
                pos: PosMm::new(27_000, 5_000),
                rot: 0,
                summary: golden_summary([8, 8], 56, 0, 0, 1_385),
            }),
        ),
        // day 4, 03:00: nobody in; the archive goes
        (
            46_000,
            p(Command::Demolish(DemolishTarget::Room(RoomId(12)))),
        ),
        // ...and the CEO rearranges (ADR-0087): a spare desk turned round
        // with its monitor and lamp, a tree planted, the Plan house moved
        // back, a tree past the row's west end cut down
        (
            46_050,
            p(Command::MoveEquipment {
                equipment: EquipId(62),
                placement: Placement::Floor {
                    pos: PosMm::new(6_500, 4_200),
                    rot: 2,
                },
            }),
        ),
        (
            46_100,
            p(Command::PlaceTownItem {
                kind: TownKind::Tree,
                pos: PosMm::new(-8_000, -10_000),
                rot: 1,
            }),
        ),
        (
            46_150,
            p(Command::MoveTownItem {
                item: TownItemId(1),
                pos: PosMm::new(3_000, -11_000),
                rot: 0,
            }),
        ),
        (
            46_200,
            p(Command::RemoveTownItem {
                item: TownItemId(14),
            }),
        ),
        // ...and furnishes the meeting room with designs of their own: a
        // table and a shelf; the shelf moves, the table goes again
        (
            46_250,
            p(Command::PlaceObject {
                design: "7a".repeat(32),
                pos: PosMm::new(1_500, 13_500),
                rot: 0,
                summary: golden_summary([24, 24], 30, 0, 0, 1_604),
            }),
        ),
        (
            46_300,
            p(Command::PlaceObject {
                design: "3c".repeat(32),
                pos: PosMm::new(5_000, 12_000),
                rot: 1,
                summary: golden_summary([18, 7], 78, 480, 0, 7_695),
            }),
        ),
        (
            46_350,
            p(Command::MoveObject {
                object: ObjectId(3),
                pos: PosMm::new(5_500, 14_000),
                rot: 1,
            }),
        ),
        (
            46_400,
            p(Command::RemoveObject {
                object: ObjectId(2),
            }),
        ),
        // ...and staff use what the bricks provide (ADR-0088): a spare desk
        // goes, a desk of the player's own design takes its place in the
        // meeting room, and three hires take the two spare desks and then
        // the object; a mug of the player's design takes a desk's lamp slot
        (
            46_420,
            p(Command::Demolish(DemolishTarget::Equipment(EquipId(32)))),
        ),
        (
            46_440,
            p(Command::PlaceObject {
                design: "d5".repeat(32),
                pos: PosMm::new(1_500, 12_000),
                rot: 1,
                summary: ObjectSummary {
                    workstation: true,
                    seat_at: Some([0, 750]),
                    screens: 1,
                    lights: 1,
                    ..golden_summary([24, 12], 34, 0, 0, 3_199)
                },
            }),
        ),
        (
            46_460,
            p(Command::Hire {
                candidate: CandidateId(18),
            }),
        ),
        (
            46_480,
            p(Command::Hire {
                candidate: CandidateId(19),
            }),
        ),
        (
            46_500,
            p(Command::Hire {
                candidate: CandidateId(20),
            }),
        ),
        (
            46_520,
            p(Command::Demolish(DemolishTarget::Equipment(EquipId(61)))),
        ),
        (
            46_540,
            p(Command::PlaceObjectOnDesk {
                design: "a9".repeat(32),
                desk: EquipId(59),
                summary: ObjectSummary {
                    mount: Mount::Surface,
                    ..golden_summary([4, 4], 12, 0, 0, 120)
                },
            }),
        ),
        // seats and ceiling designs of the player's own (ADR-0089,
        // ADR-0090): a bench seating three in the kitchen, after its table's
        // eight; a lamp hanging over the meeting room's whiteboard corner
        (
            46_560,
            p(Command::PlaceObject {
                design: "be".repeat(32),
                pos: PosMm::new(13_000, 1_000),
                rot: 0,
                summary: golden_summary([24, 8], 18, 0, 3, 900),
            }),
        ),
        (
            46_580,
            p(Command::PlaceObject {
                design: "1a".repeat(32),
                pos: PosMm::new(1_500, 9_500),
                rot: 0,
                summary: ObjectSummary {
                    mount: Mount::Ceiling,
                    lights: 1,
                    ..golden_summary([4, 4], 24, 0, 0, 600)
                },
            }),
        ),
        // day 3, 21:00: the editorial board is turned on (ADR-0069)
        (39_500, p(Command::SetPolicy(Policy::EditorialBoard(true)))),
        (
            48_000,
            p(Command::SetDelegation {
                policy: DelegationPolicy::LowAndMedium,
            }),
        ),
        // day 4, 10:00: the first editorial board (job 19) plans two items
        // for Marco under one workstream: item 4 starts now (draft job 20),
        // item 5 waits for item 4's publication
        (
            49_700,
            s(ServerCommand::BoardOutcome {
                job_id: 19,
                workstreams: vec![901],
                items: vec![
                    PlannedStub {
                        kind: WorkItemKind::Article,
                        brief_ref: 601,
                        editor: StaffId(5),
                        priority: WorkPriority::High,
                        workstream: Some(0),
                        start_offset: 0,
                        publish_offset: 3,
                        depends_on: vec![],
                    },
                    PlannedStub {
                        kind: WorkItemKind::Article,
                        brief_ref: 602,
                        editor: StaffId(5),
                        priority: WorkPriority::Normal,
                        workstream: Some(0),
                        start_offset: 1,
                        publish_offset: 5,
                        depends_on: vec![0],
                    },
                ],
            }),
        ),
        // ADR-0087 decision 6: the office designer is asked to furnish the
        // meeting room (item 6); nobody can, so it waits and the CEO is asked to hire
        (
            49_800,
            p(Command::CommissionInterior {
                room: RoomId(6),
                brief_ref: 701,
            }),
        ),
        // ADR-0093, FEAT-115: the site's first design arrives (item 7); the
        // company has no web designer, so the theme waits and the CEO is asked to hire
        (49_900, s(ServerCommand::DesignReceived { version: 1 })),
    ]
}

/// A floor design's summary for the golden script: `footprint` in studs,
/// `height` in plates, `storage` in stud², `seats`, `cost` in cents.
fn golden_summary(
    footprint: [u32; 2],
    height: u32,
    storage: u32,
    seats: u8,
    cost: u64,
) -> ObjectSummary {
    ObjectSummary {
        footprint,
        height,
        mount: Mount::Floor,
        seats,
        workstation: false,
        seat_at: None,
        lights: 0,
        storage,
        screens: 0,
        parts: u32::try_from(cost / 10).unwrap_or(1).max(1),
        cost,
    }
}

/// A successful job result with no artifact.
fn job_done(job_id: u64, ok: bool, score: u8) -> ServerCommand {
    ServerCommand::JobCompleted {
        job_id,
        digest: JobDigest {
            ok,
            score,
            words: 900,
            qa_defects: 0,
            changes_requested: false,
            artifact_sha: [0x5e; 16],
        },
    }
}

/// Result of each scripted input, with the step it was applied at.
pub type ScriptResults = Vec<(u64, Result<(), crate::Reject>)>;

/// Builds the demo office, enqueues [`golden_script`] and runs `steps` steps.
/// Returns the world and every queued input's result in order.
pub fn run_golden(steps: u64) -> (World, ScriptResults) {
    let mut w = demo_office(GOLDEN_SEED);
    for (step, input) in golden_script() {
        w.enqueue(step, 0, input).expect("script is ordered");
    }
    let mut results = Vec::new();
    for _ in 0..steps {
        let at = w.step;
        for (_, r) in w.step().applied {
            results.push((at, r));
        }
    }
    (w, results)
}
