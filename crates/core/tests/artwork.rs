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
/// hole, a blue score line, a black engraved frame (even-odd) and a filled and
/// stroked badge.
const PLATE: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="60mm" height="40mm" viewBox="0 0 60 40">
<path fill="none" stroke="#00a000" d="M0,0H60V40H0Z"/>
<circle fill="none" stroke="#ff0000" cx="15" cy="20" r="5"/>
<path fill="none" stroke="#ff8000" d="M35,15H50V25H35Z"/>
<path fill="none" stroke="#0000ff" d="M5,35H55"/>
<path fill="#000000" fill-rule="evenodd" stroke="none" d="M40,3H55V10H40Z M43,5H52V8H43Z"/>
<path fill="#000000" stroke="#333333" d="M5,3H12V8H5Z"/>
</svg>"##;

const CUT_COLORS: [&str; 3] = ["#00a000", "#ff0000", "#ff8000"];
const SHEET_HEIGHT_MM: f64 = 200.0;

fn import(svg: &str, keep_artwork: bool) -> Library {
    let options = Options {
        colors: Some(CUT_COLORS.map(String::from).to_vec()),
        keep_artwork,
        ..Options::default()
    };
    Library::import(&[("plate.svg".into(), svg.into())], &options).unwrap()
}

/// The plate with extra elements before its closing tag.
fn plate_with(extra: &str) -> String {
    PLATE.replace("</svg>", &format!("{extra}\n</svg>"))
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
            ("#000000", Paint::Fill(FillRule::EvenOdd), 2),
            ("#333333", Paint::Stroke, 1),
            ("#000000", Paint::Fill(FillRule::NonZero), 1),
        ]
    );
    let score = &artwork.marks[0].paths[0];
    assert!(!score.closed);
    assert!(artwork.marks[1].paths.iter().all(|p| p.closed));
    // The cut selection still reports what it left out of the cuts.
    assert!(
        library
            .warnings
            .iter()
            .any(|w| w.contains("colour #0000ff: excluded by cut selection"))
    );
}

#[test]
fn lines_from_edge_to_edge_are_kept() {
    // Fold lines starting on each of the four edges.
    let library = import(
        &plate_with(
            r##"<path fill="none" stroke="#0000ff" d="M0,30H60 M60,32H0 M28,0V40 M30,40V0"/>"##,
        ),
        true,
    );
    let artwork = library.parts[0].artwork.as_ref().unwrap();
    assert_eq!(artwork.marks.len(), 5, "{:?}", library.warnings);
    assert_eq!(artwork.marks[4].paths.len(), 4);
}

#[test]
fn marks_off_the_material_are_left_out() {
    let library = import(
        &plate_with(
            r##"<path fill="none" stroke="#0000ff" d="M5,20H95"/>
<path fill="none" stroke="#0000ff" d="M70,10V40"/>
<path fill="#000000" stroke="none" d="M13,18H17V22H13Z"/>"##,
        ),
        true,
    );
    // A line running off the plate, one beside it and an engrave in a hole.
    let artwork = library.parts[0].artwork.as_ref().unwrap();
    assert_eq!(artwork.marks.len(), 4);
    for expected in [
        "left out 2 unselected element(s) of colour #0000ff that lie on no single part",
        "left out 1 unselected element(s) of colour #000000 that lie on no single part",
    ] {
        assert!(
            library.warnings.iter().any(|w| w.contains(expected)),
            "{expected}: {:?}",
            library.warnings
        );
    }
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
    assert_eq!(svg_color("aci:200"), None);
    assert_eq!(svg_color("#00A000").as_deref(), Some("#00a000"));
    assert_eq!(svg_color("#12\" onload=\"x"), None);
}

/// Two copies of the plate: a quarter turn, and a half turn mirrored.
fn layout(library: &Library) -> (Request, Layout) {
    let part = &library.parts[0];
    let request: Request = serde_json::from_value(json!({
        "parts": [{"id": part.id, "quantity": 2, "allow_mirror": true}],
        "sheets": [{"width_mm": 300, "height_mm": SHEET_HEIGHT_MM}],
        "spacing_mm": 0, "edge_spacing_mm": 0
    }))
    .unwrap();
    let placements = [
        (90.0_f64, false, [20.0, 20.0]),
        (180.0, true, [150.0, 20.0]),
    ]
    .into_iter()
    .enumerate()
    .map(|(copy, (degrees, mirrored, corner))| {
        let turned = RigidTransform {
            translation: [0.0, 0.0],
            rotation_radians: degrees.to_radians(),
            mirrored,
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
    let layout = Layout {
        version: 1,
        units: Units::Mm,
        sheets: vec![Sheet {
            id: "sheet-0".into(),
            stock_id: "sheet-type-1".into(),
        }],
        placements,
    };
    (request, layout)
}

fn export(library: &Library) -> anyhow::Result<String> {
    let (request, layout) = layout(library);
    library.export_sheet(&request, &layout, "sheet-0", "svg", Some(false))
}

fn element<'a>(xml: &'a roxmltree::Document, id: &str) -> roxmltree::Node<'a, 'a> {
    xml.descendants()
        .find(|n| n.attribute("id") == Some(id))
        .unwrap_or_else(|| panic!("no element {id}"))
}

/// Every end point of a path of lines, and whether each sub-path is closed.
fn line_points(d: &str) -> (Vec<Point>, Vec<bool>) {
    let (mut points, mut closed) = (vec![], vec![]);
    for segment in svgtypes::PathParser::from(d) {
        match segment.unwrap() {
            svgtypes::PathSegment::MoveTo { x, y, .. } => {
                points.push([x, y]);
                closed.push(false);
            }
            svgtypes::PathSegment::LineTo { x, y, .. } => points.push([x, y]),
            svgtypes::PathSegment::ClosePath { .. } => *closed.last_mut().unwrap() = true,
            other => panic!("unexpected {other:?}"),
        }
    }
    (points, closed)
}

#[test]
fn exported_marks_follow_rotated_and_mirrored_placements() {
    let library = import(PLATE, true);
    let text = export(&library).unwrap();
    let xml = roxmltree::Document::parse(&text).unwrap();
    let (_, layout) = layout(&library);
    let artwork = library.parts[0].artwork.as_ref().unwrap();
    for placement in &layout.placements {
        let id = format!("{}#{}", placement.part_id, placement.copy_index);
        let group = element(&xml, &id);
        assert_eq!(group.parent().unwrap().attribute("id"), Some("CUT"));
        let strokes: Vec<_> = (0..3)
            .map(|i| {
                element(&xml, &format!("{id}-cut-{i}"))
                    .attribute("stroke")
                    .unwrap()
            })
            .collect();
        let expected: Vec<_> = std::iter::once(artwork.outer_color.as_str())
            .chain(artwork.hole_colors.iter().map(String::as_str))
            .collect();
        assert_eq!(strokes, expected);
        let to_sheet = Affine::placement(&placement.transform);
        for (index, mark) in artwork.marks.iter().enumerate() {
            let node = element(&xml, &format!("{id}-mark-{index}"));
            assert_eq!(node.parent().unwrap().attribute("id"), Some("MARKS"));
            let (points, closed) = line_points(node.attribute("d").unwrap());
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
        let frame = element(&xml, &format!("{id}-mark-1"));
        assert_eq!(frame.attribute("fill"), Some("#000000"));
        assert_eq!(frame.attribute("fill-rule"), Some("evenodd"));
        assert_eq!(frame.attribute("stroke"), Some("none"));
        let badge = element(&xml, &format!("{id}-mark-3"));
        assert_eq!(badge.attribute("fill-rule"), Some("nonzero"));
    }
}

#[test]
fn an_exported_sheet_imports_again_as_its_cut_parts() {
    let text = export(&import(PLATE, true)).unwrap();
    let again = Library::import(&[("sheet-0.svg".into(), text)], &Options::default()).unwrap();
    assert_eq!(again.parts.len(), 2, "{:?}", again.warnings);
    assert!(again.parts.iter().all(|p| p.holes.len() == 2));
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
