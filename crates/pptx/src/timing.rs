//! Slide transitions (`p:transition`) and entrance animations
//! (`p:timing`), mapped to what SCORMCraft can play.
//!
//! PowerPoint animations run on clicks; SCORMCraft timelines run on time. The
//! click groups of the main sequence are played one after another, each
//! starting when the previous one ends, with `withEffect` and `afterEffect`
//! delays kept inside a group. That keeps the order and the stagger, and
//! drops the clicks.

use scormcraft_core::schema::{AnimationType, SlideTransition, TransitionType};
use scormcraft_core::schema::Easing;
use roxmltree::Node;

use crate::xml;

/// What a slide's transition element asked for.
#[derive(Debug, Default, PartialEq)]
pub struct Transition {
    pub transition: Option<SlideTransition>,
    /// Advance by itself after this many milliseconds.
    pub advance_after_ms: Option<u64>,
    /// Set when the transition could not be mapped.
    pub unsupported: Option<String>,
}

pub fn read_transition(root: Node) -> Transition {
    let mut out = Transition::default();
    // A `p14` transition sits in `mc:Choice` with a plain `p:` fallback
    // beside it; take whichever we can map, the fallback last.
    let candidates: Vec<Node> = root.descendants().filter(|n| xml::is(*n, "transition")).collect();
    if candidates.is_empty() {
        return out;
    }
    let dur = candidates.iter().find_map(|t| t.attributes().find(|a| a.name() == "dur").and_then(|a| a.value().parse::<f64>().ok()));
    for t in candidates.iter().rev() {
        if out.advance_after_ms.is_none() {
            out.advance_after_ms = xml::num(*t, "advTm").map(|v| v.max(0.0) as u64);
        }
        let ms = dur.unwrap_or(match xml::attr(*t, "spd") {
            Some("slow") => 1000.0,
            Some("med") => 750.0,
            _ => 500.0,
        });
        for c in t.children().filter(|c| c.is_element()) {
            let name = c.tag_name().name();
            match map_transition(name, xml::attr(c, "dir").or_else(|| xml::attr(c, "dr"))) {
                Mapped::To(kind) => {
                    out.transition = Some(SlideTransition { kind, duration: ms.clamp(50.0, 10_000.0), easing: Easing::Ease });
                    out.unsupported = None;
                    return finish(out);
                }
                Mapped::Cut => return finish(out),
                Mapped::Unsupported => out.unsupported = Some(name.to_owned()),
            }
        }
    }
    finish(out)
}

fn finish(mut out: Transition) -> Transition {
    if out.transition.is_some() {
        out.unsupported = None;
    }
    out
}

enum Mapped {
    To(TransitionType),
    Cut,
    Unsupported,
}

fn map_transition(name: &str, dir: Option<&str>) -> Mapped {
    use TransitionType::*;
    // `dir` is where the slides move: `l` brings the new slide in from the right.
    let slide = |dir: Option<&str>| match dir {
        Some("r") => SlideRight,
        Some("u") => SlideUp,
        Some("d") => SlideDown,
        _ => SlideLeft,
    };
    Mapped::To(match name {
        "fade" => Fade,
        "push" => slide(dir),
        "wipe" => match dir {
            Some("r") => Uncover,
            Some("u") => SlideUp,
            Some("d") => SlideDown,
            _ => Cover,
        },
        "cover" => Cover,
        "pull" => Uncover,
        "dissolve" => Dissolve,
        "zoom" => if dir == Some("out") { ZoomOut } else { Zoom },
        "flip" => Flip,
        "morph" => Morph,
        "cut" => return Mapped::Cut,
        _ => return Mapped::Unsupported,
    })
}

/// One entrance or exit effect, placed on the slide's timeline.
#[derive(Debug, Clone, PartialEq)]
pub struct Effect {
    /// The animated shape's id on the slide (`cNvPr id`).
    pub spid: u32,
    pub animation: AnimationType,
    pub start_ms: f64,
    pub duration_ms: f64,
}

/// Animations PowerPoint plays when one object is clicked.
#[derive(Debug, Clone)]
pub struct Sequence {
    /// The `cNvPr` id of the object to click.
    pub trigger: u32,
    /// One list of effects per click, with times from that click.
    pub steps: Vec<Vec<Effect>>,
}

#[derive(Debug, Default)]
pub struct Animations {
    /// Click-an-object sequences, outside the slide's own order.
    pub sequences: Vec<Sequence>,
    pub effects: Vec<Effect>,
    /// Times at which the slide waits for a click before playing on.
    pub clicks: Vec<f64>,
    /// Effects that could not be mapped, described for the import notes.
    pub unsupported: Vec<String>,
}

/// The effects of one click group, the first starting at `at`; when it ends.
fn read_group(click_ctn: Node, at: f64, out: &mut Vec<Effect>, unsupported: &mut Vec<String>) -> f64 {
    let mut end = at;
    for sub in nested(click_ctn, "par") {
        let Some(sub_ctn) = xml::child(sub, "cTn") else { continue };
        let sub_start = at + delay(sub_ctn);
        for eff in nested(sub_ctn, "par") {
            let Some(ctn) = xml::child(eff, "cTn") else { continue };
            let Some(class) = xml::attr(ctn, "presetClass") else { continue };
            let start = sub_start + delay(ctn);
            let dur = duration(ctn);
            end = end.max(start + dur);
            let Some(spid) = xml::find(ctn, "spTgt").and_then(|t| xml::num(t, "spid")) else { continue };
            let id = xml::num(ctn, "presetID").unwrap_or(0.0) as u32;
            let sub_type = xml::num(ctn, "presetSubtype").unwrap_or(0.0) as u32;
            match map_effect(class, id, sub_type) {
                Ok(animation) => out.push(Effect { spid: spid as u32, animation, start_ms: start, duration_ms: if animation_is_instant(id) { 0.0 } else { dur } }),
                Err(why) => {
                    if !unsupported.contains(&why) {
                        unsupported.push(why);
                    }
                }
            }
        }
    }
    end
}

/// Read `p:timing`: the main sequence, then the click-an-object ones.
pub fn read_animations(root: Node) -> Animations {
    let mut out = Animations::default();
    let Some(timing) = xml::find(root, "timing") else { return out };
    for seq in timing.descendants().filter(|c| xml::is(*c, "cTn") && xml::attr(*c, "nodeType") == Some("interactiveSeq")) {
        let trigger = xml::child(seq, "stCondLst")
            .into_iter()
            .flat_map(|l| xml::children(l, "cond"))
            .filter(|c| xml::attr(*c, "evt") == Some("onClick"))
            .find_map(|c| xml::find(c, "spTgt").and_then(|t| xml::num(t, "spid")));
        let Some(trigger) = trigger else {
            out.unsupported.push("animations started by something other than a click".into());
            continue;
        };
        let mut steps = Vec::new();
        for click in nested(seq, "par") {
            let Some(ctn) = xml::child(click, "cTn") else { continue };
            let mut effects = Vec::new();
            read_group(ctn, 0.0, &mut effects, &mut out.unsupported);
            if !effects.is_empty() {
                steps.push(effects);
            }
        }
        if !steps.is_empty() {
            out.sequences.push(Sequence { trigger: trigger as u32, steps });
        }
    }
    let Some(main) = timing.descendants().find(|c| xml::is(*c, "cTn") && xml::attr(*c, "nodeType") == Some("mainSeq")) else { return out };
    let mut cursor = 0.0_f64;
    for click in nested(main, "par") {
        let Some(click_ctn) = xml::child(click, "cTn") else { continue };
        // A step the presenter starts by clicking waits for the learner too.
        // It sits 1ms before its first effect, so nothing shows early.
        let on_click = click_ctn.descendants().any(|c| xml::is(c, "cTn") && xml::attr(c, "nodeType") == Some("clickEffect"));
        let wait_at = cursor + 1.0;
        if on_click {
            cursor = wait_at + 1.0;
        }
        let shown = out.effects.len();
        let group_end = read_group(click_ctn, cursor, &mut out.effects, &mut out.unsupported);
        if on_click {
            if out.effects.len() > shown {
                out.clicks.push(wait_at);
                cursor = group_end;
            } else {
                // Nothing in the step could be imported: don't stop for it.
                cursor = wait_at - 1.0;
            }
        } else {
            cursor = group_end;
        }
    }
    out
}

/// The `p:par` children of the `p:childTnLst` of a `cTn`.
fn nested<'a, 'b>(ctn: Node<'a, 'b>, name: &'a str) -> impl Iterator<Item = Node<'a, 'b>> {
    xml::child(ctn, "childTnLst").into_iter().flat_map(move |l| xml::children(l, name))
}

fn delay(ctn: Node) -> f64 {
    xml::child(ctn, "stCondLst")
        .and_then(|l| xml::child(l, "cond"))
        .and_then(|c| xml::num(c, "delay"))
        .unwrap_or(0.0)
        .max(0.0)
}

/// The longest `dur` among the effect's behaviours; a 1ms `set` is instant.
fn duration(ctn: Node) -> f64 {
    let longest = ctn.descendants().filter(|c| xml::is(*c, "cTn")).filter_map(|c| xml::num(c, "dur")).fold(0.0_f64, f64::max);
    if longest <= 1.0 {
        0.0
    } else {
        longest
    }
}

fn animation_is_instant(preset_id: u32) -> bool {
    preset_id == 1
}

fn map_effect(class: &str, id: u32, sub_type: u32) -> Result<AnimationType, String> {
    use AnimationType::*;
    match (class, id) {
        ("entr", 1) => Ok(FadeIn),
        ("entr", 10) => Ok(FadeIn),
        ("entr", 2) => Ok(match sub_type {
            1 => SlideDown,
            2 => SlideLeft,
            8 => SlideRight,
            _ => SlideUp,
        }),
        ("entr", 22) => Ok(Wipe),
        ("entr", 23 | 53) => Ok(ZoomIn),
        ("entr", 26) => Ok(BounceIn),
        ("entr", 42) => Ok(Blur),
        ("exit", 1 | 10) => Ok(FadeOut),
        ("exit", 23 | 53) => Ok(ZoomOut),
        ("entr", n) => Err(format!("entrance effect {n}")),
        ("exit", n) => Err(format!("exit effect {n}")),
        ("emph", _) => Err("emphasis effects".into()),
        ("path", _) => Err("motion paths".into()),
        (other, _) => Err(format!("{other} effects")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NS: &str = "xmlns:p='http://schemas.openxmlformats.org/presentationml/2006/main' xmlns:mc='http://schemas.openxmlformats.org/markup-compatibility/2006' xmlns:p14='http://schemas.microsoft.com/office/powerpoint/2010/main'";

    fn transition(inner: &str) -> Transition {
        let doc_src = format!("<p:sld {NS}>{inner}</p:sld>");
        let doc = xml::parse(&doc_src).unwrap();
        read_transition(doc.root_element())
    }

    #[test]
    fn common_transitions() {
        let t = transition("<p:transition spd='med'><p:fade/></p:transition>");
        assert_eq!(t.transition, Some(SlideTransition { kind: TransitionType::Fade, duration: 750.0, easing: Easing::Ease }));
        let t = transition("<p:transition><p:push dir='u'/></p:transition>");
        assert_eq!(t.transition.unwrap().kind, TransitionType::SlideUp);
        let t = transition("<p:transition spd='slow'><p:wipe dir='r'/></p:transition>");
        let t = t.transition.unwrap();
        assert_eq!((t.kind, t.duration), (TransitionType::Uncover, 1000.0));
        assert_eq!(transition("<p:transition><p:dissolve/></p:transition>").transition.unwrap().kind, TransitionType::Dissolve);
    }

    #[test]
    fn auto_advance_and_cut() {
        let t = transition("<p:transition advTm='3000' advClick='0'><p:cut/></p:transition>");
        assert_eq!(t.transition, None);
        assert_eq!(t.advance_after_ms, Some(3000));
        assert_eq!(t.unsupported, None);
    }

    #[test]
    fn the_plain_fallback_is_used_when_the_modern_form_is_unknown() {
        let t = transition(
            "<mc:AlternateContent><mc:Choice Requires='p14'><p:transition spd='slow' p14:dur='2000'><p14:vortex dir='r'/></p:transition></mc:Choice>\
             <mc:Fallback><p:transition spd='slow'><p:fade/></p:transition></mc:Fallback></mc:AlternateContent>",
        );
        let t = t.transition.unwrap();
        assert_eq!((t.kind, t.duration), (TransitionType::Fade, 2000.0), "the modern duration carries over");
    }

    #[test]
    fn unknown_transitions_are_reported() {
        let t = transition("<p:transition><p:checker/></p:transition>");
        assert_eq!(t.transition, None);
        assert_eq!(t.unsupported.as_deref(), Some("checker"));
    }

    fn effect(id: u32, class: &str, subtype: u32, node: &str, spid: u32, delay: u32, dur: u32) -> String {
        format!(
            "<p:par><p:cTn fill='hold'><p:stCondLst><p:cond delay='0'/></p:stCondLst><p:childTnLst>\
             <p:par><p:cTn presetID='{id}' presetClass='{class}' presetSubtype='{subtype}' nodeType='{node}'><p:stCondLst><p:cond delay='{delay}'/></p:stCondLst><p:childTnLst>\
             <p:set><p:cBhvr><p:cTn dur='1'/><p:tgtEl><p:spTgt spid='{spid}'/></p:tgtEl></p:cBhvr></p:set>\
             <p:animEffect><p:cBhvr><p:cTn dur='{dur}'/><p:tgtEl><p:spTgt spid='{spid}'/></p:tgtEl></p:cBhvr></p:animEffect>\
             </p:childTnLst></p:cTn></p:par></p:childTnLst></p:cTn></p:par>"
        )
    }

    fn timing(effects: &[String]) -> Animations {
        let clicks: String = effects.iter().map(|e| format!("<p:par><p:cTn fill='hold'><p:stCondLst><p:cond delay='indefinite'/></p:stCondLst><p:childTnLst>{e}</p:childTnLst></p:cTn></p:par>")).collect();
        let src = format!("<p:sld {NS}><p:timing><p:tnLst><p:par><p:cTn nodeType='tmRoot'><p:childTnLst><p:seq><p:cTn nodeType='mainSeq'><p:childTnLst>{clicks}</p:childTnLst></p:cTn></p:seq></p:childTnLst></p:cTn></p:par></p:tnLst></p:timing></p:sld>");
        let doc = xml::parse(&src).unwrap();
        read_animations(doc.root_element())
    }

    #[test]
    fn click_groups_play_one_after_another() {
        let a = timing(&[effect(10, "entr", 0, "clickEffect", 4, 0, 500), effect(2, "entr", 8, "clickEffect", 5, 250, 1000), effect(1, "entr", 0, "clickEffect", 6, 0, 1)]);
        assert!(a.unsupported.is_empty());
        let got: Vec<_> = a.effects.iter().map(|e| (e.spid, e.animation, e.start_ms, e.duration_ms)).collect();
        assert_eq!(
            got,
            [(4, AnimationType::FadeIn, 2.0, 500.0), (5, AnimationType::SlideRight, 754.0, 1000.0), (6, AnimationType::FadeIn, 1756.0, 0.0)]
        );
    }

    #[test]
    fn each_click_step_waits_and_automatic_steps_do_not() {
        let a = timing(&[effect(10, "entr", 0, "afterEffect", 4, 0, 500), effect(10, "entr", 0, "clickEffect", 5, 0, 500), effect(5, "emph", 0, "clickEffect", 6, 0, 500)]);
        assert_eq!(a.clicks, [501.0]);
        assert_eq!(a.effects.iter().map(|e| e.start_ms).collect::<Vec<_>>(), [0.0, 502.0]);
    }

    #[test]
    fn unsupported_effects_are_collected_once() {
        let a = timing(&[effect(5, "emph", 0, "clickEffect", 4, 0, 500), effect(5, "emph", 0, "clickEffect", 5, 0, 500), effect(3, "entr", 0, "clickEffect", 6, 0, 500), effect(10, "exit", 0, "clickEffect", 7, 0, 500)]);
        assert_eq!(a.unsupported, ["emphasis effects", "entrance effect 3"]);
        assert_eq!(a.effects.len(), 1);
        assert_eq!(a.effects[0].animation, AnimationType::FadeOut);
    }
}
