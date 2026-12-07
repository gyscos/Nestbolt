//! Shared layer/colour inventory and explicit cut selection for both readers.
use std::collections::BTreeMap;

use anyhow::{Result, bail};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{
    Diagnostics, FailureReason, Import, ImportEntry, ImportFailed, ImportReport, ImportSource,
    ImportedPart, NM, Options, Piece, SILENT_JOIN_MM, SkipReason, assemble, dist, to_path,
};
use crate::artwork::{Mark, Paint, Subpath};
use crate::curves::{Contour, Point, bounds, contains, signed_area};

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
    /// Each paint the entity is drawn with, and its colour.
    pub paints: Vec<(Paint, String)>,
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
                let group = format!(
                    "geometry on layer {:?}, colour {color}: excluded by cut selection",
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
                let entity_pieces = e.pieces?;
                // A stroked cut that is also filled engraves its area: keep the
                // fill as a mark.
                let stroked = e.paints.iter().any(|(paint, _)| *paint == Paint::Stroke);
                if options.keep_artwork && stroked {
                    let fills = e
                        .paints
                        .into_iter()
                        .filter(|(paint, _)| *paint != Paint::Stroke);
                    marks.extend(entity_marks(
                        entity_pieces.clone(),
                        fills.collect(),
                        options,
                    ));
                }
                pieces.extend(entity_pieces.into_iter().map(|mut piece| {
                    piece.source.color = Some(color.clone());
                    piece
                }));
            } else if options.keep_artwork
                && geometry
                && ignore.is_none()
                && !sheet_layer(options, &e.layer)
                && let Ok(entity_pieces) = e.pieces
            {
                marks.extend(entity_marks(entity_pieces, e.paints, options));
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
            attach_marks(&mut parts, marks, options.tolerance, &mut warnings);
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
fn sheet_layer(options: &Options, layer: &str) -> bool {
    match &options.sheet_layers {
        Some(layers) => layers.iter().any(|l| l.eq_ignore_ascii_case(layer)),
        None => layer.eq_ignore_ascii_case("SHEET"),
    }
}

/// The marks of an entity drawn with `paints`: one per sub-path for a stroke,
/// which lines may belong to different parts, and one per fill, whose
/// sub-paths combine by its fill rule. Fills that enclose no area (such as
/// SVG's default black fill on an open line) are left out.
fn entity_marks(pieces: Vec<Piece>, paints: Vec<(Paint, String)>, options: &Options) -> Vec<Mark> {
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
    for (paint, color) in paints {
        let color = color_key(&color);
        match paint {
            Paint::Stroke => marks.extend(paths.iter().map(|path| Mark {
                color: color.clone(),
                paint,
                paths: vec![path.clone()],
            })),
            Paint::Fill(_) => {
                let area: f64 = paths
                    .iter()
                    .filter_map(|p| p.points(options.tolerance).ok())
                    .map(|points| signed_area(&points).abs())
                    .sum();
                if area > options.tolerance * options.tolerance {
                    marks.push(Mark {
                        color,
                        paint,
                        paths: paths.clone(),
                    });
                }
            }
        }
    }
    marks
}

/// Give each mark to the smallest part whose material holds all of it (see
/// [`Material::holds`]); report the marks that lie on no single part, per
/// colour.
fn attach_marks(
    parts: &mut [ImportedPart],
    marks: Vec<Mark>,
    tolerance: f64,
    warnings: &mut Diagnostics,
) {
    let slack = 2.0 * tolerance;
    let mut materials: Vec<Option<Material>> = parts.iter().map(|_| None).collect();
    let mut outside = BTreeMap::<String, usize>::new();
    for mark in marks {
        let owner = mark
            .paths
            .iter()
            .map(|p| p.points(tolerance).ok())
            .collect::<Option<Vec<_>>>()
            .and_then(|lines| {
                let all: Vec<Point> = lines.concat();
                let [x0, y0, x1, y1] = bounds(&all);
                (0..parts.len())
                    .filter(|&i| {
                        let b = parts[i].bounds;
                        x0 >= b[0] - slack
                            && y0 >= b[1] - slack
                            && x1 <= b[2] + slack
                            && y1 <= b[3] + slack
                    })
                    .filter(|&i| {
                        materials[i]
                            .get_or_insert_with(|| Material::new(&parts[i].polygon, slack))
                            .holds(&mark, &lines)
                    })
                    .min_by(|&a, &b| parts[a].area.total_cmp(&parts[b].area))
            });
        match owner.and_then(|i| parts[i].artwork.as_mut()) {
            Some(artwork) => artwork.marks.push(mark),
            None => *outside.entry(mark.color).or_default() += 1,
        }
    }
    for (color, count) in outside {
        warnings.push(
            ImportEntry::MarksOutsideParts {
                color: color.clone(),
                count,
            },
            format!(
                "left out {count} unselected element(s) of colour {color} that lie on no single part"
            ),
        );
    }
}

/// A part's material (outer contour less its holes) grown by a slack, in
/// Clipper2 coordinates, with its holes for the fill test.
struct Material {
    grown: clipper2_rust::Paths64,
    holes: Vec<Vec<Point>>,
}

impl Material {
    fn new(polygon: &nestbolt_validator::Polygon, slack: f64) -> Self {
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
            holes: polygon.holes.clone(),
        }
    }

    /// Whether every flattened line of the mark stays on the material: inside
    /// the outer contour and outside every hole, to within the slack, so that
    /// lines may run edge to edge. A fill must also enclose no hole, where it
    /// would mark a part nested in it.
    fn holds(&self, mark: &Mark, lines: &[Vec<Point>]) -> bool {
        use clipper2_rust::{ClipType, Clipper64, FillRule, Paths64};
        let open: Paths64 = mark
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
        let mut clipper = Clipper64::new();
        clipper.add_open_subject(&open);
        clipper.add_clip(&self.grown);
        let (mut closed, mut off) = (Paths64::new(), Paths64::new());
        if !clipper.execute(
            ClipType::Difference,
            FillRule::NonZero,
            &mut closed,
            Some(&mut off),
        ) {
            return false;
        }
        // Clipper2 may leave a point or a nanometre stub where a line meets
        // the grown boundary.
        let stray = off.iter().any(|piece| {
            piece
                .windows(2)
                .map(|w| ((w[1].x - w[0].x) as f64).hypot((w[1].y - w[0].y) as f64))
                .sum::<f64>()
                > 10.0
        });
        if stray {
            return false;
        }
        match mark.paint {
            Paint::Stroke => true,
            Paint::Fill(_) => !self.holes.iter().any(|hole| {
                lines.iter().zip(&mark.paths).any(|(points, path)| {
                    path.closed && hole.first().is_some_and(|&q| contains(points, q))
                })
            }),
        }
    }
}
