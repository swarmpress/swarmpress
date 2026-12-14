//! site-standard v1 over fixtures: the clean site passes every rule; each failing fixture
//! breaks exactly its rule; each rule's mutation breaks exactly that rule; without the rule in
//! the standard its fixture passes (the rule, and nothing else, is what catches it); the same
//! facts give the same report bytes.

use std::collections::BTreeSet;

use serde::Deserialize;
use serde_json::Value;
use site_quality::facts::{Alternate, PageFacts, Request};
use site_quality::rules::EVALUATED;
use site_quality::{build, evaluate, route, Exception, Kind, Route, SiteFacts, Standard, Subject};

#[derive(Deserialize)]
struct Set {
    site: SiteFacts,
    pages: Vec<PageFacts>,
}

#[derive(Deserialize)]
struct Failing {
    rule: String,
    why: String,
    set: serde_json::Map<String, Value>,
}

fn clean_value() -> Value {
    serde_json::from_str(include_str!("fixtures/clean.json")).unwrap()
}

fn clean() -> Set {
    serde_json::from_value(clean_value()).unwrap()
}

fn failing() -> Vec<Failing> {
    serde_json::from_str(include_str!("fixtures/failing.json")).unwrap()
}

fn patched(f: &Failing) -> Set {
    let mut v = clean_value();
    for (pointer, value) in &f.set {
        if let Some(slot) = v.pointer_mut(pointer) {
            *slot = value.clone();
            continue;
        }
        let (parent, key) = pointer.rsplit_once('/').unwrap();
        v.pointer_mut(parent)
            .and_then(Value::as_object_mut)
            .unwrap_or_else(|| panic!("{}: no {parent} in the clean fixture", f.rule))
            .insert(key.to_string(), value.clone());
    }
    serde_json::from_value(v).unwrap()
}

fn rules_of(std: &Standard, s: &Set) -> BTreeSet<String> {
    evaluate(std, &s.site, &s.pages)
        .into_iter()
        .map(|f| f.rule)
        .collect()
}

fn one(rule: &str) -> BTreeSet<String> {
    BTreeSet::from([rule.to_string()])
}

#[test]
fn the_shipped_standard_parses_and_names_exactly_the_evaluated_rules() {
    let std = Standard::from_json(site_quality::standard::V1_JSON).expect("v1 parses");
    assert_eq!((std.id.as_str(), std.version), ("site-standard", 1));
    assert_eq!(std.widths, vec![1280, 390]);
    let det: BTreeSet<&str> = std
        .rules
        .iter()
        .filter(|r| r.kind == Kind::Deterministic)
        .map(|r| r.id.as_str())
        .collect();
    let evaluated: BTreeSet<&str> = EVALUATED.iter().copied().collect();
    assert!(det.is_subset(&evaluated));
    let current = Standard::current();
    let det_now: BTreeSet<&str> = current
        .rules
        .iter()
        .filter(|r| r.kind == Kind::Deterministic)
        .map(|r| r.id.as_str())
        .collect();
    assert_eq!(
        det_now, evaluated,
        "the current standard names every evaluated rule"
    );
    // Judged rules are listed and not enforced before their calibration.
    let judged: Vec<_> = std
        .rules
        .iter()
        .filter(|r| r.kind == Kind::Judged)
        .collect();
    assert!(judged.len() >= 3);
    assert!(judged.iter().all(|r| r.min_score.is_none()));
    assert_eq!(std.reference(), Standard::v1().reference());
    assert_eq!(std.reference().digest.len(), 64);
    // v2 is v1 with the changes it lists, and the current standard.
    let v2 = Standard::from_json(site_quality::standard::V2_JSON).expect("v2 parses");
    assert_eq!((v2.version, v2.changes.len()), (2, 2));
    assert_eq!(v2.rules.len(), std.rules.len());
    let _ = &v2;
    assert_ne!(v2.reference().digest, std.reference().digest);
    let v3 = Standard::from_json(site_quality::standard::V3_JSON).expect("v3 parses");
    assert_eq!((v3.version, v3.changes.len()), (3, 6));
    assert_eq!(v3.rules.len(), v2.rules.len() + 5);
    let v4 = Standard::from_json(site_quality::standard::V4_JSON).expect("v4 parses");
    assert_eq!((v4.version, v4.changes.len()), (4, 5));
    assert_eq!(v4.rules.len(), v3.rules.len() + 4);
    let v5 = Standard::from_json(site_quality::standard::V5_JSON).expect("v5 parses");
    assert_eq!((v5.version, v5.changes.len()), (5, 7));
    assert_eq!(v5.rules.len(), v4.rules.len() + 6);
    assert_eq!(Standard::v4(), v4);
    assert_eq!(Standard::current(), v5);
}

#[test]
fn v5_the_full_collection_under_a_listing_is_no_duplicate() {
    let v4 = Standard::v4();
    let v5 = Standard::current();
    let mut s = clean();
    // The listing features "Ferries"; the content's embedded collection holds every entry.
    s.pages[0].headings.push(site_quality::facts::Heading {
        level: 3,
        text: "Ferries".into(),
        listing: true,
        ..Default::default()
    });
    s.pages[0].headings[2].embed = true;
    assert_eq!(rules_of(&v4, &s), one("duplicate-entries"));
    assert!(rules_of(&v5, &s).is_empty());
    // A panel 16 px in is fine, 8 px is not; a story with its text passes.
    let mut s = clean();
    s.pages[0].panels.push(site_quality::facts::Panel {
        label: "div.ct-note".into(),
        w: 600,
        h: 200,
        inset: 16,
    });
    s.pages[0].page_type = "single".into();
    s.pages[0].body_words = Some(800);
    s.pages[0].ragged.push(site_quality::facts::Ragged {
        label: "div.ct-items".into(),
        items: 5,
        min: 1080,
        max: 1100,
    });
    s.pages[0].orders.push(site_quality::facts::Order {
        label: "ul.wp-block-post-template".into(),
        items: 9,
        late: 1,
        authored: false,
    });
    assert!(rules_of(&v5, &s).is_empty());
    s.pages[0].panels[0].inset = 8;
    assert_eq!(rules_of(&v5, &s), one("panel-inset"));
}

#[test]
fn v2_a_chip_row_is_no_frame_and_the_own_title_block_is_the_own_h1() {
    let v1 = Standard::v1();
    let v2 = Standard::current();
    let mut s = clean();
    // A card without a picture: its chip row left, 350 x 30.
    s.pages[1].frames[0].images = 0;
    s.pages[1].frames[0].loaded = 0;
    s.pages[1].frames[0].w = 350;
    s.pages[1].frames[0].h = 30;
    assert_eq!(rules_of(&v1, &s), one("empty-frame"));
    assert!(rules_of(&v2, &s).is_empty());
    // A story whose headline is not its SEO title: its post-title block is still its own h1.
    let mut s = clean();
    s.pages[2].hero = None;
    s.pages[2].headings[0].text = "Willkommen an der Küste".into();
    s.pages[2].headings[0].title_block = true;
    assert_eq!(rules_of(&v1, &s), one("h1-own"));
    assert!(rules_of(&v2, &s).is_empty());
}

#[test]
fn a_standard_naming_a_rule_without_evaluation_is_refused() {
    let mut v: Value = serde_json::from_str(site_quality::standard::V1_JSON).unwrap();
    v["rules"][0]["id"] = Value::from("made-up-rule");
    assert!(Standard::from_json(&v.to_string())
        .unwrap_err()
        .contains("made-up-rule"));
}

#[test]
fn the_clean_site_passes_every_rule() {
    let std = Standard::current();
    let s = clean();
    let found = evaluate(&std, &s.site, &s.pages);
    assert!(found.is_empty(), "{found:#?}");
    let r = build(&std, Subject::default(), &s.site, &s.pages, &[]).unwrap();
    assert!(r.gate.passed, "{:?}", r.gate);
    assert_eq!(r.scores.min(), 1000);
    assert_eq!((r.pages, r.audits), (2, 4));
    assert_eq!(r.gate.not_judged.len(), 3);
}

#[test]
fn every_rule_has_a_failing_fixture_that_breaks_exactly_it() {
    let std = Standard::current();
    let fixtures = failing();
    let covered: BTreeSet<&str> = fixtures.iter().map(|f| f.rule.as_str()).collect();
    for rule in EVALUATED {
        assert!(covered.contains(rule), "{rule} has no failing fixture");
    }
    for f in &fixtures {
        let s = patched(f);
        assert_eq!(rules_of(&std, &s), one(&f.rule), "{}: {}", f.rule, f.why);
        // Without the rule the fixture passes: the rule is what catches it.
        let without = std.without(&f.rule);
        assert!(
            rules_of(&without, &s).is_empty(),
            "{}: other rules catch it too",
            f.rule
        );
        let r = build(&std, Subject::default(), &s.site, &s.pages, &[]).unwrap();
        assert!(!r.gate.passed, "{} does not block", f.rule);
        assert!(r.findings.iter().all(|x| !x.detail.is_empty()));
    }
}

type Mutation = fn(&mut Set);

/// Each rule broken a second way, in code (not the fixture's way).
fn mutations() -> Vec<(&'static str, Mutation)> {
    vec![
        ("page-render", |s| s.pages[3].status = 500),
        ("empty-frame", |s| {
            let mut f = s.pages[1].frames[0].clone();
            f.kind = "figure".into();
            f.images = 0;
            f.loaded = 0;
            f.label = "figure.wp-block-image".into();
            s.pages[1].frames.push(f);
        }),
        ("broken-image", |s| {
            s.pages[2].requests.push(Request {
                url: "https://images.example.org/gone.jpg".into(),
                status: 404,
                failure: None,
                kind: "image-head".into(),
            })
        }),
        ("alt-missing", |s| s.pages[2].images[0].alt = None),
        ("alt-title", |s| {
            s.pages[2].images[0].alt = Some("Example Coast".into())
        }),
        ("link-hash", |s| {
            s.pages[2].links[2].href = "javascript:void(0)".into()
        }),
        ("link-broken", |s| {
            s.pages[2].links[2].href = "../nicht-da/".into()
        }),
        ("link-anchor", |s| {
            s.pages[2].links[1].href = "#plan".into();
            s.pages[2].links[1].target_found = Some(false);
        }),
        ("request-failed", |s| {
            s.pages[3].requests[0].status = 0;
            s.pages[3].requests[0].failure = Some("net::ERR_NAME_NOT_RESOLVED".into());
        }),
        ("request-production", |s| {
            s.pages[3].requests[0].url = "https://www.example.travel/x.css".into()
        }),
        ("export-hygiene", |s| {
            s.pages[2].assets[1].snippet = Some("window._wpemojiSettings = {}".into())
        }),
        ("overflow", |s| {
            s.pages[3].scroll_width = 391 + 1;
            s.pages[3].wide = vec!["table \"Day Sky\"".into()];
        }),
        ("narrow-column", |s| {
            s.pages[2].blocks[0].measure = false;
            s.pages[2].blocks[0].w = 800;
        }),
        ("h1-count", |s| {
            let mut h = s.pages[3].headings[0].clone();
            h.text = "Another".into();
            s.pages[3].headings.push(h);
        }),
        ("h1-own", |s| {
            s.pages[2].hero = None;
            s.pages[2].headings[0].text = "Willkommen an der Küste".into();
        }),
        ("heading-order", |s| s.pages[2].headings[1].level = 3),
        ("hero-first", |s| {
            if let Some(h) = s.pages[2].hero.as_mut() {
                h.after.push("div.wp-block-query".into());
            }
        }),
        ("raw-slug", |s| {
            s.pages[2].chips[0].text = "boat_tours".into()
        }),
        ("english-label", |s| {
            s.pages[2].texts.push(" Read  more ".into());
        }),
        ("seo-title", |s| s.pages[2].head.title = "x".repeat(120)),
        ("seo-description", |s| {
            s.pages[2].head.description = Some("Kurz.".into())
        }),
        ("seo-canonical", |s| s.pages[2].head.canonical = None),
        ("seo-hreflang", |s| {
            s.pages[2].head.alternates.retain(|a| a.lang != "en");
            // The English page still names the German one, which no longer lists it back.
            let _ = Alternate::default();
        }),
        ("seo-sitemap", |s| {
            s.site.sitemap_found = false;
            s.site.sitemap.clear();
        }),
        ("seo-duplicate-title", |s| {
            s.pages[0].head.title = "Der Hafen | Example Coast".into();
        }),
        ("empty-column", |s| {
            s.pages[2].columns.push(site_quality::facts::ColumnGap {
                label: "div.ds-restaurant".into(),
                w: 1167,
                h: 300,
                empty: 300,
                at: "right".into(),
            })
        }),
        ("transliteration", |s| {
            s.pages[2].paragraphs.push(site_quality::facts::Para {
                text: "Die Strasse zum Hafen".into(),
                authored: false,
            });
        }),
        ("unlabelled-value", |s| {
            s.pages[2].values.push(site_quality::facts::ValueLine {
                class: "ct-mode".into(),
                text: "Aktiv / Immersiv".into(),
                labelled: false,
            })
        }),
        ("empty-fact", |s| {
            s.pages[3].cells.push(site_quality::facts::Cell {
                label: "Am besten".into(),
                value: " ".into(),
            })
        }),
        ("contrast", |s| {
            s.pages[3].contrasts.push(site_quality::facts::Contrast {
                label: "h2".into(),
                fg: "#999999".into(),
                bg: "#ffffff".into(),
                ratio_x100: 285,
                large: true,
                authored: false,
            })
        }),
        ("bare-list", |s| {
            s.pages[2].stacks.push(site_quality::facts::Stack {
                label: "div.ct-collection-hikes".into(),
                items: 40,
                w: 1167,
                text_w: 500,
            })
        }),
        ("duplicate-entries", |s| {
            for i in [0, 1] {
                s.pages[2].headings.push(site_quality::facts::Heading {
                    level: 3,
                    text: "Wo es ein Café gibt".into(),
                    listing: true,
                    ..Default::default()
                });
                let _ = i;
            }
        }),
        ("untranslated", |s| {
            let p = |t: &str| site_quality::facts::Para {
                text: t.into(),
                authored: true,
            };
            let en = vec![
                p("The harbour is the village's living room, morning and night."),
                p("Boats are pulled up the ramp when the sea turns rough."),
                p("Fishermen still mend their nets on the quay in October."),
            ];
            s.pages[0].paragraphs = en.clone();
            s.pages[2].paragraphs = en;
        }),
        ("listing-place", |s| {
            s.pages[2].listings[0].heading = "Harbour · Unternehmungen".into();
            s.pages[2].listings[0].places = vec!["lighthouse".into()];
            s.pages[0].listings.push(site_quality::facts::Listing {
                label: "q".into(),
                heading: "Lighthouse".into(),
                places: vec!["lighthouse".into()],
            });
        }),
        ("panel-inset", |s| {
            s.pages[3].panels.push(site_quality::facts::Panel {
                label: "div.has-background".into(),
                w: 350,
                h: 240,
                inset: 4,
            })
        }),
        ("glued-text", |s| {
            s.pages[1].glued.push("p.ct-meta \"EUR|100-180\"".into())
        }),
        ("entry-order", |s| {
            s.pages[2].orders.push(site_quality::facts::Order {
                label: "ul.wp-block-post-template".into(),
                items: 4,
                late: 3,
                authored: false,
            })
        }),
        ("empty-body", |s| {
            s.pages[2].page_type = "single-post".into();
            s.pages[3].page_type = "single-post".into();
            s.pages[2].body_words = Some(0);
        }),
        ("ragged-rules", |s| {
            s.pages[1].ragged.push(site_quality::facts::Ragged {
                label: "div.ct-items".into(),
                items: 3,
                min: 200,
                max: 340,
            })
        }),
        ("split-range", |s| {
            s.pages[2].ranges.push("div.ct-meta-group".into())
        }),
    ]
}

#[test]
fn every_rule_has_a_mutation_that_breaks_exactly_it() {
    let std = Standard::current();
    let ms = mutations();
    let covered: BTreeSet<&str> = ms.iter().map(|(r, _)| *r).collect();
    for rule in EVALUATED {
        assert!(covered.contains(rule), "{rule} has no mutation test");
    }
    for (rule, m) in ms {
        let mut s = clean();
        m(&mut s);
        let got = rules_of(&std, &s);
        assert_eq!(got, one(rule), "the mutation of {rule}");
        assert!(rules_of(&std.without(rule), &s).is_empty(), "{rule}");
    }
}

#[test]
fn the_same_facts_give_the_same_report_bytes() {
    let std = Standard::current();
    let mut s = clean();
    for f in failing() {
        let p = patched(&f);
        s.pages.extend(p.pages.into_iter().map(|mut x| {
            x.path = format!("{}{}/", x.path, f.rule);
            x
        }));
    }
    let a = build(&std, Subject::default(), &s.site, &s.pages, &[]).unwrap();
    let mut rev = s.pages.clone();
    rev.reverse();
    let b = build(&std, Subject::default(), &s.site, &rev, &[]).unwrap();
    assert_eq!(
        serde_json::to_string(&a).unwrap(),
        serde_json::to_string(&b).unwrap()
    );
}

#[test]
fn exceptions_are_content_gaps_of_content_classes_only() {
    let std = Standard::current();
    let bad_reason = Exception {
        rule: "alt-missing".into(),
        page: "/en/*".into(),
        why: "looks fine to me".into(),
        detail: None,
    };
    let designer_rule = Exception {
        rule: "narrow-column".into(),
        page: "/en/harbour/".into(),
        why: "content gap: nothing to show".into(),
        detail: None,
    };
    let s = clean();
    let errs = build(
        &std,
        Subject::default(),
        &s.site,
        &s.pages,
        &[bad_reason, designer_rule],
    )
    .unwrap_err();
    assert_eq!(errs.len(), 2, "{errs:?}");

    // An authored picture without alt: the photo editor's, excepted as a listed content gap.
    let mut s = clean();
    s.pages[0].images[0].alt = None;
    s.pages[0].links[0].href = "#".into(); // a template link: the web designer's
    let gap = Exception {
        rule: "alt-missing".into(),
        page: "/en/*".into(),
        why: "content gap: the source has no description of this picture".into(),
        detail: None,
    };
    let stale = Exception {
        rule: "raw-slug".into(),
        page: "/fr/*".into(),
        why: "content gap: an old label".into(),
        detail: None,
    };
    let r = build(&std, Subject::default(), &s.site, &s.pages, &[gap, stale]).unwrap();
    assert_eq!(r.excepted.len(), 1);
    assert_eq!(r.excepted[0].route, Route::PhotoEditor);
    assert_eq!(r.unused_exceptions.len(), 1);
    assert_eq!(r.findings.len(), 1);
    assert_eq!(r.findings[0].rule, "link-hash");
    assert!(!r.gate.passed);
    assert_eq!(r.digest.exceptions, 1);
    assert_eq!(r.digest.findings, 1);
    // A template's `#` link is not a content gap, whatever the list says.
    let not_a_gap = Exception {
        rule: "link-hash".into(),
        page: "/en/*".into(),
        why: "content gap: no target".into(),
        detail: None,
    };
    let r = build(&std, Subject::default(), &s.site, &s.pages, &[not_a_gap]).unwrap();
    assert!(r.findings.iter().any(|f| f.rule == "link-hash"));
}

#[test]
fn classes_are_rule_by_page_type_by_owner_and_route_to_roles() {
    let std = Standard::current();
    let mut s = clean();
    // A design class on two pages of one type, a content class, a platform class.
    for p in &mut s.pages {
        if p.width == 1280 {
            p.blocks[1].beside = false;
        }
    }
    s.pages[0].images[0].alt = None;
    s.pages[0].links[1].target_found = Some(false);
    s.pages[1].assets.push(site_quality::facts::Asset {
        kind: "script".into(),
        src: Some("/wp-includes/js/wp-emoji-release.min.js".into()),
        ..Default::default()
    });
    let r = build(&std, Subject::default(), &s.site, &s.pages, &[]).unwrap();
    let narrow = r
        .clusters
        .iter()
        .find(|c| c.rule == "narrow-column")
        .unwrap();
    assert_eq!((narrow.pages, narrow.findings), (2, 2));
    assert_eq!(narrow.route, Route::WebDesigner);
    let routing = route(&std, &r);
    assert_eq!(routing.design.len(), 1);
    assert_eq!(routing.platform.len(), 0, "the emoji script is at 390 only");
    let roles: BTreeSet<Route> = routing.content.iter().map(|w| w.role).collect();
    assert_eq!(roles, BTreeSet::from([Route::PhotoEditor, Route::Editor]));
    assert!(routing
        .content
        .iter()
        .all(|w| w.evidence.contains("/en/harbour/")));
    assert!(narrow.evidence(&std).contains("600 of 1200 px"));
    assert!(r.scores.layout < 1000 && r.scores.seo == 1000);
    let table = r.table();
    assert_eq!(table["narrow-column"]["page-village"], 2);
    assert!(r.line().contains("blocked"));
}

#[test]
fn a_declared_second_url_carries_no_language_versions_sitemap_entry_or_title_of_its_own() {
    let std = Standard::current();
    let mut s = clean();
    // `/de/harbour/` beside `/de/hafen/`: the same page under its English slug, its canonical
    // the German page's.
    s.site.paths.insert("/de/harbour/".into());
    for i in [2, 3] {
        let mut p = s.pages[i].clone();
        p.path = "/de/harbour/".into();
        p.head.alternates.clear();
        s.pages.push(p);
    }
    assert!(evaluate(&std, &s.site, &s.pages).is_empty());
    // A canonical naming a page the release does not have is a finding.
    let n = s.pages.len();
    s.pages[n - 2].head.canonical = Some("https://example.travel/de/weg/".into());
    let got = rules_of(&std, &s);
    assert!(got.contains("seo-canonical"), "{got:?}");
}

#[test]
fn a_page_that_asks_not_to_be_indexed_needs_no_snippet_or_title_of_its_own() {
    let std = Standard::current();
    let mut s = clean();
    for p in &mut s.pages {
        if p.path == "/de/hafen/" {
            p.head.robots = Some("noindex, follow".into());
            p.head.description = None;
            p.head.title = "The Harbour | Example Coast".into();
        }
    }
    s.site.sitemap.remove("/de/hafen/");
    assert!(evaluate(&std, &s.site, &s.pages).is_empty());
    // Indexed again, the same page breaks three rules.
    for p in &mut s.pages {
        p.head.robots = None;
    }
    let got = rules_of(&std, &s);
    assert_eq!(
        got,
        BTreeSet::from([
            "seo-description".to_string(),
            "seo-duplicate-title".to_string(),
            "seo-sitemap".to_string()
        ])
    );
}

#[test]
fn v3_an_english_chip_on_a_german_page_is_a_design_word_left_in_english() {
    let std = Standard::current();
    let mut s = clean();
    s.pages[2].chips[1].text = "Church".into();
    assert_eq!(rules_of(&std, &s), one("english-label"));
    // A word the label table gives the same in German is no finding; nor is a place's name.
    s.site.labels.insert(
        "w-church".into(),
        [
            ("en".to_string(), "Church".to_string()),
            ("de".to_string(), "Church".to_string()),
        ]
        .into(),
    );
    assert!(rules_of(&std, &s).is_empty());
    let mut s = clean();
    s.pages[2].chips[0].text = "Harbour".into();
    assert!(rules_of(&std, &s).is_empty(), "the place's own name");
    // A fact's value left in English is the content's (the editor's).
    let mut s = clean();
    s.pages[0].cells[0].value = "30-45 minutes".into();
    s.pages[2].cells[0].value = "30-45 minutes".into();
    let found = evaluate(&std, &s.site, &s.pages);
    assert_eq!(found.len(), 1, "{found:#?}");
    assert_eq!(
        (found[0].rule.as_str(), found[0].route),
        ("english-label", site_quality::Route::Editor)
    );
    // v2 did not look at chips.
    let mut s = clean();
    s.pages[2].chips[1].text = "Church".into();
    assert!(rules_of(&Standard::v2(), &s).is_empty());
    let _ = Standard::v3();
}

#[test]
fn v4_entries_of_two_places_may_share_a_name_and_editors_picks_may_repeat_the_listing() {
    use site_quality::facts::Heading;
    let std = Standard::current();
    let h = |text: &str, listing: bool, place: &str, embed: bool| Heading {
        level: 3,
        text: text.into(),
        listing,
        place: place.into(),
        embed,
        ..Heading::default()
    };
    // Two churches of one saint in two villages: no finding.
    let mut s = clean();
    s.pages[0]
        .headings
        .push(h("Church of San Giovanni", true, "riomaggiore", false));
    s.pages[0]
        .headings
        .push(h("Church of San Giovanni", true, "monterosso", false));
    assert!(rules_of(&std, &s).is_empty());
    // The editors' picks (a curated collection) above the full listing: no finding.
    let mut s = clean();
    s.pages[0].headings.push(h("Dau Cila", false, "", false));
    s.pages[0]
        .headings
        .push(h("Dau Cila", true, "corniglia", false));
    assert!(rules_of(&std, &s).is_empty());
    // An embedded collection repeating the listing: the platform's in v4, the full collection
    // (no finding) from v5.
    let mut s = clean();
    s.pages[0].headings.push(h("Dau Cila", false, "", true));
    s.pages[0]
        .headings
        .push(h("Dau Cila", true, "corniglia", false));
    let found = evaluate(&Standard::v4(), &s.site, &s.pages);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].route, site_quality::Route::Platform);
    assert!(evaluate(&std, &s.site, &s.pages).is_empty());
}

#[test]
fn v4_a_box_as_tall_as_its_chip_is_no_empty_frame() {
    let std = Standard::current();
    let mut s = clean();
    let f = &mut s.pages[1].frames[0];
    f.images = 0;
    f.loaded = 0;
    f.w = 101;
    f.h = 64;
    f.text = 16;
    f.content_h = 60;
    assert!(rules_of(&std, &s).is_empty());
    s.pages[1].frames[0].h = 300;
    assert_eq!(rules_of(&std, &s), one("empty-frame"));
}
