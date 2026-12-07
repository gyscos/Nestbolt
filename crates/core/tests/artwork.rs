//! Part artwork: an import with `keep_artwork` records the cut contours'
//! colours and the unselected elements inside each part, and SVG exports write
//! them back, moved with each placement.
use nestbolt_core::artwork::Paint;
use nestbolt_core::curves::Affine;
use nestbolt_core::import::Options;
use nestbolt_core::project::{Library, Request};
use nestbolt_validator::job::{Layout, Placement, Sheet};
use nestbolt_validator::{RigidTransform, Units};
use serde_json::json;

/// A 60 x 40 mm plate in the laser colour standard: green outline, red holes,
/// a blue score line and a black engraved frame, plus a score line outside it.
const PLATE: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="80mm" height="50mm" viewBox="0 0 80 50">
<path fill="none" stroke="#00a000" d="M0,0H60V40H0Z"/>
<circle fill="none" stroke="#ff0000" cx="15" cy="20" r="5"/>
<path fill="none" stroke="#ff0000" d="M35,15H50V25H35Z"/>
<path fill="none" stroke="#0000ff" d="M5,35H55"/>
<path fill="#000000" fill-rule="evenodd" stroke="none" d="M40,3H55V10H40Z M43,5H52V8H43Z"/>
<path fill="none" stroke="#0000ff" d="M70,10V40"/>
</svg>"##;

const SHEET_HEIGHT_MM: f64 = 200.0;

fn library(keep_artwork: bool) -> Library {
    let options = Options {
        colors: Some(vec!["#00a000".into(), "#ff0000".into()]),
        keep_artwork,
        ..Options::default()
    };
    Library::import(&[("plate.svg".into(), PLATE.into())], &options).unwrap()
}

#[test]
fn artwork_keeps_contour_colours_and_the_marks_inside_the_part() {
    let library = library(true);
    let artwork = library.parts[0].artwork.as_ref().unwrap();
    assert_eq!(artwork.outer_color, "#00a000");
    assert_eq!(artwork.hole_colors, ["#ff0000", "#ff0000"]);
    let marks: Vec<_> = artwork
        .marks
        .iter()
        .map(|m| (m.color.as_str(), m.paint, m.paths.len()))
        .collect();
    assert_eq!(
        marks,
        [("#0000ff", Paint::Stroke, 1), ("#000000", Paint::Fill, 2)]
    );
    assert!(
        library.warnings.iter().any(|w| w.contains(
            "left out 1 unselected element(s) of colour #0000ff that lie inside no part"
        )),
        "{:?}",
        library.warnings
    );
}

#[test]
fn without_keep_artwork_unselected_elements_are_still_excluded() {
    let library = library(false);
    assert!(library.parts[0].artwork.is_none());
    assert!(
        library
            .warnings
            .iter()
            .any(|w| w.contains("excluded by cut selection"))
    );
}

/// The start of the path with this id, in SVG coordinates.
fn path_start(xml: &roxmltree::Document, id: &str) -> [f64; 2] {
    let d = xml
        .descendants()
        .find(|n| n.attribute("id") == Some(id))
        .unwrap_or_else(|| panic!("no element {id}"))
        .attribute("d")
        .unwrap();
    let Some(Ok(svgtypes::PathSegment::MoveTo { x, y, .. })) = svgtypes::PathParser::from(d).next()
    else {
        panic!("{id} does not start with a move")
    };
    [x, y]
}

#[test]
fn exported_marks_follow_rotated_and_mirrored_placements() {
    let library = library(true);
    let part = &library.parts[0];
    let request: Request = serde_json::from_value(json!({
        "parts": [{"id": part.id, "quantity": 2, "allow_mirror": true}],
        "sheets": [{"width_mm": 300, "height_mm": SHEET_HEIGHT_MM}],
        "spacing_mm": 0, "edge_spacing_mm": 0
    }))
    .unwrap();
    // A quarter turn, and a half turn mirrored, each moved so that its
    // bounding box starts at `corner`.
    let placements: Vec<Placement> = [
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
    let text = library
        .export_sheet(&request, &layout, "sheet-0", "svg", Some(false))
        .unwrap();
    let xml = roxmltree::Document::parse(&text).unwrap();
    let artwork = part.artwork.as_ref().unwrap();
    for placement in &layout.placements {
        let id = format!("{}#{}", placement.part_id, placement.copy_index);
        let outline = xml
            .descendants()
            .find(|n| n.attribute("id") == Some(&format!("{id}-cut-0")))
            .unwrap();
        assert_eq!(outline.attribute("stroke"), Some("#00a000"));
        let a = Affine::placement(&placement.transform);
        for (index, mark) in artwork.marks.iter().enumerate() {
            let [x, y] = a.apply(mark.paths[0].start);
            let [sx, sy] = path_start(&xml, &format!("{id}-mark-{index}"));
            assert!(
                (sx - x).hypot(sy - (SHEET_HEIGHT_MM - y)) < 1e-5,
                "{id} mark {index}: ({sx}, {sy}) for ({x}, {})",
                SHEET_HEIGHT_MM - y
            );
        }
        let engrave = xml
            .descendants()
            .find(|n| n.attribute("id") == Some(&format!("{id}-mark-1")))
            .unwrap();
        assert_eq!(engrave.attribute("fill"), Some("#000000"));
        assert_eq!(engrave.attribute("stroke"), Some("none"));
    }
}
