//! Part artwork: an import with `keep_artwork` records the cut contours'
//! colours and the unselected elements on each part, and SVG exports write
//! them back, moved with each placement.
use nestbolt_core::artwork::{FillRule, Paint, svg_color};
use nestbolt_core::curves::{Affine, Point, Segment};
use nestbolt_core::import::Options;
use nestbolt_core::project::{Library, Request};
use nestbolt_validator::job::{Layout, Placement, Sheet};
use nestbolt_validator::{RigidTransform, Units};
use serde_json::json;

/// A 60 x 40 mm plate: green outline, a red round hole and an orange square
/// hole, a blue score line and arc, a black engraved frame (even-odd) and a
/// filled and stroked badge.
const PLATE: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="60mm" height="40mm" viewBox="0 0 60 40">
<path fill="none" stroke="#00a000" d="M0,0H60V40H0Z"/>
<circle fill="none" stroke="#ff0000" cx="15" cy="20" r="5"/>
<path fill="none" stroke="#ff8000" d="M35,15H50V25H35Z"/>
<path fill="none" stroke="#0000ff" d="M5,35H55"/>
<path fill="none" stroke="#0000ff" d="M20,32 A4,4 0 0 1 28,32"/>
<path fill="#000000" fill-rule="evenodd" stroke="none" d="M40,3H55V10H40Z M43,5H52V8H43Z"/>
<path fill="#000000" stroke="#333333" d="M5,3H12V8H5Z"/>
</svg>"##;

const CUT_COLORS: [&str; 3] = ["#00a000", "#ff0000", "#ff8000"];
const SHEET_HEIGHT_MM: f64 = 200.0;

fn import_with(name: &str, svg: &str, colors: &[&str], keep_artwork: bool) -> Library {
    let options = Options {
        colors: Some(colors.iter().map(|c| c.to_string()).collect()),
        keep_artwork,
        ..Options::default()
    };
    Library::import(&[(name.into(), svg.into())], &options).unwrap()
}

fn import_named(name: &str, svg: &str, keep_artwork: bool) -> Library {
    import_with(name, svg, &CUT_COLORS, keep_artwork)
}

fn import(svg: &str, keep_artwork: bool) -> Library {
    import_named("plate.svg", svg, keep_artwork)
}

/// The plate with extra elements before its closing tag.
fn plate_with(extra: &str) -> String {
    PLATE.replace("</svg>", &format!("{extra}\n</svg>"))
}

fn has_warning(library: &Library, text: &str) -> bool {
    library.warnings.iter().any(|w| w.contains(text))
}

#[test]
fn artwork_records_each_contour_colour_and_mark() {
    let library = import(PLATE, true);
    let part = &library.parts[0];
    let artwork = part.artwork.as_ref().unwrap();
    assert_eq!(artwork.outer_color, "#00a000");
    // The round hole is the one made of arcs.
    let hole_colors: Vec<_> = part
        .holes
        .iter()
        .map(|h| {
            let round = h.segments.iter().any(|s| matches!(s, Segment::Arc { .. }));
            if round { "#ff0000" } else { "#ff8000" }
        })
        .collect();
    assert_eq!(artwork.hole_colors, hole_colors);
    let marks: Vec<_> = artwork
        .marks
        .iter()
        .map(|m| (m.color.as_str(), m.paint, m.paths.len()))
        .collect();
    assert_eq!(
        marks,
        [
            ("#0000ff", Paint::Stroke, 1),
            ("#0000ff", Paint::Stroke, 1),
            ("#000000", Paint::Fill(FillRule::EvenOdd), 2),
            ("#000000", Paint::Fill(FillRule::NonZero), 1),
            ("#333333", Paint::Stroke, 1),
        ]
    );
    assert!(!artwork.marks[0].paths[0].closed);
    assert!(artwork.marks[2].paths.iter().all(|p| p.closed));
    // The cut selection still reports what it left out of the cuts.
    assert!(has_warning(
        &library,
        "colour #0000ff: excluded by cut selection"
    ));
    assert!(!has_warning(&library, "lie on no single part"));
}

#[test]
fn lines_from_edge_to_edge_are_kept() {
    // Fold lines starting on each of the four edges, in one path: each
    // sub-path is its own mark.
    let library = import(
        &plate_with(
            r##"<path fill="none" stroke="#0000ff" d="M0,30H60 M60,32H0 M28,0V40 M30,40V0"/>"##,
        ),
        true,
    );
    let artwork = library.parts[0].artwork.as_ref().unwrap();
    assert_eq!(artwork.marks.len(), 9, "{:?}", library.warnings);
}

#[test]
fn marks_off_the_material_are_left_out() {
    // A line running off the plate, one beside it, one across the round hole,
    // and an engrave in the round hole.
    let library = import(
        &plate_with(
            r##"<path fill="none" stroke="#0000ff" d="M5,20H95"/>
<path fill="none" stroke="#0000ff" d="M70,10V40"/>
<path fill="none" stroke="#0000ff" d="M5,20H30"/>
<path fill="#000000" stroke="none" d="M13,18H17V22H13Z"/>"##,
        ),
        true,
    );
    let artwork = library.parts[0].artwork.as_ref().unwrap();
    assert_eq!(artwork.marks.len(), 5);
    for expected in [
        "left out 3 mark(s) of colour #0000ff that lie on no single part",
        "left out 1 mark(s) of colour #000000 that lie on no single part",
    ] {
        assert!(
            has_warning(&library, expected),
            "{expected}: {:?}",
            library.warnings
        );
    }
}

#[test]
fn marks_flush_with_a_curved_edge_are_kept() {
    // A round part with a score and an engrave drawn on its own circle as four
    // Béziers (which bulge past the true circle), and an engrave bleeding
    // 0.05 mm past the edge.
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="100mm" height="100mm" viewBox="0 0 100 100">
<circle fill="none" stroke="#00a000" cx="50" cy="50" r="20"/>
<path fill="none" stroke="#0000ff" d="M70,50 C70,61.0457 61.0457,70 50,70 C38.9543,70 30,61.0457 30,50 C30,38.9543 38.9543,30 50,30 C61.0457,30 70,38.9543 70,50 Z"/>
<path fill="#000000" stroke="none" d="M70,50 C70,61.0457 61.0457,70 50,70 C38.9543,70 30,61.0457 30,50 C30,38.9543 38.9543,30 50,30 C61.0457,30 70,38.9543 70,50 Z"/>
<circle fill="#000000" stroke="none" cx="50" cy="50" r="20.05"/>
</svg>"##;
    let library = import_with("disc.svg", svg, &["#00a000"], true);
    let marks = &library.parts[0].artwork.as_ref().unwrap().marks;
    assert_eq!(marks.len(), 3, "{:?}", library.warnings);
}

#[test]
fn one_compound_engrave_path_marks_several_parts() {
    // Two plates and one fill holding an engrave for each, the second with a
    // cut-out.
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="100mm" height="40mm" viewBox="0 0 100 40">
<path fill="none" stroke="#00a000" d="M0,0H40V40H0Z"/>
<path fill="none" stroke="#00a000" d="M50,0H90V40H50Z"/>
<path fill="#000000" fill-rule="evenodd" stroke="none" d="M5,5H15V15H5Z M55,5H75V25H55Z M60,10H70V20H60Z"/>
</svg>"##;
    let library = import_with("pair.svg", svg, &["#00a000"], true);
    let counts: Vec<_> = library
        .parts
        .iter()
        .map(|p| {
            let marks = &p.artwork.as_ref().unwrap().marks;
            marks.iter().map(|m| m.paths.len()).collect::<Vec<_>>()
        })
        .collect();
    assert_eq!(counts, [vec![1], vec![2]], "{:?}", library.warnings);
}

#[test]
fn overlapping_fill_rings_stay_together() {
    // Overlapping squares (even-odd leaves the overlap blank), a cut-out
    // touching its square's edge, and four nested squares around the round hole
    // wound so that non-zero leaves the hole uncovered: each fill stays one
    // mark, kept as the source draws it.
    let library = import(
        &plate_with(
            r##"<path fill="#000000" fill-rule="evenodd" stroke="none" d="M30,26H38V34H30Z M36,28H42V36H36Z"/>
<path fill="#000000" fill-rule="evenodd" stroke="none" d="M44,26H56V36H44Z M56,28H50V34H56Z"/>
<path fill="#000000" stroke="none" d="M7,12H23V28H7Z M8,13H22V27H8Z M9,14V26H21V14Z M9.5,14.5V25.5H20.5V14.5Z"/>"##,
        ),
        true,
    );
    let marks = &library.parts[0].artwork.as_ref().unwrap().marks;
    let added: Vec<_> = marks[5..].iter().map(|m| m.paths.len()).collect();
    assert_eq!(added, [2, 2, 4], "{:?}", library.warnings);
}

#[test]
fn self_intersecting_fills_are_kept() {
    // A bowtie, whose lobes wind opposite ways (signed area about 0), and an
    // open zig-zag, which SVG's default fill fills as triangles.
    let library = import(
        &plate_with(
            r##"<path fill="#000000" stroke="none" d="M22,28 L28,34 L28,28 L22,34 Z"/>
<path d="M30,28 L33,34 L36,28 L39,34"/>"##,
        ),
        true,
    );
    let marks = &library.parts[0].artwork.as_ref().unwrap().marks;
    assert_eq!(marks.len(), 7, "{:?}", library.warnings);
}

#[test]
fn a_line_across_a_notch_is_left_out() {
    // An L-shaped part; the line's ends are on it, but it cuts the corner of
    // the notch.
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="60mm" height="40mm" viewBox="0 0 60 40">
<path fill="none" stroke="#00a000" d="M0,0H60V20H30V40H0Z"/>
<path fill="none" stroke="#0000ff" d="M55,15L5,35"/>
<path fill="none" stroke="#0000ff" d="M55,5L5,15"/>
</svg>"##;
    let library = import_with("l.svg", svg, &["#00a000"], true);
    assert_eq!(library.parts[0].artwork.as_ref().unwrap().marks.len(), 1);
    assert!(has_warning(
        &library,
        "left out 1 mark(s) of colour #0000ff"
    ));
}

#[test]
fn invisible_paints_make_no_marks() {
    // A transparent fill, a zero-opacity fill, a zero-width stroke, and a
    // line with SVG's default black fill, which covers no area.
    let library = import(
        &plate_with(
            r##"<circle fill="transparent" stroke="#0000ff" cx="30" cy="20" r="2"/>
<circle fill="#000000" fill-opacity="0" stroke="#0000ff" cx="25" cy="30" r="1"/>
<path fill="none" stroke="#0000ff" stroke-width="0" d="M5,38H20"/>
<line x1="22" y1="38" x2="30" y2="38" stroke="#0000ff"/>
<circle fill="rgba(0, 0, 0, 0)" stroke="#0000ff" cx="40" cy="30" r="1"/>
<circle fill="#00000000" stroke="#0000ff" cx="44" cy="30" r="1"/>
<circle fill="rgb(0 0 0 / 0)" stroke="#0000ff" cx="48" cy="30" r="1"/>
<g color="transparent"><circle fill="currentColor" stroke="#0000ff" cx="52" cy="30" r="1"/></g>
<path fill="none" stroke="#0000ff" d="M15,20 L15,20 M15,21 L15.000005,21"/>"##,
        ),
        true,
    );
    let marks = &library.parts[0].artwork.as_ref().unwrap().marks;
    let added: Vec<_> = marks[5..]
        .iter()
        .map(|m| (m.color.as_str(), m.paint))
        .collect();
    // Zero-length strokes, even in a hole, draw nothing.
    assert_eq!(added, [("#0000ff", Paint::Stroke); 7]);
    assert!(!has_warning(&library, "lie on no single part"));
}

#[test]
fn a_fill_is_tested_by_the_area_it_covers() {
    // A frame engraved around the round hole, leaving the hole uncovered, is
    // kept; a disc on the hole and an unclosed square over it are left out.
    let library = import(
        &plate_with(
            r##"<path fill="#000000" fill-rule="evenodd" stroke="none" d="M8,13H22V27H8Z M9,14H21V26H9Z"/>
<circle fill="#000000" stroke="none" cx="15" cy="20" r="5"/>
<path fill="#000000" stroke="none" d="M8,13H22V27H8"/>"##,
        ),
        true,
    );
    let marks = &library.parts[0].artwork.as_ref().unwrap().marks;
    assert_eq!(marks.len(), 6, "{:?}", library.warnings);
    assert_eq!(marks[5].paint, Paint::Fill(FillRule::EvenOdd));
    assert!(has_warning(
        &library,
        "left out 2 mark(s) of colour #000000 that lie on no single part"
    ));
}

#[test]
fn a_cut_contours_own_fill_is_not_a_mark() {
    // SVG fills every outline drawn without fill="none".
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="40mm" height="20mm" viewBox="0 0 40 20">
<path stroke="#00a000" d="M0,0H40V20H0Z"/>
<circle stroke="#ff0000" cx="10" cy="10" r="3"/>
</svg>"##;
    let library = import_with("badge.svg", svg, &["#00a000", "#ff0000"], true);
    let artwork = library.parts[0].artwork.as_ref().unwrap();
    assert_eq!(artwork.outer_color, "#00a000");
    assert!(artwork.marks.is_empty());
    assert!(!has_warning(&library, "lie on no single part"));
}

#[test]
fn stock_outlines_are_not_marks() {
    let library = import(
        &plate_with(
            r##"<g id="SHEET"><path fill="none" stroke="#b0b0b0" d="M-5,-5H70V50H-5Z"/></g>"##,
        ),
        true,
    );
    assert!(
        !has_warning(&library, "lie on no single part"),
        "{:?}",
        library.warnings
    );
}

#[test]
fn keep_artwork_without_a_cut_selection_warns() {
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="40mm" height="20mm" viewBox="0 0 40 20">
<path fill="none" stroke="#00a000" d="M0,0H40V20H0Z"/>
<path fill="#000000" stroke="none" d="M5,5H10V10H5Z"/>
</svg>"##;
    let options = Options {
        keep_artwork: true,
        ..Options::default()
    };
    let library = Library::import(&[("plain.svg".into(), svg.into())], &options).unwrap();
    assert!(has_warning(&library, "keep_artwork kept no marks"));
}

#[test]
fn without_keep_artwork_the_library_has_none() {
    let library = import(PLATE, false);
    assert!(library.parts[0].artwork.is_none());
    let text = serde_json::to_string(&library).unwrap();
    assert!(!text.contains("artwork"));
}

#[test]
fn dxf_colour_numbers_map_to_their_standard_colours() {
    assert_eq!(svg_color("aci:1").as_deref(), Some("#ff0000"));
    assert_eq!(svg_color("aci:7").as_deref(), Some("#000000"));
    assert_eq!(svg_color("aci:30").as_deref(), Some("#ff7f00"));
    // Neighbouring hues stay apart at every brightness.
    let colors: std::collections::HashSet<_> = (10..250)
        .map(|n| svg_color(&format!("aci:{n}")).unwrap())
        .collect();
    assert_eq!(colors.len(), 240);
    assert_ne!(svg_color("aci:129"), svg_color("aci:139"));
    assert_ne!(svg_color("aci:250"), svg_color("aci:7"));
    assert_eq!(svg_color("aci:0"), None);
    assert_eq!(svg_color("#00A000").as_deref(), Some("#00a000"));
    assert_eq!(svg_color("#12\" onload=\"x"), None);
}

fn request(library: &Library, allow_mirror: bool) -> Request {
    serde_json::from_value(json!({
        "parts": [{"id": library.parts[0].id, "quantity": 2, "allow_mirror": allow_mirror}],
        "sheets": [{"width_mm": 300, "height_mm": SHEET_HEIGHT_MM}],
        "spacing_mm": 0, "edge_spacing_mm": 0
    }))
    .unwrap()
}

/// Two copies of the plate, a quarter turn and a half turn.
fn layout(library: &Library) -> Layout {
    let part = &library.parts[0];
    let placements = [(90.0_f64, [20.0, 20.0]), (180.0, [150.0, 20.0])]
        .into_iter()
        .enumerate()
        .map(|(copy, (degrees, corner))| {
            let turned = RigidTransform {
                translation: [0.0, 0.0],
                rotation_radians: degrees.to_radians(),
                mirrored: false,
            };
            let [x0, y0, x1, y1] = part.bounds_mm;
            let a = Affine::placement(&turned);
            let corners = [[x0, y0], [x1, y0], [x0, y1], [x1, y1]].map(|p| a.apply(p));
            let low = |axis: usize| corners.iter().map(|p| p[axis]).fold(f64::MAX, f64::min);
            Placement {
                part_id: part.id.clone(),
                copy_index: copy as u32,
                sheet_id: "sheet-0".into(),
                transform: RigidTransform {
                    translation: [corner[0] - low(0), corner[1] - low(1)],
                    ..turned
                },
            }
        })
        .collect();
    Layout {
        version: 1,
        units: Units::Mm,
        sheets: vec![Sheet {
            id: "sheet-0".into(),
            stock_id: "sheet-type-1".into(),
        }],
        placements,
    }
}

fn export(library: &Library) -> anyhow::Result<String> {
    library.export_sheet(
        &request(library, false),
        &layout(library),
        "sheet-0",
        "svg",
        Some(false),
    )
}

fn element<'a>(xml: &'a roxmltree::Document, id: &str) -> roxmltree::Node<'a, 'a> {
    xml.descendants()
        .find(|n| n.attribute("id") == Some(id))
        .unwrap_or_else(|| panic!("no element {id}"))
}

/// Every end point of a path of lines and arcs, and whether each sub-path is
/// closed.
fn end_points(d: &str) -> (Vec<Point>, Vec<bool>) {
    let (mut points, mut closed) = (vec![], vec![]);
    for segment in svgtypes::PathParser::from(d) {
        match segment.unwrap() {
            svgtypes::PathSegment::MoveTo { x, y, .. } => {
                points.push([x, y]);
                closed.push(false);
            }
            svgtypes::PathSegment::LineTo { x, y, .. }
            | svgtypes::PathSegment::EllipticalArc { x, y, .. } => points.push([x, y]),
            svgtypes::PathSegment::ClosePath { .. } => *closed.last_mut().unwrap() = true,
            other => panic!("unexpected {other:?}"),
        }
    }
    (points, closed)
}

#[test]
fn exported_marks_follow_their_placements() {
    let library = import(PLATE, true);
    let text = export(&library).unwrap();
    let xml = roxmltree::Document::parse(&text).unwrap();
    let artwork = library.parts[0].artwork.as_ref().unwrap();
    for placement in &layout(&library).placements {
        let id = format!("{}#{}", placement.part_id, placement.copy_index);
        let strokes: Vec<_> = (0..3)
            .map(|i| {
                let cut = element(&xml, &format!("{id}-cut-{i}"));
                assert_eq!(cut.parent().unwrap().attribute("id"), Some("CUT"));
                cut.attribute("stroke").unwrap()
            })
            .collect();
        let expected: Vec<_> = std::iter::once(artwork.outer_color.as_str())
            .chain(artwork.hole_colors.iter().map(String::as_str))
            .collect();
        assert_eq!(strokes, expected);
        // Holes are cut before the outline.
        let position = |suffix: &str| text.find(&format!("\"{id}-{suffix}\"")).unwrap();
        assert!(position("cut-1") < position("cut-0") && position("cut-2") < position("cut-0"));
        let to_sheet = Affine::placement(&placement.transform);
        for (index, mark) in artwork.marks.iter().enumerate() {
            let node = element(&xml, &format!("{id}-mark-{index}"));
            assert_eq!(node.parent().unwrap().attribute("id"), Some("MARKS"));
            let (points, closed) = end_points(node.attribute("d").unwrap());
            let expected: Vec<Point> = mark
                .paths
                .iter()
                .flat_map(|p| {
                    std::iter::once(p.path.start)
                        .chain(p.path.segments.iter().map(Segment::end))
                        .collect::<Vec<_>>()
                })
                .map(|q| {
                    let [x, y] = to_sheet.apply(q);
                    [x, SHEET_HEIGHT_MM - y]
                })
                .collect();
            assert_eq!(points.len(), expected.len(), "{id} mark {index}");
            for (got, want) in points.iter().zip(&expected) {
                assert!(
                    (got[0] - want[0]).hypot(got[1] - want[1]) < 1e-5,
                    "{id} mark {index}: {got:?} for {want:?}"
                );
            }
            let want_closed: Vec<_> = mark.paths.iter().map(|p| p.closed).collect();
            assert_eq!(closed, want_closed, "{id} mark {index}");
        }
        let frame = element(&xml, &format!("{id}-mark-2"));
        assert_eq!(frame.attribute("fill"), Some("#000000"));
        assert_eq!(frame.attribute("fill-rule"), Some("evenodd"));
        assert_eq!(frame.attribute("stroke"), Some("none"));
        let badge = element(&xml, &format!("{id}-mark-3"));
        assert_eq!(badge.attribute("fill-rule"), Some("nonzero"));
    }
}

#[test]
fn mirroring_a_part_with_marks_is_refused() {
    let library = import(PLATE, true);
    let error = library
        .export_sheet(
            &request(&library, true),
            &layout(&library),
            "sheet-0",
            "svg",
            Some(false),
        )
        .unwrap_err();
    assert!(format!("{error:#}").contains("on the back face"));
}

#[test]
fn an_exported_sheet_imports_again_as_its_cut_parts() {
    // A part id that reads as an ignored layer name must not hide the cuts.
    for name in ["plate.svg", "bend-bracket.svg"] {
        let text = export(&import_named(name, PLATE, true)).unwrap();
        let again = Library::import(&[("sheet-0.svg".into(), text)], &Options::default()).unwrap();
        assert_eq!(again.parts.len(), 2, "{name}: {:?}", again.warnings);
        assert!(again.parts.iter().all(|p| p.holes.len() == 2));
    }
}

#[test]
fn colours_from_an_edited_library_are_validated() {
    let mut library = import(PLATE, true);
    let artwork = library.parts[0].artwork.as_mut().unwrap();
    artwork.outer_color = "#00a000\" onload=\"x".into();
    artwork.marks[0].color = "<script>".into();
    let text = export(&library).unwrap();
    assert!(!text.contains("onload") && !text.contains("<script>"));
    roxmltree::Document::parse(&text).unwrap();
}

#[test]
fn artwork_that_does_not_match_the_holes_is_an_error() {
    let mut library = import(PLATE, true);
    library.parts[0].artwork.as_mut().unwrap().hole_colors.pop();
    let error = export(&library).unwrap_err();
    assert!(format!("{error:#}").contains("1 hole colour(s) for 2 hole(s)"));
}
