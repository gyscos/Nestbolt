//! Shared layer/colour inventory and explicit cut selection for both readers.
use std::collections::BTreeMap;

use anyhow::{Result, bail};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{
    Diagnostics, FailureReason, Import, ImportEntry, ImportFailed, ImportReport, ImportSource,
    ImportedPart, NM, Options, Piece, SILENT_JOIN_MM, SkipReason, assemble, dist, from_path,
    to_path,
};
use crate::artwork::{FillRule, Mark, Paint, Subpath};
use crate::curves::{Contour, Point, bounds, signed_area};

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct Channel {
    pub name: String,
    /// Expanded entity instances, including ignored entities; INSERT counts too.
    pub entities: usize,
    pub geometry_entities: usize,
    pub selected_entities: usize,
}

pub(super) struct DrawingEntity {
    pub layer: String,
    pub color: String,
    /// Each paint the entity is visibly drawn with; `color` is the one the cut
    /// selection matches.
    pub paints: Vec<Painted>,
    pub kind: String,
    pub id: Option<String>,
    pub ignored: Option<(SkipReason, &'static str)>,
    /// Includes unreadable geometry and hidden outlines counted without keeping their curves.
    pub has_geometry: bool,
    pub pieces: Result<Vec<Piece>>,
}

#[derive(Default)]
pub(super) struct Drawing {
    pub entities: Vec<DrawingEntity>,
    pub known_layers: Vec<String>,
    /// Read a layer named in `Options::layers` even when its name marks bend,
    /// extent or construction lines. Only the DXF reader sets this.
    pub listed_layers_override_names: bool,
}

/// Whether `Options::layers` names this layer, ignoring case.
pub(super) fn listed_layer(options: &Options, name: &str) -> bool {
    options
        .layers
        .as_ref()
        .is_some_and(|v| v.iter().any(|s| s.to_lowercase() == name.to_lowercase()))
}

pub(super) fn cut_name(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    ["cut", "outline", "profile"]
        .iter()
        .any(|s| name.contains(s))
}

pub(super) fn ignored_layer(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    ["bend", "extent", "construction"]
        .iter()
        .any(|s| name.contains(s))
}

pub(super) fn color_key(value: &str) -> String {
    let value = value.trim();
    if let Ok(aci) = value.strip_prefix("aci:").unwrap_or(value).parse::<u16>() {
        return format!("aci:{aci}");
    }
    if let Ok(c) = value.parse::<svgtypes::Color>() {
        return format!("#{:02x}{:02x}{:02x}", c.red, c.green, c.blue);
    }
    value.to_ascii_lowercase()
}

fn channel<'a>(map: &'a mut BTreeMap<String, Channel>, name: &str) -> &'a mut Channel {
    map.entry(name.to_owned()).or_insert_with(|| Channel {
        name: name.into(),
        entities: 0,
        geometry_entities: 0,
        selected_entities: 0,
    })
}

enum Exclusion {
    Ignored(ImportSource, SkipReason),
    NotSelected { layer: String, color: String },
}

impl Exclusion {
    fn diagnostic(self, count: usize) -> ImportEntry {
        match self {
            Self::Ignored(mut source, reason) => {
                if count > 1 {
                    source.id = None;
                }
                ImportEntry::Skipped {
                    source,
                    reason,
                    count,
                }
            }
            Self::NotSelected { layer, color } => ImportEntry::NotSelected {
                layer,
                color,
                count,
            },
        }
    }
}

impl Drawing {
    pub fn finish(
        self,
        options: &Options,
        mut warnings: Diagnostics,
        mut report: ImportReport,
        inspect_only: bool,
    ) -> Result<Import> {
        let mut layers = BTreeMap::new();
        let mut colors = BTreeMap::new();
        for name in self.known_layers {
            channel(&mut layers, &name);
        }
        let explicit = options.layers.is_some() || options.colors.is_some();
        let named = !explicit
            && self.entities.iter().any(|e| {
                e.ignored.is_none()
                    && !ignored_layer(&e.layer)
                    && e.has_geometry
                    && cut_name(&e.layer)
            });
        report.selection_mode = if explicit {
            "explicit"
        } else if named {
            "named_cut_layers"
        } else {
            "closed_contours"
        }
        .into();
        let chosen_colors = options
            .colors
            .as_ref()
            .map(|v| v.iter().map(|s| color_key(s)).collect::<Vec<_>>());
        let mut skipped = BTreeMap::<String, (usize, Exclusion)>::new();
        let mut pieces = vec![];
        let mut marks = vec![];
        let mut left_out = LeftOut::default();
        for e in self.entities {
            let geometry = e.has_geometry;
            let color = color_key(&e.color);
            let listed = listed_layer(options, &e.layer);
            let ignore = e.ignored.or_else(|| {
                (ignored_layer(&e.layer) && !(self.listed_layers_override_names && listed))
                    .then_some((SkipReason::IgnoredLayer, "bend/extent/construction layer"))
            });
            let selected = ignore.is_none()
                && (options.layers.is_none() || listed)
                && chosen_colors.as_ref().is_none_or(|v| v.contains(&color))
                && (!named || cut_name(&e.layer));
            for item in [channel(&mut layers, &e.layer), channel(&mut colors, &color)] {
                item.entities += 1;
                item.geometry_entities += usize::from(geometry);
                item.selected_entities += usize::from(selected && geometry);
            }
            if let Some((reason, message)) = ignore {
                let group = format!("{} on layer {:?}: {message}", e.kind, e.layer);
                let (count, _) = skipped.entry(group).or_insert_with(|| {
                    let source = ImportSource::new(&e.layer, &e.kind, e.id.as_deref());
                    (0, Exclusion::Ignored(source, reason))
                });
                *count += 1;
            } else if !selected && geometry {
                let kept = if options.keep_artwork && !is_sheet_layer(options, &e.layer) {
                    "; with keep_artwork, its visible paths on a part are kept as marks"
                } else {
                    ""
                };
                let group = format!(
                    "geometry on layer {:?}, colour {color}: excluded by cut selection{kept}",
                    e.layer
                );
                let (count, _) = skipped.entry(group).or_insert_with(|| {
                    (
                        0,
                        Exclusion::NotSelected {
                            layer: e.layer.clone(),
                            color: color.clone(),
                        },
                    )
                });
                *count += 1;
            }
            if inspect_only {
                continue;
            }
            if selected {
                // A cut contour's own fill is not a mark: SVG fills every
                // outline drawn without `fill="none"` black.
                pieces.extend(e.pieces?.into_iter().map(|mut piece| {
                    piece.source.color = Some(color.clone());
                    piece
                }));
            } else if options.keep_artwork
                && geometry
                && ignore.is_none()
                && !is_sheet_layer(options, &e.layer)
            {
                match e.pieces {
                    Ok(entity_pieces) => {
                        marks.extend(entity_marks(entity_pieces, e.paints, options.tolerance))
                    }
                    Err(error) => left_out.unreadable(&error),
                }
            }
        }
        if options.keep_artwork && !inspect_only && !explicit && !named {
            warnings.push(
                ImportEntry::ArtworkWithoutSelection,
                "keep_artwork kept no marks: every closed contour is cut when no layer or colour is chosen; choose the cut colours or layers".into(),
            );
        }
        report.layers = layers.into_values().collect();
        report.colors = colors.into_values().collect();
        for (description, (count, reason)) in skipped {
            warnings.push(
                reason.diagnostic(count),
                format!("ignored {count} {description}"),
            );
        }
        if !inspect_only {
            if let Some(chosen) = &options.layers {
                for name in chosen {
                    if !report
                        .layers
                        .iter()
                        .any(|l| l.name.to_lowercase() == name.to_lowercase())
                    {
                        bail!(
                            "unknown layer {name:?}; choose from: {}",
                            report
                                .layers
                                .iter()
                                .map(|l| l.name.as_str())
                                .collect::<Vec<_>>()
                                .join(", ")
                        );
                    }
                }
            }
            if let Some(chosen) = chosen_colors {
                for color in chosen {
                    if !report.colors.iter().any(|c| c.name == color) {
                        bail!(
                            "unknown colour {color:?}; choose from: {}",
                            report
                                .colors
                                .iter()
                                .map(|c| c.name.as_str())
                                .collect::<Vec<_>>()
                                .join(", ")
                        );
                    }
                }
            }
            if pieces.is_empty() {
                report.entries = warnings.entries;
                return Err(ImportFailed {
                    reason: FailureReason::NoCuttingGeometry,
                    warnings: warnings.messages,
                    report,
                }
                .into());
            }
        }
        let parts = if inspect_only {
            vec![]
        } else {
            let mut parts = assemble(pieces, options, &mut warnings, &mut report)?;
            attach_marks(&mut parts, marks, options.tolerance, &mut left_out);
            left_out.warn(&mut warnings);
            parts
        };
        report.entries = warnings.entries;
        if parts.is_empty() && !inspect_only {
            return Err(ImportFailed {
                reason: FailureReason::NoClosedOutlines,
                warnings: warnings.messages,
                report,
            }
            .into());
        }
        Ok(Import {
            parts,
            warnings: warnings.messages,
            report,
        })
    }
}

/// Whether `layer` holds stock outlines: one of `Options::sheet_layers`, or
/// SHEET when none are given. Its elements are never marks.
fn is_sheet_layer(options: &Options, layer: &str) -> bool {
    match &options.sheet_layers {
        Some(layers) if !layers.is_empty() => layers.iter().any(|l| l.eq_ignore_ascii_case(layer)),
        _ => layer.eq_ignore_ascii_case("SHEET"),
    }
}

/// The marks of an entity drawn with `paints`: one per sub-path for a stroke,
/// which lines may belong to different parts, and one per fill, whose
/// sub-paths combine by its fill rule. Fills that enclose no area (such as
/// SVG's default black fill on an open line) are left out.
fn entity_marks(pieces: Vec<Piece>, paints: Vec<Painted>, tolerance: f64) -> Vec<Mark> {
    let paths: Vec<Subpath> = pieces
        .into_iter()
        .filter(|p| !p.segments.is_empty())
        .map(|p| Subpath {
            closed: dist(p.start, p.end()) <= SILENT_JOIN_MM,
            path: Contour {
                start: p.start,
                segments: p.segments,
            },
        })
        .collect();
    let mut marks = vec![];
    for Painted { paint, color } in paints {
        let color = color_key(&color);
        match paint {
            // A stroke with no length draws nothing.
            Paint::Stroke => marks.extend(
                paths
                    .iter()
                    .filter(|path| path.path.length() > tolerance)
                    .map(|path| Mark {
                        color: color.clone(),
                        paint,
                        paths: vec![path.clone()],
                    }),
            ),
            Paint::Fill(rule) => {
                for group in fill_groups(&paths, tolerance) {
                    if covered_area(&group, rule, tolerance) > tolerance * tolerance {
                        marks.push(Mark {
                            color: color.clone(),
                            paint,
                            paths: group,
                        });
                    }
                }
            }
        }
    }
    marks
}

/// A fill's sub-paths in groups that can be tested on their own: sub-paths
/// whose areas overlap, directly or through others, share a group. A group's
/// rings add nothing to the winding number outside its own area, so drawing
/// the groups separately covers what the whole fill did, by either fill rule,
/// and one compound engrave path may hold the engraves of several parts. When
/// a sub-path cannot be flattened, the fill stays whole.
fn fill_groups(paths: &[Subpath], tolerance: f64) -> Vec<Vec<Subpath>> {
    let Ok(rings) = paths
        .iter()
        .map(|p| p.points(tolerance))
        .collect::<Result<Vec<_>>>()
    else {
        return vec![paths.to_vec()];
    };
    let boxes: Vec<[f64; 4]> = rings.iter().map(|r| bounds(r)).collect();
    let mut root: Vec<usize> = (0..rings.len()).collect();
    fn find(root: &mut [usize], mut i: usize) -> usize {
        while root[i] != i {
            root[i] = root[root[i]];
            i = root[i];
        }
        i
    }
    // Sweep along x: only rings whose bounding boxes overlap are compared.
    let mut order: Vec<usize> = (0..rings.len()).collect();
    order.sort_by(|&a, &b| boxes[a][0].total_cmp(&boxes[b][0]));
    let mut active: Vec<usize> = vec![];
    for &i in &order {
        active.retain(|&j| boxes[j][2] >= boxes[i][0]);
        for &j in &active {
            let overlapping_boxes = boxes[j][1] <= boxes[i][3] && boxes[i][1] <= boxes[j][3];
            if overlapping_boxes
                && find(&mut root, i) != find(&mut root, j)
                && areas_overlap(&rings[i], &rings[j])
            {
                let (a, b) = (find(&mut root, i), find(&mut root, j));
                root[a] = b;
            }
        }
        active.push(i);
    }
    // Groups in the order of their first sub-path.
    let mut index_of_root = std::collections::HashMap::new();
    let mut groups: Vec<Vec<Subpath>> = vec![];
    for (i, path) in paths.iter().enumerate() {
        let r = find(&mut root, i);
        let index = *index_of_root.entry(r).or_insert_with(|| {
            groups.push(vec![]);
            groups.len() - 1
        });
        groups[index].push(path.clone());
    }
    groups
}

/// The area a fill group covers by its fill rule, every sub-path closed, in mm²;
/// unbounded when a sub-path cannot be flattened, so that the group is kept and
/// reported as unreadable when attached.
fn covered_area(group: &[Subpath], rule: FillRule, tolerance: f64) -> f64 {
    use clipper2_rust::{FillRule as Rule, Paths64, union_subjects_64};
    let Ok(rings) = group
        .iter()
        .map(|p| p.points(tolerance).map(|r| to_path(&r)))
        .collect::<Result<Paths64>>()
    else {
        return f64::INFINITY;
    };
    let rule = match rule {
        FillRule::NonZero => Rule::NonZero,
        FillRule::EvenOdd => Rule::EvenOdd,
    };
    union_subjects_64(&rings, rule)
        .iter()
        .map(|ring| signed_area(&from_path(ring)))
        .sum::<f64>()
        .abs()
}

/// Whether the areas inside two rings overlap, whatever their winding.
fn areas_overlap(a: &[Point], b: &[Point]) -> bool {
    use clipper2_rust::{FillRule as Rule, intersect_64};
    !intersect_64(&vec![to_path(a)], &vec![to_path(b)], Rule::NonZero).is_empty()
}

/// Give each mark to the smallest part whose material holds all of it (see
/// [`Material::holds`]); count the marks that lie on no single part, per
/// colour, and those that cannot be read in `left_out`.
fn attach_marks(
    parts: &mut [ImportedPart],
    marks: Vec<Mark>,
    tolerance: f64,
    left_out: &mut LeftOut,
) {
    let slack = (2.0 * tolerance).max(MARK_SLACK_MM);
    let mut materials: Vec<Option<Material>> = parts.iter().map(|_| None).collect();
    for mark in marks {
        let lines = match mark
            .paths
            .iter()
            .map(|p| p.points(tolerance))
            .collect::<Result<Vec<_>>>()
        {
            Ok(lines) => lines,
            Err(error) => {
                left_out.unreadable(&error);
                continue;
            }
        };
        let mark_bounds = bounds(&lines.concat());
        let [x0, y0, x1, y1] = mark_bounds;
        let owner = (0..parts.len())
            .filter(|&i| {
                let b = parts[i].bounds;
                x0 >= b[0] - slack && y0 >= b[1] - slack && x1 <= b[2] + slack && y1 <= b[3] + slack
            })
            .filter(|&i| {
                materials[i]
                    .get_or_insert_with(|| Material::new(&parts[i].polygon, slack, tolerance))
                    .holds(&mark, &lines, mark_bounds)
            })
            .min_by(|&a, &b| parts[a].area.total_cmp(&parts[b].area));
        match owner.and_then(|i| parts[i].artwork.as_mut()) {
            Some(artwork) => artwork.marks.push(mark),
            None => *left_out.outside.entry(mark.color).or_default() += 1,
        }
    }
}

/// The marks an import leaves out. An unselected element counts as one mark
/// when its geometry cannot be read; otherwise each sub-path of a stroke and
/// each group of a fill (see [`fill_groups`]) is a mark.
#[derive(Default)]
struct LeftOut {
    /// Per colour, the marks that lie on no single part.
    outside: BTreeMap<String, usize>,
    /// Marks whose geometry cannot be read.
    unreadable: usize,
    /// The first reason geometry could not be read.
    first_error: Option<String>,
}

impl LeftOut {
    fn unreadable(&mut self, error: &anyhow::Error) {
        self.unreadable += 1;
        self.first_error.get_or_insert_with(|| format!("{error:#}"));
    }

    fn warn(self, warnings: &mut Diagnostics) {
        if self.unreadable > 0 {
            warnings.push(
                ImportEntry::UnreadableMarks {
                    count: self.unreadable,
                },
                format!(
                    "left out {} mark(s) whose geometry could not be read (first: {})",
                    self.unreadable,
                    self.first_error.as_deref().unwrap_or("unknown")
                ),
            );
        }
        for (color, count) in self.outside {
            warnings.push(
                ImportEntry::MarksOutsideParts {
                    color: color.clone(),
                    count,
                },
                format!("left out {count} mark(s) of colour {color} that lie on no single part"),
            );
        }
    }
}

/// How far past a part's material a mark may reach, at least, in mm: about a
/// laser's kerf, which burns that strip along every cut away anyway. Marks
/// drawn flush with a curved edge (a circle drawn as Béziers) or bleeding just
/// past it stay with the part.
const MARK_SLACK_MM: f64 = 0.1;

/// The longest piece of a line, in nanometres, that Clipper2 may leave outside
/// a boundary the line only touches.
const CLIPPER_STUB_NM: f64 = 10.0;

/// One paint an element is drawn with, and its colour.
#[derive(Clone, Debug)]
pub(super) struct Painted {
    pub paint: Paint,
    pub color: String,
}

/// A part's material (outer contour less its holes) grown by a slack, in
/// Clipper2 coordinates.
struct Material {
    grown: clipper2_rust::Paths64,
    /// How far the material was grown, in mm.
    slack: f64,
    /// The largest area of a fill outside the grown material that counts as
    /// Clipper2 noise, in mm².
    noise_mm2: f64,
}

impl Material {
    /// `tolerance` is the flattening tolerance: fills smaller than its square
    /// are not marks, so no larger area may stray.
    fn new(polygon: &nestbolt_validator::Polygon, slack: f64, tolerance: f64) -> Self {
        let rings: clipper2_rust::Paths64 = std::iter::once(&polygon.outer)
            .chain(&polygon.holes)
            .map(|r| to_path(r))
            .collect();
        let mut engine = clipper2_rust::ClipperOffset::new(2.0, 0.0, false, false);
        engine.add_paths(
            &rings,
            clipper2_rust::JoinType::Miter,
            clipper2_rust::EndType::Polygon,
        );
        let mut grown = clipper2_rust::Paths64::new();
        engine.execute(slack * NM, &mut grown);
        Self {
            grown,
            slack,
            noise_mm2: tolerance * tolerance,
        }
    }

    /// Whether the mark stays on the material: inside the outer contour and
    /// outside every hole, to within the slack, so that lines may run edge to
    /// edge. A stroke is tested along its flattened lines; a fill by the area
    /// it covers (every sub-path closed, by its fill rule), which must not
    /// reach into a hole, where it would mark a part nested in it.
    fn holds(&self, mark: &Mark, lines: &[Vec<Point>], mark_bounds: [f64; 4]) -> bool {
        use clipper2_rust::{ClipType, Clipper64, FillRule as Rule, Paths64, Rect64};
        let mut clipper = Clipper64::new();
        let (mut closed, mut open) = (Paths64::new(), Paths64::new());
        let rule = match mark.paint {
            Paint::Stroke => {
                let paths: Paths64 = mark
                    .paths
                    .iter()
                    .zip(lines)
                    .map(|(path, points)| {
                        let mut line = to_path(points);
                        if path.closed
                            && let Some(&first) = line.first()
                        {
                            line.push(first);
                        }
                        line
                    })
                    .collect();
                clipper.add_open_subject(&paths);
                Rule::NonZero
            }
            Paint::Fill(rule) => {
                clipper.add_subject(&lines.iter().map(|l| to_path(l)).collect());
                match rule {
                    FillRule::NonZero => Rule::NonZero,
                    FillRule::EvenOdd => Rule::EvenOdd,
                }
            }
        };
        // Only the material near the mark matters: cropping it to the mark's
        // bounds (in linear time) keeps the boolean operation small on large
        // outlines.
        let [x0, y0, x1, y1] = mark_bounds.map(|v| v * NM);
        let margin = 2.0 * self.slack * NM + 1.0;
        let window = Rect64::new(
            (x0 - margin).floor() as i64,
            (y0 - margin).floor() as i64,
            (x1 + margin).ceil() as i64,
            (y1 + margin).ceil() as i64,
        );
        clipper.add_clip(&clipper2_rust::rect_clip_64(&window, &self.grown));
        if !clipper.execute(ClipType::Difference, rule, &mut closed, Some(&mut open)) {
            return false;
        }
        // Clipper2 may leave a point or a nanometre stub where a line meets the
        // grown boundary, and slivers along it from a fill.
        let stray_line = open.iter().any(|piece| {
            piece
                .windows(2)
                .map(|w| ((w[1].x - w[0].x) as f64).hypot((w[1].y - w[0].y) as f64))
                .sum::<f64>()
                > CLIPPER_STUB_NM
        });
        let stray_area = closed
            .iter()
            .map(|ring| signed_area(&from_path(ring)).abs())
            .sum::<f64>()
            > self.noise_mm2;
        !stray_line && !stray_area
    }
}
