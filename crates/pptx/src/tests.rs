//! Whole-deck tests on small synthetic decks, one per mapping.

use std::collections::BTreeMap;

use scormcraft_core::schema::{
    AnimationType, Block, BlockKind, ClipPath, Course, Fill, ShapeKind, SlideKind, TransitionType, TriggerAction, TriggerEvent, VideoProvider,
};
use scormcraft_core::Validate;

use crate::testing::*;
use crate::{import, is_pptx, ImportError, Imported};

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n-fake-";
const IN: i64 = 914_400;

fn run(spec: &DeckSpec) -> Imported {
    let got = import(&spec.zip()).unwrap_or_else(|e| panic!("{e}"));
    got.course.check().expect("every produced course validates");
    got
}

fn blocks(c: &Course, slide: usize) -> &[Block] {
    &c.scenes[0].slides[slide].base.blocks
}

fn html(b: &Block) -> String {
    match &b.kind {
        BlockKind::Text { content, .. } => content.0.values().next().cloned().unwrap_or_default(),
        other => panic!("not a text block: {}", other.type_name()),
    }
}

fn style(b: &Block) -> &scormcraft_core::schema::TextStyle {
    match &b.kind {
        BlockKind::Text { style, .. } => style,
        other => panic!("not a text block: {}", other.type_name()),
    }
}

fn close(a: f64, b: f64) {
    assert!((a - b).abs() < 0.05, "{a} != {b}");
}

fn one(shapes: &str) -> DeckSpec {
    DeckSpec::new(vec![SlideSpec::shapes(shapes)])
}

fn notes_have(got: &Imported, needle: &str) -> bool {
    got.notes.iter().any(|n| n.contains(needle))
}

// -- slides, size, metadata ---------------------------------------------------------

#[test]
fn slides_keep_their_order_and_the_deck_its_metadata() {
    let mut spec = DeckSpec::new(vec![
        SlideSpec::shapes(&text_box(2, "a", 0, 0, IN, IN, &para("sz=\"2000\"", "First"))),
        SlideSpec::shapes(&text_box(2, "a", 0, 0, IN, IN, &para("sz=\"2000\"", "Second"))),
        SlideSpec::shapes(&text_box(2, "a", 0, 0, IN, IN, &para("sz=\"2000\"", "Third"))),
    ]);
    spec.title = Some("My Deck".into());
    spec.author = Some("Ada".into());
    let got = run(&spec);
    let c = &got.course;
    assert_eq!(got.slides, 3);
    assert_eq!(c.metadata.title.get("en"), Some("My Deck"));
    assert_eq!(c.metadata.author.as_deref(), Some("Ada"));
    let names: Vec<_> = c.slides().map(|s| s.base.name.as_str()).collect();
    assert_eq!(names, ["First", "Second", "Third"]);
    assert!(c.slides().all(|s| matches!(s.kind, SlideKind::Content)));
}

#[test]
fn widescreen_decks_are_one_to_one_and_other_decks_keep_their_aspect() {
    let got = run(&one(&text_box(2, "t", IN, 2 * IN, 3 * IN, IN, &para("sz=\"1800\"", "Hi"))));
    let c = &got.course;
    assert_eq!((c.stage_size.width, c.stage_size.height), (1280, 720));
    let b = &blocks(c, 0)[0];
    close(b.base.position.x, 96.0);
    close(b.base.position.y, 192.0);
    close(b.base.size.width, 288.0);
    close(style(b).font_size, 24.0);

    // 4:3, 10in x 7.5in: enlarged to the 1280px stage, so 1in is 128px.
    let mut spec = one(&text_box(2, "t", IN, 2 * IN, 3 * IN, IN, &para("sz=\"1800\"", "Hi")));
    spec.size = (9_144_000, 6_858_000);
    let got = run(&spec);
    assert_eq!((got.course.stage_size.width, got.course.stage_size.height), (1280, 960));
    let b = &blocks(&got.course, 0)[0];
    close(b.base.position.x, 128.0);
    close(b.base.size.width, 384.0);
    close(style(b).font_size, 32.0);
}

#[test]
fn slide_names_come_from_the_title_placeholder_or_the_largest_text() {
    let big = text_box(2, "big", 0, 0, 4 * IN, IN, &para("sz=\"4000\"", "The Big Idea"));
    let small = text_box(3, "small", 0, IN, 4 * IN, IN, &para("sz=\"1200\"", "footnote text"));
    let ph = "<p:sp><p:nvSpPr><p:cNvPr id=\"4\" name=\"Title 1\"/><p:cNvSpPr/><p:nvPr><p:ph type=\"title\"/></p:nvPr></p:nvSpPr><p:spPr/><p:txBody><a:bodyPr/><a:lstStyle/><a:p><a:r><a:t>  Real   Title </a:t></a:r></a:p></p:txBody></p:sp>";
    let mut s3 = SlideSpec::shapes("");
    s3.cname = "name=\"Named slide\"".into();
    let mut s4 = SlideSpec::shapes("");
    s4.cname = "name=\"Slide 4\"".into();
    let mut titled = SlideSpec::shapes(&format!("{small}{ph}"));
    titled.titled = true;
    let got = run(&DeckSpec::new(vec![SlideSpec::shapes(&format!("{small}{big}")), titled, s3, s4]));
    let names: Vec<_> = got.course.slides().map(|s| s.base.name.clone()).collect();
    assert_eq!(names, ["The Big Idea", "Real Title", "Named slide", "Slide 4"]);
}

#[test]
fn language_comes_from_the_text() {
    let got = run(&one(&text_box(2, "t", 0, 0, IN, IN, &para("lang=\"fr-FR\"", "Bonjour"))));
    assert_eq!(got.course.metadata.language.as_str(), "fr-FR");
}

// -- text and placeholders ---------------------------------------------------------

#[test]
fn text_boxes_keep_geometry_rotation_and_formatting() {
    let body = "<a:p><a:pPr algn=\"ctr\"/><a:r><a:rPr sz=\"2400\" b=\"1\"><a:solidFill><a:srgbClr val=\"FF0000\"/></a:solidFill></a:rPr><a:t>Bold </a:t></a:r><a:r><a:rPr sz=\"2400\" i=\"1\" u=\"sng\"/><a:t>and</a:t></a:r></a:p>";
    let shapes = text_box(2, "T", IN, IN, 2 * IN, IN, body).replace("<a:xfrm>", "<a:xfrm rot=\"1800000\" flipH=\"1\">");
    let got = run(&one(&shapes));
    let b = &blocks(&got.course, 0)[0];
    close(b.base.rotation, 30.0);
    close(b.base.size.height, 96.0);
    assert_eq!(b.base.name.as_deref(), Some("T"));
    let s = style(b);
    assert_eq!((s.font_weight, s.color.as_str()), (scormcraft_core::schema::FontWeight::W700, "#ff0000"));
    assert_eq!(s.text_align, scormcraft_core::schema::TextAlign::Center);
    // The second run is not bold and falls back to the theme's text colour.
    assert_eq!(html(b), "<p>Bold <span style=\"color:#101010;font-weight:normal\"><em><u>and</u></em></span></p>");
}

#[test]
fn placeholders_inherit_position_size_and_style_from_layout_and_master() {
    let title = "<p:sp><p:nvSpPr><p:cNvPr id=\"2\" name=\"Title 1\"/><p:cNvSpPr/><p:nvPr><p:ph type=\"title\"/></p:nvPr></p:nvSpPr><p:spPr/><p:txBody><a:bodyPr/><a:lstStyle/><a:p><a:r><a:t>Hello</a:t></a:r></a:p></p:txBody></p:sp>";
    let body = "<p:sp><p:nvSpPr><p:cNvPr id=\"3\" name=\"Content\"/><p:cNvSpPr/><p:nvPr><p:ph idx=\"1\"/></p:nvPr></p:nvSpPr><p:spPr/><p:txBody><a:bodyPr/><a:lstStyle/><a:p><a:r><a:t>One</a:t></a:r></a:p><a:p><a:r><a:t>Two</a:t></a:r></a:p></p:txBody></p:sp>";
    let mut s = SlideSpec::shapes(&format!("{title}{body}"));
    s.titled = true;
    let got = run(&DeckSpec::new(vec![s]));
    let bl = blocks(&got.course, 0);
    assert_eq!(bl.len(), 2);

    // Title: the master's frame less the default insets, 44pt, theme colour tx2 and major font, centred.
    let t = &bl[0];
    close(t.base.position.x, 64.0 + 9.6);
    close(t.base.position.y, 28.8 + 4.8);
    close(t.base.size.width, 1152.0 - 19.2);
    close(t.base.size.height, 120.0 - 9.6);
    let ts = style(t);
    close(ts.font_size, 44.0 * 4.0 / 3.0);
    assert_eq!((ts.color.as_str(), ts.font_family.as_str()), ("#44546a", "Georgia"));
    assert_eq!(ts.text_align, scormcraft_core::schema::TextAlign::Center);
    assert_eq!(ts.vertical_align, scormcraft_core::schema::VerticalAlign::Center, "anchor from the master's bodyPr");
    assert_eq!(html(t), "<p>Hello</p>");

    // Body: the layout's frame and 24pt, bullets from the master.
    let b = &bl[1];
    close(b.base.position.x, 96.0 + 9.6);
    close(b.base.position.y, 192.0 + 4.8);
    close(b.base.size.width, 576.0 - 19.2);
    close(style(b).font_size, 32.0);
    assert_eq!(style(b).font_family, "Verdana", "minor font through the default style");
    assert_eq!(html(b), "<ul style=\"margin-top:0px;margin-bottom:0px\"><li>One</li><li>Two</li></ul>");
}

#[test]
fn text_in_shapes_sits_on_the_shape() {
    let sp = "<p:sp><p:nvSpPr><p:cNvPr id=\"2\" name=\"Button\"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr><p:spPr><a:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"1828800\" cy=\"914400\"/></a:xfrm><a:prstGeom prst=\"roundRect\"><a:avLst/></a:prstGeom><a:solidFill><a:schemeClr val=\"accent1\"/></a:solidFill></p:spPr>\
              <p:style><a:lnRef idx=\"0\"><a:schemeClr val=\"accent1\"/></a:lnRef><a:fillRef idx=\"1\"><a:schemeClr val=\"accent1\"/></a:fillRef><a:fontRef idx=\"minor\"><a:schemeClr val=\"lt1\"/></a:fontRef></p:style>\
              <p:txBody><a:bodyPr anchor=\"ctr\"/><a:lstStyle/><a:p><a:pPr algn=\"ctr\"/><a:r><a:t>Go</a:t></a:r></a:p></p:txBody></p:sp>";
    let got = run(&one(sp));
    let bl = blocks(&got.course, 0);
    assert_eq!(bl.len(), 1, "one object, as in PowerPoint");
    assert_eq!(bl[0].base.fill.as_ref().map(|c| c.as_str()), Some("#4472c4"));
    let r = bl[0].base.border.as_ref().expect("rounded corners").radius;
    close(r, 96.0 / 6.0);
    close(bl[0].base.size.width, 192.0);
    close(style(&bl[0]).inset.as_ref().expect("the shape's text margins").left, 9.6);
    assert_eq!(style(&bl[0]).color.as_str(), "#ffffff", "the shape style's font colour");
    assert_eq!(html(&bl[0]), "<p>Go</p>");
}

#[test]
fn very_long_text_is_split_across_blocks() {
    let paras: String = (0..80).map(|i| para("sz=\"1200\"", &format!("Paragraph number {i} {}", "word ".repeat(15)))).collect();
    let got = run(&one(&text_box(2, "long", 0, 0, 8 * IN, 6 * IN, &paras)));
    let bl = blocks(&got.course, 0);
    assert!(bl.len() > 1);
    assert!(bl.iter().all(|b| html(b).chars().count() <= 5000));
    let total: f64 = bl.iter().map(|b| b.base.size.height).sum();
    close(total, 576.0);
}

#[test]
fn mixed_fonts_are_noted() {
    let two_fonts = "<a:p><a:r><a:rPr sz=\"2000\"><a:latin typeface=\"Arial\"/></a:rPr><a:t>one</a:t></a:r><a:r><a:rPr sz=\"2000\"><a:latin typeface=\"Courier\"/></a:rPr><a:t>two</a:t></a:r></a:p>";
    let got = run(&one(&text_box(2, "t", 0, 0, IN, IN, two_fonts)));
    assert!(notes_have(&got, "Slide 1: A text box mixes fonts"), "{:?}", got.notes);
}

// -- shapes ---------------------------------------------------------------------

#[test]
fn preset_shapes_keep_fill_line_and_theme_colours() {
    let ellipse = "<p:sp><p:nvSpPr><p:cNvPr id=\"2\" name=\"Dot\"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr><p:spPr><a:xfrm rot=\"5400000\"><a:off x=\"914400\" y=\"914400\"/><a:ext cx=\"914400\" cy=\"457200\"/></a:xfrm><a:prstGeom prst=\"ellipse\"><a:avLst/></a:prstGeom>\
        <a:solidFill><a:schemeClr val=\"accent1\"><a:lumMod val=\"50000\"/></a:schemeClr></a:solidFill><a:ln w=\"38100\"><a:solidFill><a:srgbClr val=\"00FF00\"/></a:solidFill><a:prstDash val=\"dash\"/></a:ln>\
        <a:effectLst><a:outerShdw blurRad=\"95250\" dist=\"95250\" dir=\"0\"><a:srgbClr val=\"000000\"/></a:outerShdw></a:effectLst></p:spPr></p:sp>";
    let tri = shape(3, "Tri", "triangle", 0, 0, IN, IN, &solid("0000FF"));
    let none = shape(4, "Frame", "rect", 0, 0, IN, IN, "<a:noFill/><a:ln w=\"19050\"><a:solidFill><a:srgbClr val=\"123456\"/></a:solidFill></a:ln>");
    let got = run(&one(&format!("{ellipse}{tri}{none}")));
    let bl = blocks(&got.course, 0);
    let e = &bl[0];
    assert!(matches!(e.kind, BlockKind::Shape { shape: ShapeKind::Circle, .. }));
    close(e.base.rotation, 90.0);
    let fill = e.base.fill.as_ref().unwrap().as_str().to_owned();
    assert!(fill.starts_with('#') && fill != "#4472c4", "{fill}: accent1 darkened");
    let b = e.base.border.as_ref().unwrap();
    close(b.width, 4.0);
    assert_eq!((b.color.as_str(), b.style), ("#00ff00", scormcraft_core::schema::BorderStyle::Dashed));
    let sh = e.base.shadow.as_ref().unwrap();
    close(sh.offset_x, 10.0);
    assert!(matches!(bl[1].kind, BlockKind::Shape { shape: ShapeKind::Triangle, .. }));
    assert_eq!(bl[2].base.fill.as_ref().unwrap().as_str(), "transparent");
    assert_eq!(bl[2].base.border.as_ref().unwrap().color.as_str(), "#123456");
}

#[test]
fn arrows_turn_and_unknown_presets_are_approximated_with_a_note() {
    let up = shape(2, "Up", "upArrow", IN, IN, IN, 2 * IN, &solid("FF0000"));
    let left = shape(3, "Left", "leftArrow", 0, 0, IN, IN, &solid("FF0000"));
    let cloud = shape(4, "Cloud", "cloud", 0, 0, IN, IN, &solid("FF0000"));
    let odd = shape(5, "Odd", "notAShape", 0, 0, IN, IN, &solid("FF0000"));
    let got = run(&one(&format!("{up}{left}{cloud}{odd}")));
    let bl = blocks(&got.course, 0);
    // An up arrow is a right arrow turned 270 degrees in a box of swapped sides.
    assert!(matches!(bl[0].kind, BlockKind::Shape { shape: ShapeKind::Arrow, .. }));
    close(bl[0].base.rotation, 270.0);
    close(bl[0].base.size.width, 192.0);
    close(bl[0].base.size.height, 96.0);
    close(bl[0].base.position.x + bl[0].base.size.width / 2.0, 96.0 + 48.0);
    assert!(bl[1].base.flip_h);
    // A preset with no shape of its own is drawn as vectors, in its colour.
    let BlockKind::Svg { markup: Some(m), .. } = &bl[2].kind else { panic!("{:?}", bl[2].kind) };
    assert!(m.contains("<path") && m.to_ascii_lowercase().contains("#ff0000"), "{m}");
    assert!(matches!(bl[3].kind, BlockKind::Shape { shape: ShapeKind::Rectangle, .. }));
    assert!(notes_have(&got, "\"notAShape\" shape was drawn as a rectangle"), "{:?}", got.notes);
    assert!(!notes_have(&got, "\"cloud\""), "{:?}", got.notes);
}

#[test]
fn dashed_and_arrowed_lines_are_drawn_as_vectors() {
    let line = format!(
        "<p:cxnSp><p:nvCxnSpPr><p:cNvPr id=\"2\" name=\"L\"/><p:cNvCxnSpPr/><p:nvPr/></p:nvCxnSpPr><p:spPr><a:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"{IN}\" cy=\"0\"/></a:xfrm><a:prstGeom prst=\"line\"><a:avLst/></a:prstGeom><a:ln w=\"38100\">{}<a:prstDash val=\"dash\"/><a:tailEnd type=\"triangle\"/></a:ln></p:spPr></p:cxnSp>",
        solid("FF0000")
    );
    let got = run(&one(&line));
    let BlockKind::Svg { markup: Some(svg), .. } = &blocks(&got.course, 0)[0].kind else { panic!("not a vector") };
    assert!(svg.contains("stroke-dasharray") && svg.matches("<polygon").count() == 1, "{svg}");
    assert!(!notes_have(&got, "arrowheads"), "{:?}", got.notes);
}

#[test]
fn chevrons_keep_their_outline() {
    let got = run(&one(&shape(2, "Step", "chevron", 0, 0, 2 * IN, IN, &solid("FF0000"))));
    let BlockKind::Svg { markup: Some(svg), .. } = &blocks(&got.course, 0)[0].kind else { panic!("not a vector: {:?}", got.notes) };
    assert!(svg.contains("points=\"0.0,0.0 144.0,0.0 192.0,48.0 144.0,96.0 0.0,96.0 48.0,48.0\""), "{svg}");
}

#[test]
fn lines_and_connectors_are_rotated_bars() {
    let line = |id: u32, cx: i64, cy: i64, w: i64, extra: &str| {
        format!(
            "<p:cxnSp><p:nvCxnSpPr><p:cNvPr id=\"{id}\" name=\"L{id}\"/><p:cNvCxnSpPr/><p:nvPr/></p:nvCxnSpPr><p:spPr><a:xfrm {extra}><a:off x=\"0\" y=\"0\"/><a:ext cx=\"{cx}\" cy=\"{cy}\"/></a:xfrm><a:prstGeom prst=\"line\"><a:avLst/></a:prstGeom>\
             <a:ln w=\"{w}\"><a:solidFill><a:srgbClr val=\"FF0000\"/></a:solidFill></a:ln></p:spPr></p:cxnSp>"
        )
    };
    let got = run(&one(&format!("{}{}{}", line(2, IN, 0, 38100, ""), line(3, IN, IN, 9525, ""), line(4, IN, IN, 9525, "flipV=\"1\""))));
    let bl = blocks(&got.course, 0);
    assert!(matches!(bl[0].kind, BlockKind::Shape { shape: ShapeKind::Rectangle, .. }));
    close(bl[0].base.size.width, 96.0);
    close(bl[0].base.size.height, 4.0);
    close(bl[0].base.rotation, 0.0);
    assert!(matches!(bl[1].kind, BlockKind::Shape { shape: ShapeKind::Line, .. }), "hairlines use the line shape");
    close(bl[1].base.size.width, 96.0 * 2f64.sqrt());
    close(bl[1].base.rotation, 45.0);
    close(bl[2].base.rotation, 315.0);
}

#[test]
fn freeform_shapes_become_rectangles_with_a_note() {
    let sp = "<p:sp><p:nvSpPr><p:cNvPr id=\"2\" name=\"Free\"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr><p:spPr><a:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"914400\" cy=\"914400\"/></a:xfrm><a:custGeom><a:pathLst/></a:custGeom><a:solidFill><a:srgbClr val=\"FF0000\"/></a:solidFill></p:spPr></p:sp>";
    let got = run(&one(sp));
    assert_eq!(blocks(&got.course, 0).len(), 1);
    assert!(notes_have(&got, "freeform"));
}

#[test]
fn gradient_fills_become_gradients() {
    let g = "<a:gradFill><a:gsLst><a:gs pos=\"0\"><a:srgbClr val=\"FF0000\"/></a:gs><a:gs pos=\"100000\"><a:srgbClr val=\"0000FF\"/></a:gs></a:gsLst><a:lin ang=\"0\"/></a:gradFill>";
    let got = run(&one(&shape(2, "G", "rect", 0, 0, IN, IN, g)));
    let b = &blocks(&got.course, 0)[0];
    assert!(matches!(&b.base.background, Some(Fill::LinearGradient { angle, stops }) if *angle == 90.0 && stops.len() == 2));
}

// -- groups ---------------------------------------------------------------------

fn group(id: u32, off: i64, ext: i64, ch_off: i64, ch_ext: i64, rot: i64, inner: &str) -> String {
    format!(
        "<p:grpSp><p:nvGrpSpPr><p:cNvPr id=\"{id}\" name=\"G{id}\"/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr><a:xfrm rot=\"{rot}\"><a:off x=\"{off}\" y=\"{off}\"/><a:ext cx=\"{ext}\" cy=\"{ext}\"/><a:chOff x=\"{ch_off}\" y=\"{ch_off}\"/><a:chExt cx=\"{ch_ext}\" cy=\"{ch_ext}\"/></a:xfrm></p:grpSpPr>{inner}</p:grpSp>"
    )
}

#[test]
fn groups_stay_groups_with_children_relative_to_them() {
    // A group at 1in with a 2in box showing a 4in child space (half scale).
    let child = shape(5, "In", "rect", 2 * IN, 2 * IN, IN, IN, &solid("FF0000"));
    let got = run(&one(&group(2, IN, 2 * IN, 0, 4 * IN, 600_000, &child)));
    let g = &blocks(&got.course, 0)[0];
    close(g.base.position.x, 96.0);
    close(g.base.size.width, 192.0);
    close(g.base.rotation, 10.0);
    let BlockKind::Group { children } = &g.kind else { panic!("not a group") };
    close(children[0].base.position.x, 96.0);
    close(children[0].base.size.width, 48.0);
}

#[test]
fn deeply_nested_groups_are_flattened_to_fit_the_schema() {
    let mut inner = shape(9, "Leaf", "rect", 3 * IN, 3 * IN, IN, IN, &solid("00FF00"));
    for i in 0..7 {
        inner = group(10 + i, 0, 10 * IN, 0, 10 * IN, 0, &inner);
    }
    let got = run(&one(&inner));
    let top = &blocks(&got.course, 0)[0];
    assert!(top.depth() <= 5);
    let mut leaf = top;
    let (mut x, mut depth) = (0.0, 0);
    while let BlockKind::Group { children } = &leaf.kind {
        x += leaf.base.position.x;
        leaf = &children[0];
        depth += 1;
    }
    assert_eq!(depth, 3, "three levels stay groups");
    close(x + leaf.base.position.x, 288.0);
    close(leaf.base.size.width, 96.0);
}

// -- pictures and media ---------------------------------------------------------------

fn with_png(shapes: &str) -> DeckSpec {
    DeckSpec::new(vec![SlideSpec::shapes(shapes).rel("rId5", "image", "../media/a.png")]).file("ppt/media/a.png", PNG)
}

#[test]
fn pictures_become_image_blocks_and_assets() {
    let got = run(&with_png(&picture(2, "Photo", "rId5", IN, IN, 2 * IN, IN, "")));
    assert_eq!(got.assets.len(), 1);
    let a = &got.assets[0];
    assert_eq!((a.mime_type.as_str(), a.bytes.as_slice(), a.source_path.as_str()), ("image/png", PNG, "ppt/media/a.png"));
    let b = &blocks(&got.course, 0)[0];
    let BlockKind::Image { src, alt, .. } = &b.kind else { panic!("not an image") };
    assert_eq!(src.as_str(), a.placeholder);
    assert_eq!(alt.get("en"), Some("alt Photo"));
    close(b.base.size.width, 192.0);
    assert!(b.base.clip.is_none());
}

#[test]
fn the_same_file_is_one_asset_and_resolve_points_blocks_at_the_upload() {
    let two = format!("{}{}", picture(2, "A", "rId5", 0, 0, IN, IN, ""), picture(3, "B", "rId5", IN, 0, IN, IN, ""));
    let mut got = run(&with_png(&two));
    assert_eq!(got.assets.len(), 1);
    let media = BTreeMap::from([(got.assets[0].placeholder.clone(), "assets/uploaded-1.png".to_owned())]);
    crate::resolve(&mut got.course, &media, &BTreeMap::new()).expect("still valid");
    let json = serde_json::to_string(&got.course).unwrap();
    assert!(!json.contains(crate::PLACEHOLDER_PREFIX), "every placeholder was swapped");
    assert_eq!(json.matches("assets/uploaded-1.png").count(), 2);
}

#[test]
fn cropped_pictures_are_laid_out_full_size_and_clipped_to_the_frame() {
    let crop = "<a:srcRect l=\"25000\" r=\"25000\" t=\"10000\"/>";
    let got = run(&with_png(&picture(2, "Crop", "rId5", IN, IN, 2 * IN, IN, crop)));
    let b = &blocks(&got.course, 0)[0];
    // Kept: 50% of the width, 90% of the height.
    close(b.base.size.width, 192.0 / 0.5);
    close(b.base.size.height, 96.0 / 0.9);
    close(b.base.position.x, 96.0 - 0.25 * 384.0);
    close(b.base.position.y, 96.0 - 0.1 * (96.0 / 0.9));
    let Some(ClipPath::Path { d }) = &b.base.clip else { panic!("no clip") };
    assert!(d.starts_with("M96.00 10.67 h192.00 v96.00 h-192.00"), "{d}");
}

#[test]
fn turned_cropped_pictures_keep_their_frame_and_crop_inside_it() {
    let crop = "<a:srcRect l=\"25000\" r=\"25000\" t=\"10000\"/>";
    let pic = picture(2, "Turned", "rId5", IN, IN, 2 * IN, IN, crop).replacen("<a:xfrm>", "<a:xfrm rot=\"5400000\">", 1);
    assert!(pic.contains("rot=\"5400000\""), "{pic}");
    let got = run(&with_png(&pic));
    let b = &blocks(&got.course, 0)[0];
    close(b.base.position.x, 96.0);
    close(b.base.size.width, 192.0);
    assert!(b.base.clip.is_none());
    let BlockKind::Image { crop: Some(c), .. } = &b.kind else { panic!("{:?}", b.kind) };
    close(c.x, 0.25);
    close(c.width, 0.5);
    close(c.height, 0.9);
    assert!(!notes_have(&got, "uncropped"));
}

#[test]
fn pictures_in_other_shapes_keep_their_mask() {
    let pic = picture(2, "Avatar", "rId5", 0, 0, IN, IN, "").replace("prst=\"rect\"", "prst=\"ellipse\"");
    let got = run(&with_png(&pic));
    assert!(matches!(blocks(&got.course, 0)[0].base.clip, Some(ClipPath::Preset { .. })));
}

#[test]
fn missing_or_unshowable_pictures_are_noted_and_skipped() {
    let spec = DeckSpec::new(vec![SlideSpec::shapes(&format!(
        "{}{}{}{}",
        picture(2, "Gone", "rId5", 0, 0, IN, IN, ""),
        picture(3, "Emf", "rId6", 0, 0, IN, IN, ""),
        picture(4, "Out", "rId7", 0, 0, IN, IN, ""),
        text_box(5, "t", 0, 0, IN, IN, &para("", "kept"))
    ))
    .rel("rId5", "image", "../media/gone.png")
    .rel("rId6", "image", "../media/x.emf")
    .rel("rId7", "image", "../../../../etc/passwd")])
    .file("ppt/media/x.emf", b"emf");
    let got = run(&spec);
    assert_eq!(blocks(&got.course, 0).len(), 1);
    assert!(got.assets.is_empty(), "{:?}", got.assets);
    assert!(notes_have(&got, "EMF"));
    assert!(got.notes.iter().filter(|n| n.contains("not in the deck")).count() == 1, "{:?}", got.notes);
}

fn media_pic(kind: &str, rid: &str, poster: &str) -> String {
    format!(
        "<p:pic><p:nvPicPr><p:cNvPr id=\"2\" name=\"M\"/><p:cNvPicPr/><p:nvPr><a:{kind} r:link=\"{rid}\"/></p:nvPr></p:nvPicPr><p:blipFill><a:blip r:embed=\"{poster}\"/></p:blipFill>\
         <p:spPr><a:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"{IN}\" cy=\"{IN}\"/></a:xfrm></p:spPr></p:pic>"
    )
}

#[test]
fn recorded_narration_becomes_the_slides_voiceover() {
    let mut s = SlideSpec::shapes(&media_pic("audioFile", "rId2", "rId5")).rel("rId2", "audio", "../media/talk.m4a").rel("rId5", "image", "../media/a.png");
    // `media_pic`'s shape id.
    let spid = media_pic("audioFile", "rId2", "rId5").split("cNvPr id=\"").nth(1).and_then(|t| t.split('"').next()).unwrap().to_owned();
    s.after = format!("<p:timing><p:tnLst><p:par><p:cTn nodeType=\"tmRoot\"><p:childTnLst><p:audio isNarration=\"1\"><p:cMediaNode><p:cTn id=\"9\"/><p:tgtEl><p:spTgt spid=\"{spid}\"/></p:tgtEl></p:cMediaNode></p:audio></p:childTnLst></p:cTn></p:par></p:tnLst></p:timing>");
    let got = run(&DeckSpec::new(vec![s]).file("ppt/media/talk.m4a", b"m4a").file("ppt/media/a.png", PNG));
    assert!(blocks(&got.course, 0).is_empty(), "no speaker icon on the slide");
    let course = serde_json::to_value(&got.course).unwrap();
    let audio = &course["scenes"][0]["slides"][0]["audio"];
    assert!(audio["src"].to_string().contains("talk.m4a"), "{audio}");
}

#[test]
fn audio_and_video_become_media_blocks() {
    let spec = DeckSpec::new(vec![
        SlideSpec::shapes(&media_pic("videoFile", "rId2", "rId5")).rel("rId2", "video", "../media/clip.mp4").rel("rId5", "image", "../media/a.png"),
        SlideSpec::shapes(&media_pic("audioFile", "rId2", "rId5")).rel("rId2", "audio", "../media/song.mp3").rel("rId5", "image", "../media/a.png"),
        SlideSpec::shapes(&media_pic("videoFile", "rId2", "rId5")).external("rId2", "video", "https://www.youtube.com/watch?v=abc").rel("rId5", "image", "../media/a.png"),
    ])
    .file("ppt/media/clip.mp4", b"mp4")
    .file("ppt/media/song.mp3", b"mp3")
    .file("ppt/media/a.png", PNG);
    let got = run(&spec);
    let video = &blocks(&got.course, 0)[0];
    assert!(matches!(&video.kind, BlockKind::Video { provider: VideoProvider::SelfHosted, .. }));
    assert!(matches!(&blocks(&got.course, 1)[0].kind, BlockKind::Audio { .. }));
    let BlockKind::Video { src, provider, .. } = &blocks(&got.course, 2)[0].kind else { panic!("not video") };
    assert_eq!((src.as_str(), *provider), ("https://www.youtube.com/watch?v=abc", VideoProvider::Youtube));
    let mimes: Vec<_> = got.assets.iter().map(|a| a.mime_type.as_str()).collect();
    assert_eq!(mimes, ["video/mp4", "audio/mpeg"], "posters of media are not uploaded");
}

// -- background, master shapes, notes -------------------------------------------------

#[test]
fn backgrounds_come_from_the_slide_then_the_layout_then_the_master() {
    let mut own = SlideSpec::shapes("");
    own.bg = "<p:bg><p:bgPr><a:solidFill><a:srgbClr val=\"0A0A0A\"/></a:solidFill><a:effectLst/></p:bgPr></p:bg>".into();
    let mut picture_bg = SlideSpec::shapes("").rel("rId5", "image", "../media/a.png");
    picture_bg.bg = "<p:bg><p:bgPr><a:blipFill><a:blip r:embed=\"rId5\"/><a:stretch><a:fillRect/></a:stretch></a:blipFill></p:bgPr></p:bg>".into();
    let mut gradient = SlideSpec::shapes("");
    gradient.bg = "<p:bg><p:bgPr><a:gradFill><a:gsLst><a:gs pos=\"0\"><a:srgbClr val=\"000000\"/></a:gs><a:gs pos=\"100000\"><a:srgbClr val=\"FFFFFF\"/></a:gs></a:gsLst><a:lin ang=\"5400000\"/></a:gradFill></p:bgPr></p:bg>".into();
    let got = run(&DeckSpec::new(vec![own, SlideSpec::shapes(""), picture_bg, gradient]).file("ppt/media/a.png", PNG));
    let s: Vec<_> = got.course.slides().collect();
    assert_eq!(s[0].base.background.as_ref().unwrap().color.as_ref().unwrap().as_str(), "#0a0a0a");
    assert_eq!(s[1].base.background.as_ref().unwrap().color.as_ref().unwrap().as_str(), "#ffffff", "the master's bg1");
    let img = s[2].base.background.as_ref().unwrap().image.as_deref().unwrap();
    assert_eq!(img, got.assets[0].placeholder);
    assert!(s[3].base.background_stack.is_some());
}

#[test]
fn master_and_layout_shapes_show_unless_the_slide_hides_them() {
    let mut spec = DeckSpec::new(vec![SlideSpec::shapes(""), SlideSpec { attrs: "showMasterSp=\"0\"".into(), ..Default::default() }]);
    spec.master_shapes = shape(20, "Logo", "rect", 0, 0, IN, IN, &solid("123456"));
    spec.layout_shapes = shape(21, "Rule", "rect", 0, IN, IN, IN, &solid("654321"));
    let got = run(&spec);
    assert_eq!(blocks(&got.course, 0).len(), 2);
    let order: Vec<_> = blocks(&got.course, 0).iter().map(|b| b.base.name.clone().unwrap()).collect();
    assert_eq!(order, ["Logo", "Rule"], "master under layout");
    assert!(blocks(&got.course, 1).is_empty());
}

#[test]
fn speaker_notes_become_slide_notes() {
    let mut s = SlideSpec::shapes(&text_box(2, "t", 0, 0, IN, IN, &para("", "x")));
    s.notes = Some("Welcome everyone.\nSecond paragraph & more".into());
    let got = run(&DeckSpec::new(vec![s, SlideSpec::shapes("")]));
    let slides: Vec<_> = got.course.slides().collect();
    assert_eq!(slides[0].base.notes.as_deref(), Some("Welcome everyone.\nSecond paragraph & more"));
    assert_eq!(slides[1].base.notes, None);
}

#[test]
fn empty_notes_are_not_notes() {
    let mut s = SlideSpec::shapes("");
    s.notes = Some(String::new());
    let got = run(&DeckSpec::new(vec![s]));
    assert_eq!(got.course.slides().next().unwrap().base.notes, None);
}

// -- transitions, animations and links ---------------------------------------------------

#[test]
fn transitions_map_and_unknown_ones_are_noted() {
    let mut a = SlideSpec::shapes("");
    a.after = "<p:transition spd=\"med\" advTm=\"4000\"><p:push dir=\"u\"/></p:transition>".into();
    let mut b = SlideSpec::shapes("");
    b.after = "<p:transition><p:checker/></p:transition>".into();
    let got = run(&DeckSpec::new(vec![a, b]));
    let s: Vec<_> = got.course.slides().collect();
    let t = s[0].base.transition.as_ref().unwrap();
    assert_eq!((t.kind, t.duration), (TransitionType::SlideUp, 750.0));
    assert_eq!(s[0].base.advance_delay_ms, 4000);
    assert_eq!(s[0].base.advance_behavior, scormcraft_core::schema::AdvanceBehavior::Auto);
    assert!(s[1].base.transition.is_none());
    assert!(notes_have(&got, "\"checker\" transition is not supported"));
}

fn effect_par(preset: u32, class: &str, subtype: u32, node: &str, spid: u32, delay: u32, dur: u32) -> String {
    format!(
        "<p:par><p:cTn fill=\"hold\"><p:stCondLst><p:cond delay=\"indefinite\"/></p:stCondLst><p:childTnLst><p:par><p:cTn fill=\"hold\"><p:stCondLst><p:cond delay=\"0\"/></p:stCondLst><p:childTnLst>\
         <p:par><p:cTn presetID=\"{preset}\" presetClass=\"{class}\" presetSubtype=\"{subtype}\" nodeType=\"{node}\"><p:stCondLst><p:cond delay=\"{delay}\"/></p:stCondLst><p:childTnLst>\
         <p:set><p:cBhvr><p:cTn dur=\"1\"/><p:tgtEl><p:spTgt spid=\"{spid}\"/></p:tgtEl></p:cBhvr></p:set>\
         <p:animEffect><p:cBhvr><p:cTn dur=\"{dur}\"/><p:tgtEl><p:spTgt spid=\"{spid}\"/></p:tgtEl></p:cBhvr></p:animEffect></p:childTnLst></p:cTn></p:par></p:childTnLst></p:cTn></p:par></p:childTnLst></p:cTn></p:par>"
    )
}

#[test]
fn entrance_animations_become_timeline_entries_on_the_right_blocks() {
    let shapes = format!("{}{}{}", text_box(2, "A", 0, 0, IN, IN, &para("", "a")), text_box(3, "B", IN, 0, IN, IN, &para("", "b")), shape(4, "C", "rect", 2 * IN, 0, IN, IN, &solid("FF0000")));
    let timing = format!(
        "<p:timing><p:tnLst><p:par><p:cTn nodeType=\"tmRoot\"><p:childTnLst><p:seq><p:cTn nodeType=\"mainSeq\"><p:childTnLst>{}{}{}</p:childTnLst></p:cTn></p:seq></p:childTnLst></p:cTn></p:par></p:tnLst></p:timing>",
        effect_par(10, "entr", 0, "clickEffect", 2, 0, 500),
        effect_par(2, "entr", 8, "clickEffect", 3, 0, 1000),
        effect_par(5, "emph", 0, "clickEffect", 4, 0, 500)
    );
    let mut s = SlideSpec::shapes(&shapes);
    s.after = timing;
    let got = run(&DeckSpec::new(vec![s]));
    let slide = got.course.slides().next().unwrap();
    let tl = slide.base.timeline.as_ref().expect("timeline");
    let ids: Vec<_> = slide.base.blocks.iter().map(|b| b.base.id.clone()).collect();
    assert_eq!(tl.entries.len(), 2);
    assert_eq!((tl.entries[0].object_id.clone(), tl.entries[0].animation, tl.entries[0].start_time, tl.entries[0].duration), (ids[0].clone(), AnimationType::FadeIn, 2.0, 500.0));
    assert_eq!((tl.entries[1].object_id.clone(), tl.entries[1].animation, tl.entries[1].start_time), (ids[1].clone(), AnimationType::SlideRight, 504.0));
    close(tl.duration, 1504.0);
    // One wait per click step; the step with only an emphasis effect adds none.
    let waits: Vec<_> = tl.cue_points.iter().map(|c| (c.time, c.wait_for_click)).collect();
    assert_eq!(waits, [(1.0, true), (503.0, true)]);
    assert!(notes_have(&got, "emphasis effects are not supported"));
}

#[test]
fn smartart_is_drawn_from_its_saved_drawing() {
    let frame = format!(
        "<p:graphicFrame><p:nvGraphicFramePr><p:cNvPr id=\"2\" name=\"Diagram\"/><p:cNvGraphicFramePr/><p:nvPr/></p:nvGraphicFramePr><p:xfrm><a:off x=\"{IN}\" y=\"{IN}\"/><a:ext cx=\"{w}\" cy=\"{IN}\"/></p:xfrm>\
         <a:graphic><a:graphicData uri=\"http://schemas.openxmlformats.org/drawingml/2006/diagram\"><dgm:relIds xmlns:dgm=\"d\" r:dm=\"rIdD\"/></a:graphicData></a:graphic></p:graphicFrame>",
        w = 2 * IN
    );
    let data = "<dgm:dataModel xmlns:dgm=\"d\" xmlns:a=\"a\"><dgm:extLst><a:ext><dsp:dataModelExt xmlns:dsp=\"s\" relId=\"rIdW\"/></a:ext></dgm:extLst></dgm:dataModel>";
    let drawing = format!(
        "<dsp:drawing xmlns:dsp=\"s\" xmlns:a=\"a\"><dsp:spTree><dsp:nvGrpSpPr/><dsp:grpSpPr/><dsp:sp><dsp:nvSpPr><dsp:cNvPr id=\"0\" name=\"\"/><dsp:cNvSpPr/></dsp:nvSpPr>\
         <dsp:spPr><a:xfrm><a:off x=\"{IN}\" y=\"0\"/><a:ext cx=\"{IN}\" cy=\"{IN}\"/></a:xfrm><a:prstGeom prst=\"rect\"/><a:solidFill><a:srgbClr val=\"00FF00\"/></a:solidFill></dsp:spPr>\
         <dsp:txBody><a:bodyPr/><a:p><a:r><a:t>Plan</a:t></a:r></a:p></dsp:txBody></dsp:sp></dsp:spTree></dsp:drawing>"
    );
    let spec = DeckSpec::new(vec![SlideSpec::shapes(&frame).rel("rIdD", "diagramData", "../diagrams/data1.xml").rel("rIdW", "diagramDrawing", "../diagrams/drawing1.xml")])
        .file("ppt/diagrams/data1.xml", data.as_bytes())
        .file("ppt/diagrams/drawing1.xml", drawing.as_bytes());
    let got = run(&spec);
    let group = &blocks(&got.course, 0)[0];
    let BlockKind::Group { children } = &group.kind else { panic!("{:?}", group.kind) };
    assert_eq!(children.len(), 1, "a box with its text");
    close(children[0].base.position.x, group.base.size.width / 2.0);
    assert_eq!(html(&children[0]), "<p>Plan</p>");
}

#[test]
fn common_charts_are_redrawn_from_their_cached_values() {
    let pts = |v: &[&str]| v.iter().enumerate().map(|(i, v)| format!("<c:pt idx=\"{i}\"><c:v>{v}</c:v></c:pt>")).collect::<String>();
    let frame = "<p:graphicFrame><p:nvGraphicFramePr><p:cNvPr id=\"3\" name=\"Chart\"/><p:cNvGraphicFramePr/><p:nvPr/></p:nvGraphicFramePr><p:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"3657600\" cy=\"2743200\"/></p:xfrm>\
        <a:graphic><a:graphicData uri=\"http://schemas.openxmlformats.org/drawingml/2006/chart\"><c:chart xmlns:c=\"c\" r:id=\"rIdC\"/></a:graphicData></a:graphic></p:graphicFrame>";
    for (element, marks) in [("barChart", "<rect"), ("lineChart", "<polyline"), ("areaChart", "<polygon"), ("pieChart", "<path")] {
        let xml = format!(
            "<c:chartSpace xmlns:c=\"c\" xmlns:a=\"a\"><c:chart><c:plotArea><c:{element}><c:ser><c:tx><c:strRef><c:strCache>{}</c:strCache></c:strRef></c:tx>\
             <c:cat><c:strRef><c:strCache>{}</c:strCache></c:strRef></c:cat><c:val><c:numRef><c:numCache>{}</c:numCache></c:numRef></c:val></c:ser></c:{element}></c:plotArea><c:legend/></c:chart></c:chartSpace>",
            pts(&["Sales &lt;net&gt;"]),
            pts(&["North", "South"]),
            pts(&["3", "7"]),
        );
        let spec = DeckSpec::new(vec![SlideSpec::shapes(frame).rel("rIdC", "chart", "../charts/chart1.xml")]).file("ppt/charts/chart1.xml", xml.as_bytes());
        let got = run(&spec);
        let BlockKind::Svg { markup: Some(svg), .. } = &blocks(&got.course, 0)[0].kind else { panic!("{element}") };
        let doc = roxmltree::Document::parse(svg).unwrap_or_else(|e| panic!("{element}: {e}"));
        assert!(svg.contains(marks) && svg.contains("North"), "{element}: {svg}");
        // Names from the deck stay text, never markup.
        assert!(doc.descendants().all(|n| n.tag_name().name() != "net"));
        assert!(notes_have(&got, "redrawn from its data"));
    }
}

#[test]
fn highlighted_text_keeps_its_marker_colour() {
    let body = "<a:p><a:r><a:rPr><a:highlight><a:srgbClr val=\"FFFF00\"/></a:highlight></a:rPr><a:t>Long Beach</a:t></a:r></a:p>";
    let got = run(&one(&text_box(2, "T", IN, IN, 2 * IN, IN, body)));
    let text = html(&blocks(&got.course, 0)[0]);
    assert!(text.contains("background-color:#ffff00"), "{text}");
}

#[test]
fn paragraphs_are_spaced_as_the_deck_says_not_as_a_browser_would() {
    let body = "<a:p><a:r><a:t>One</a:t></a:r></a:p><a:p><a:pPr><a:spcBef><a:spcPts val=\"1800\"/></a:spcBef></a:pPr><a:r><a:t>Two</a:t></a:r></a:p>";
    let got = run(&one(&text_box(2, "T", IN, IN, 2 * IN, IN, body)));
    let text = html(&blocks(&got.course, 0)[0]);
    assert!(text.starts_with("<p style=\"margin-top:0px;margin-bottom:0px\">"), "{text}");
    // 18pt is 24px on a 1280px stage.
    assert!(text.contains("margin-top:24px;margin-bottom:0px\">Two"), "{text}");
}

#[test]
fn links_become_click_triggers() {
    let link = |id: u32, name: &str, hl: &str| {
        format!(
            "<p:sp><p:nvSpPr><p:cNvPr id=\"{id}\" name=\"{name}\">{hl}</p:cNvPr><p:cNvSpPr/><p:nvPr/></p:nvSpPr><p:spPr><a:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"{IN}\" cy=\"{IN}\"/></a:xfrm><a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom>{}</p:spPr></p:sp>",
            solid("FF0000")
        )
    };
    let shapes = format!(
        "{}{}{}{}{}",
        link(2, "web", "<a:hlinkClick r:id=\"rIdU\"/>"),
        link(3, "jump", "<a:hlinkClick r:id=\"rIdS\" action=\"ppaction://hlinksldjump\"/>"),
        link(4, "next", "<a:hlinkClick r:id=\"\" action=\"ppaction://hlinkshowjump?jump=nextslide\"/>"),
        link(5, "plain", "<a:hlinkClick r:id=\"rIdH\"/>"),
        link(6, "last", "<a:hlinkClick r:id=\"\" action=\"ppaction://hlinkshowjump?jump=lastslide\"/>")
    );
    let first = SlideSpec::shapes(&shapes)
        .external("rIdU", "hyperlink", "https://example.com/page")
        .rel("rIdS", "slide", "slide2.xml")
        .external("rIdH", "hyperlink", "http://insecure.example/");
    let got = run(&DeckSpec::new(vec![first, SlideSpec::shapes("")]));
    let slides: Vec<_> = got.course.slides().collect();
    let t = &slides[0].base.triggers;
    assert_eq!(t.len(), 4);
    let block = |name: &str| slides[0].base.blocks.iter().find(|b| b.base.name.as_deref() == Some(name)).unwrap().base.id.clone();
    let action = |i: usize| (&t[i].event, &t[i].actions[0]);
    assert_eq!(action(0), (&TriggerEvent::Click { target_id: block("web") }, &TriggerAction::OpenUrl { url: "https://example.com/page".into(), target: scormcraft_core::schema::LinkTarget::Blank }));
    assert_eq!(action(1), (&TriggerEvent::Click { target_id: block("jump") }, &TriggerAction::GoToSlide { slide_id: slides[1].base.id.clone() }));
    assert_eq!(action(2).1, &TriggerAction::NextSlide);
    assert_eq!(action(3).1, &TriggerAction::GoToSlide { slide_id: slides[1].base.id.clone() });
    assert!(notes_have(&got, "only https links are kept"));
}

#[test]
fn text_links_keep_https_and_jump_links_make_the_box_clickable() {
    let body = "<a:p><a:r><a:rPr><a:hlinkClick r:id=\"rIdU\"/></a:rPr><a:t>site</a:t></a:r><a:r><a:rPr><a:hlinkClick r:id=\"rIdS\" action=\"ppaction://hlinksldjump\"/></a:rPr><a:t> next</a:t></a:r></a:p>";
    let first = SlideSpec::shapes(&text_box(2, "t", 0, 0, IN, IN, body)).external("rIdU", "hyperlink", "https://example.com/").rel("rIdS", "slide", "slide2.xml");
    let got = run(&DeckSpec::new(vec![first, SlideSpec::shapes("")]));
    let s = got.course.slides().next().unwrap();
    assert!(html(&s.base.blocks[0]).contains("<a href=\"https://example.com/\">site</a>"));
    assert_eq!(s.base.triggers.len(), 1);
    assert!(matches!(s.base.triggers[0].actions[0], TriggerAction::GoToSlide { .. }));
}

// -- tables and charts -------------------------------------------------------------------

#[test]
fn styled_tables_keep_cells_colours_and_merges() {
    let cell = |attrs: &str, text: &str| format!("<a:tc {attrs}><a:txBody><a:p><a:r><a:t>{text}</a:t></a:r></a:p></a:txBody><a:tcPr/></a:tc>");
    let red = "<a:tc><a:txBody><a:p/></a:txBody><a:tcPr><a:solidFill><a:srgbClr val=\"FF0000\"/></a:solidFill></a:tcPr></a:tc>";
    let table = format!(
        "<p:graphicFrame><p:nvGraphicFramePr><p:cNvPr id=\"2\" name=\"Table\"/><p:cNvGraphicFramePr/><p:nvPr/></p:nvGraphicFramePr><p:xfrm><a:off x=\"{IN}\" y=\"{IN}\"/><a:ext cx=\"{w}\" cy=\"{w}\"/></p:xfrm>\
         <a:graphic><a:graphicData uri=\"http://schemas.openxmlformats.org/drawingml/2006/table\"><a:tbl><a:tblPr firstRow=\"1\" bandRow=\"1\"><a:tableStyleId>{{5C22544A-7EE6-4342-B048-85BDC9FD1C3A}}</a:tableStyleId></a:tblPr>\
         <a:tblGrid><a:gridCol w=\"{IN}\"/><a:gridCol w=\"{IN}\"/></a:tblGrid><a:tr h=\"{IN}\">{head}{merged}</a:tr><a:tr h=\"{IN}\">{a}{red}</a:tr></a:tbl></a:graphicData></a:graphic></p:graphicFrame>",
        w = 2 * IN,
        head = cell("gridSpan=\"2\"", "Head"),
        merged = cell("hMerge=\"1\"", ""),
        a = cell("", "a"),
    );
    let got = run(&one(&table));
    let group = &blocks(&got.course, 0)[0];
    let BlockKind::Group { children } = &group.kind else { panic!("{:?}", group.kind) };
    let boxes: Vec<_> = children.iter().filter(|b| matches!(b.kind, BlockKind::Shape { .. })).collect();
    assert_eq!(boxes.len(), 3, "the merged-away cell is not drawn");
    close(boxes[0].base.size.width, group.base.size.width);
    close(boxes[1].base.position.x, 0.0);
    close(boxes[1].base.position.y, boxes[0].base.size.height);
    assert_ne!(boxes[0].base.fill, boxes[1].base.fill, "header and body colours");
    assert_eq!(boxes[2].base.fill, Some(scormcraft_core::Color::hex("#ff0000")), "a cell's own fill wins");
    assert!(boxes[0].base.border.is_some());
    assert!(notes_have(&got, "style colours were approximated"));
}

#[test]
fn tables_become_groups_and_charts_a_note() {
    let table = "<p:graphicFrame><p:nvGraphicFramePr><p:cNvPr id=\"2\" name=\"Table\"/><p:cNvGraphicFramePr/><p:nvPr/></p:nvGraphicFramePr><p:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"3657600\" cy=\"914400\"/></p:xfrm>\
        <a:graphic><a:graphicData uri=\"http://schemas.openxmlformats.org/drawingml/2006/table\"><a:tbl><a:tblPr firstRow=\"1\"/><a:tblGrid><a:gridCol w=\"1828800\"/><a:gridCol w=\"1828800\"/></a:tblGrid><a:tr h=\"457200\"><a:tc><a:txBody><a:p><a:r><a:t>Name</a:t></a:r></a:p></a:txBody></a:tc><a:tc><a:txBody><a:p><a:r><a:t>Score &amp; more</a:t></a:r></a:p></a:txBody></a:tc></a:tr>\
        <a:tr h=\"457200\"><a:tc><a:txBody><a:p><a:r><a:t>Ada</a:t></a:r></a:p></a:txBody></a:tc><a:tc><a:txBody><a:p><a:r><a:t>10</a:t></a:r></a:p></a:txBody></a:tc></a:tr></a:tbl></a:graphicData></a:graphic></p:graphicFrame>";
    let chart = "<p:graphicFrame><p:nvGraphicFramePr><p:cNvPr id=\"3\" name=\"Chart\"/><p:cNvGraphicFramePr/><p:nvPr/></p:nvGraphicFramePr><p:xfrm><a:off x=\"0\" y=\"914400\"/><a:ext cx=\"3657600\" cy=\"914400\"/></p:xfrm>\
        <a:graphic><a:graphicData uri=\"http://schemas.openxmlformats.org/drawingml/2006/chart\"><c:chart xmlns:c=\"http://schemas.openxmlformats.org/drawingml/2006/chart\" r:id=\"rIdC\"/></a:graphicData></a:graphic></p:graphicFrame>";
    let chart_xml = "<c:chartSpace xmlns:c=\"c\" xmlns:a=\"a\"><c:chart><c:title><c:tx><c:rich><a:p><a:r><a:t>Sales by region</a:t></a:r></a:p></c:rich></c:tx></c:title></c:chart></c:chartSpace>";
    let spec = DeckSpec::new(vec![SlideSpec::shapes(&format!("{table}{chart}")).rel("rIdC", "chart", "../charts/chart1.xml")]).file("ppt/charts/chart1.xml", chart_xml.as_bytes());
    let got = run(&spec);
    let bl = blocks(&got.course, 0);
    // No table style and no cell fills: a group holding the four texts.
    let BlockKind::Group { children } = &bl[0].kind else { panic!("{:?}", bl[0].kind) };
    let texts: Vec<_> = children.iter().map(html).collect();
    assert_eq!(texts, ["<p>Name</p>", "<p>Score &amp; more</p>", "<p>Ada</p>", "<p>10</p>"]);
    assert_eq!(html(&bl[1]), "<p>[Chart: Sales by region]</p>");
    assert!(notes_have(&got, "chart \"Sales by region\" was not imported"));
}

// -- robustness -------------------------------------------------------------------------

#[test]
fn recognises_decks_and_refuses_everything_else() {
    let deck = one("").zip();
    assert!(is_pptx(&deck));
    assert!(!is_pptx(&crate::archive::testing::zip_of(&[("imsmanifest.xml", b"<manifest/>")])));
    assert!(!is_pptx(b"not a zip"));
    assert!(!is_pptx(b"PK\x03\x04 broken"));
    assert!(matches!(import(&crate::archive::testing::zip_of(&[("x.txt", b"hi")])), Err(ImportError::NotPptx(_))));
    assert!(matches!(import(b"not a zip"), Err(ImportError::NotAZip(_))));
    assert!(matches!(import(&vec![0u8; crate::MAX_INPUT_BYTES + 1]), Err(ImportError::TooLarge)));
}

#[test]
fn decks_without_slides_are_refused() {
    let mut spec = one("");
    spec.slides.clear();
    assert!(matches!(import(&spec.zip()), Err(ImportError::Empty)));
}

#[test]
fn zip_slip_entries_are_refused() {
    let spec = one("").file("../evil.xml", b"x");
    // The builder's zip writer keeps the name as given.
    assert!(matches!(import(&spec.zip()), Err(ImportError::UnsafePath(_))));
}

#[test]
fn unknown_elements_and_alternate_content_are_ignored() {
    let shapes = format!(
        "<p:futureThing><p:deep/></p:futureThing><mc:AlternateContent xmlns:mc=\"http://schemas.openxmlformats.org/markup-compatibility/2006\"><mc:Choice Requires=\"x\"><p:weird/></mc:Choice><mc:Fallback>{}</mc:Fallback></mc:AlternateContent>",
        text_box(2, "fallback", 0, 0, IN, IN, &para("", "shown"))
    );
    let got = run(&one(&shapes));
    assert_eq!(html(&blocks(&got.course, 0)[0]), "<p>shown</p>");
}

#[test]
fn a_flood_of_shapes_is_capped_at_the_schema_limit() {
    let many: String = (0..600).map(|i| shape(i + 2, "s", "rect", 0, 0, IN, IN, &solid("FF0000"))).collect();
    let got = run(&one(&many));
    assert_eq!(blocks(&got.course, 0).len(), 500);
    assert!(notes_have(&got, "only the first 500 objects"));
}

#[test]
fn broken_parts_are_skipped_not_fatal() {
    let mut spec = DeckSpec::new(vec![SlideSpec::shapes(&text_box(2, "t", 0, 0, IN, IN, &para("", "kept"))), SlideSpec::shapes("")]);
    spec.slides[1].shapes = String::new();
    let good = spec.zip();
    // Replace slide 2 by something that is not XML.
    let pkg = crate::archive::Package::read(&good).unwrap();
    let mut files: Vec<(String, Vec<u8>)> = Vec::new();
    for name in ["[Content_Types].xml", "_rels/.rels", "docProps/core.xml", "ppt/presentation.xml", "ppt/_rels/presentation.xml.rels", "ppt/theme/theme1.xml", "ppt/slideMasters/slideMaster1.xml", "ppt/slideMasters/_rels/slideMaster1.xml.rels", "ppt/slideLayouts/slideLayout1.xml", "ppt/slideLayouts/_rels/slideLayout1.xml.rels", "ppt/slides/slide1.xml", "ppt/slides/_rels/slide1.xml.rels", "ppt/slides/_rels/slide2.xml.rels"] {
        files.push((name.into(), pkg.get(name).unwrap().to_vec()));
    }
    files.push(("ppt/slides/slide2.xml".into(), b"<not xml".to_vec()));
    let refs: Vec<(&str, &[u8])> = files.iter().map(|(n, b)| (n.as_str(), b.as_slice())).collect();
    let got = import(&crate::archive::testing::zip_of(&refs)).unwrap();
    assert_eq!(got.course.slides().count(), 1);
    assert!(notes_have(&got, "Slide 2: its XML could not be read"));
}

// -- bounded nesting -------------------------------------------------------------------

/// Run `f` on a thread with a 2 MB stack (what a server worker gets), so a
/// walk that followed the file's own depth would abort the whole test run.
fn on_small_stack<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    std::thread::Builder::new().stack_size(2048 * 1024).spawn(f).unwrap().join().unwrap()
}

fn nested_groups(n: usize) -> String {
    let mut inner = shape(9, "Leaf", "rect", 0, 0, IN, IN, &solid("00FF00"));
    for i in 0..n {
        inner = group(10 + i as u32, 0, 10 * IN, 0, 10 * IN, 0, &inner);
    }
    inner
}

#[test]
fn groups_nested_past_the_walk_limit_are_trimmed_not_recursed_into() {
    let zip = one(&nested_groups(80)).zip();
    let got = on_small_stack(move || import(&zip)).expect("imports, trimmed");
    assert!(notes_have(&got, "nested too deeply"), "{:?}", got.notes);
}

#[test]
fn xml_nested_past_the_depth_limit_is_refused_cleanly() {
    for n in [150, 900, 5_000] {
        let zip = one(&nested_groups(n)).zip();
        let got = on_small_stack(move || import(&zip));
        assert!(matches!(got, Err(ImportError::Empty | ImportError::NotPptx(_) | ImportError::Invalid { .. })), "{n}: {got:?}");
    }
}

#[test]
fn deep_alternate_content_and_unscaled_groups_are_bounded_too() {
    let zip = {
        let mut inner = String::from("<p:sp/>");
        for _ in 0..40 {
            inner = format!("<p:grpSp>{inner}</p:grpSp>");
        }
        for _ in 0..20 {
            inner = format!("<mc:AlternateContent><mc:Fallback>{inner}</mc:Fallback></mc:AlternateContent>");
        }
        one(&inner).zip()
    };
    let got = on_small_stack(move || import(&zip));
    assert!(got.is_ok() || matches!(got, Err(ImportError::Empty | ImportError::Invalid { .. })), "{got:?}");
}

#[test]
fn click_an_object_animations_become_layers_and_triggers() {
    let shapes = format!("{}{}", text_box(2, "Button", 0, 0, IN, IN, &para("", "Show")), text_box(3, "Popup", IN, 0, IN, IN, &para("", "Hi")));
    let step = |class: &str| effect_par(10, class, 0, "clickEffect", 3, 0, 500);
    let timing = format!(
        "<p:timing><p:tnLst><p:par><p:cTn nodeType=\"tmRoot\"><p:childTnLst><p:seq><p:cTn nodeType=\"interactiveSeq\"><p:stCondLst><p:cond evt=\"onClick\" delay=\"0\"><p:tgtEl><p:spTgt spid=\"2\"/></p:tgtEl></p:cond></p:stCondLst><p:childTnLst>{}{}</p:childTnLst></p:cTn></p:seq></p:childTnLst></p:cTn></p:par></p:tnLst></p:timing>",
        step("entr"),
        step("exit")
    );
    let mut s = SlideSpec::shapes(&shapes);
    s.after = timing;
    let got = run(&DeckSpec::new(vec![s]));
    let slide = got.course.slides().next().unwrap();
    assert_eq!(slide.base.blocks.len(), 1, "the popup left the slide for its layer");
    let [layer] = &slide.base.layers[..] else { panic!("{:?}", slide.base.layers) };
    assert!(!layer.visible);
    assert_eq!(layer.timeline.as_ref().unwrap().entries.len(), 1);
    assert_eq!(got.course.variables.len(), 1);
    // The second step is listed first, so one click runs one step.
    let actions: Vec<_> = slide.base.triggers.iter().map(|t| (t.conditions.len(), t.actions[0].clone())).collect();
    assert_eq!(actions, [(1, TriggerAction::HideLayer { layer_id: layer.id.clone() }), (1, TriggerAction::ShowLayer { layer_id: layer.id.clone() })]);
}
