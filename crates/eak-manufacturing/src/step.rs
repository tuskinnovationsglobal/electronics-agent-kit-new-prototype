//! Pure-Rust ISO-10303-21 AP214 `.step` exporter for `PCB_SUBSTRATE` and placed component
//! solids.
//!
//! Preserves flattened arc edges via `Board::outline_path()` and explicitly lists any
//! footprints whose library definition lacks `body_height` under
//! `StepExportReport::unknown_height_fallbacks` (never silently inventing verified geometry).

use eak_core::geom::to_mm;
use eak_core::{Headroom, Project, Side};
use serde::{Deserialize, Serialize};
use std::fmt::Write as _;

const FALLBACK_BODY_HEIGHT_MM: f64 = 1.0;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StepExportError {
    EmptyOutline,
}

impl std::fmt::Display for StepExportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            StepExportError::EmptyOutline => {
                write!(
                    f,
                    "board has no closed outline (at least 3 vertices required for STEP export)"
                )
            }
        }
    }
}

impl std::error::Error for StepExportError {}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UnknownHeightFallback {
    pub refdes: String,
    pub component_id: String,
    pub fallback_height_mm: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StepExportReport {
    pub substrate_vertices: usize,
    pub board_thickness_mm: f64,
    pub component_count: usize,
    pub unknown_height_fallbacks: Vec<UnknownHeightFallback>,
    pub unmapped_footprints: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StepExportOutput {
    pub step_text: String,
    pub report: StepExportReport,
}

struct StepWriter {
    next_id: usize,
    body: String,
}

impl StepWriter {
    fn new() -> Self {
        Self {
            next_id: 1,
            body: String::with_capacity(8192),
        }
    }

    fn push(&mut self, entity: &str) -> usize {
        let id = self.next_id;
        self.next_id += 1;
        writeln!(self.body, "#{id}={entity};").unwrap();
        id
    }

    fn point(&mut self, x: f64, y: f64, z: f64) -> usize {
        self.push(&format!("CARTESIAN_POINT('',({x:.6},{y:.6},{z:.6}))"))
    }

    fn direction(&mut self, x: f64, y: f64, z: f64) -> usize {
        self.push(&format!("DIRECTION('',({x:.6},{y:.6},{z:.6}))"))
    }

    fn vertex(&mut self, x: f64, y: f64, z: f64) -> usize {
        let p = self.point(x, y, z);
        self.push(&format!("VERTEX_POINT('',#{p})"))
    }

    /// Emit a closed `MANIFOLD_SOLID_BREP` extruded prism from a 2D CCW/CW polygon `pts_mm`
    /// between `z0` and `z1`.
    fn extrude_prism(&mut self, name: &str, pts_mm: &[(f64, f64)], z0: f64, z1: f64) -> usize {
        let n = pts_mm.len();
        let bottom_verts: Vec<usize> = pts_mm.iter().map(|&(x, y)| self.vertex(x, y, z0)).collect();
        let top_verts: Vec<usize> = pts_mm.iter().map(|&(x, y)| self.vertex(x, y, z1)).collect();

        // Bottom cap, top cap, and side faces.
        let mut faces = Vec::with_capacity(n + 2);

        // Bottom face
        let b_edges = self.loop_edges(&bottom_verts, pts_mm, z0, true);
        let b_loop = self.push(&format!("EDGE_LOOP('',({}))", join_refs(&b_edges)));
        let b_bound = self.push(&format!("FACE_OUTER_BOUND('',#{},.T.)", b_loop));
        let b_orig = self.point(0.0, 0.0, z0);
        let b_norm = self.direction(0.0, 0.0, -1.0);
        let b_ref = self.direction(1.0, 0.0, 0.0);
        let b_ax = self.push(&format!(
            "AXIS2_PLACEMENT_3D('',#{b_orig},#{b_norm},#{b_ref})"
        ));
        let b_plane = self.push(&format!("PLANE('',#{})", b_ax));
        faces.push(self.push(&format!(
            "ADVANCED_FACE('',(#{}),#{},.T.)",
            b_bound, b_plane
        )));

        // Top face
        let t_edges = self.loop_edges(&top_verts, pts_mm, z1, false);
        let t_loop = self.push(&format!("EDGE_LOOP('',({}))", join_refs(&t_edges)));
        let t_bound = self.push(&format!("FACE_OUTER_BOUND('',#{},.T.)", t_loop));
        let t_orig = self.point(0.0, 0.0, z1);
        let t_norm = self.direction(0.0, 0.0, 1.0);
        let t_ref = self.direction(1.0, 0.0, 0.0);
        let t_ax = self.push(&format!(
            "AXIS2_PLACEMENT_3D('',#{t_orig},#{t_norm},#{t_ref})"
        ));
        let t_plane = self.push(&format!("PLANE('',#{})", t_ax));
        faces.push(self.push(&format!(
            "ADVANCED_FACE('',(#{}),#{},.T.)",
            t_bound, t_plane
        )));

        // Side quad faces
        for i in 0..n {
            let j = (i + 1) % n;
            let (x0, y0) = pts_mm[i];
            let (x1, y1) = pts_mm[j];
            let quad_verts = [bottom_verts[i], bottom_verts[j], top_verts[j], top_verts[i]];
            let quad_pts = [(x0, y0, z0), (x1, y1, z0), (x1, y1, z1), (x0, y0, z1)];
            let mut q_edges = Vec::with_capacity(4);
            for k in 0..4 {
                let kn = (k + 1) % 4;
                let dx = quad_pts[kn].0 - quad_pts[k].0;
                let dy = quad_pts[kn].1 - quad_pts[k].1;
                let dz = quad_pts[kn].2 - quad_pts[k].2;
                let len = (dx * dx + dy * dy + dz * dz).sqrt().max(1e-9);
                let dir = self.direction(dx / len, dy / len, dz / len);
                let vec = self.push(&format!("VECTOR('',#{},1.)", dir));
                let p = self.point(quad_pts[k].0, quad_pts[k].1, quad_pts[k].2);
                let line = self.push(&format!("LINE('',#{p},#{vec})"));
                let ec = self.push(&format!(
                    "EDGE_CURVE('',#{},#{},#{line},.T.)",
                    quad_verts[k], quad_verts[kn]
                ));
                q_edges.push(self.push(&format!("ORIENTED_EDGE('',*,*,#{ec},.T.)")));
            }
            let s_loop = self.push(&format!("EDGE_LOOP('',({}))", join_refs(&q_edges)));
            let s_bound = self.push(&format!("FACE_OUTER_BOUND('',#{},.T.)", s_loop));
            let ex = x1 - x0;
            let ey = y1 - y0;
            let elen = (ex * ex + ey * ey).sqrt().max(1e-9);
            let s_orig = self.point(x0, y0, z0);
            let s_norm = self.direction(ey / elen, -ex / elen, 0.0);
            let s_ref = self.direction(ex / elen, ey / elen, 0.0);
            let s_ax = self.push(&format!(
                "AXIS2_PLACEMENT_3D('',#{s_orig},#{s_norm},#{s_ref})"
            ));
            let s_plane = self.push(&format!("PLANE('',#{})", s_ax));
            faces.push(self.push(&format!(
                "ADVANCED_FACE('',(#{}),#{},.T.)",
                s_bound, s_plane
            )));
        }

        let shell = self.push(&format!("CLOSED_SHELL('',({}))", join_refs(&faces)));
        self.push(&format!("MANIFOLD_SOLID_BREP('{name}',#{shell})"))
    }

    fn loop_edges(
        &mut self,
        verts: &[usize],
        pts_mm: &[(f64, f64)],
        z: f64,
        reverse: bool,
    ) -> Vec<usize> {
        let n = verts.len();
        let mut edges = Vec::with_capacity(n);
        for idx in 0..n {
            let (i, j) = if reverse {
                let a = (n - idx) % n;
                let b = (n - idx - 1) % n;
                (a, b)
            } else {
                (idx, (idx + 1) % n)
            };
            let dx = pts_mm[j].0 - pts_mm[i].0;
            let dy = pts_mm[j].1 - pts_mm[i].1;
            let len = (dx * dx + dy * dy).sqrt().max(1e-9);
            let dir = self.direction(dx / len, dy / len, 0.0);
            let vec = self.push(&format!("VECTOR('',#{},1.)", dir));
            let p = self.point(pts_mm[i].0, pts_mm[i].1, z);
            let line = self.push(&format!("LINE('',#{p},#{vec})"));
            let ec = self.push(&format!(
                "EDGE_CURVE('',#{},#{},#{line},.T.)",
                verts[i], verts[j]
            ));
            edges.push(self.push(&format!("ORIENTED_EDGE('',*,*,#{ec},.T.)")));
        }
        edges
    }
}

fn join_refs(ids: &[usize]) -> String {
    ids.iter()
        .map(|id| format!("#{id}"))
        .collect::<Vec<_>>()
        .join(",")
}

/// Export `project` as an ISO-10303-21 AP214 `.step` assembly containing `PCB_SUBSTRATE`
/// (preserving flattened arc edges via `Board::outline_path()`) and placed component solids.
pub fn export_step(project: &Project) -> Result<StepExportOutput, StepExportError> {
    let outline_pts = project.pcb.board.outline_path();
    if outline_pts.len() < 3 {
        return Err(StepExportError::EmptyOutline);
    }

    let pts_mm: Vec<(f64, f64)> = outline_pts
        .iter()
        .map(|p| (to_mm(p.x), to_mm(p.y)))
        .collect();
    let thickness_mm = to_mm(project.pcb.board.stackup.board_thickness).max(0.1);

    let mut w = StepWriter::new();
    let mut solids = Vec::new();
    solids.push(w.extrude_prism("PCB_SUBSTRATE", &pts_mm, -thickness_mm, 0.0));

    let mut unknown_height_fallbacks = Vec::new();
    let mut unmapped_footprints = Vec::new();
    let mut component_count = 0usize;

    for fp in project.pcb.footprints.values() {
        let Some(def) = project.library.get(&fp.component_id) else {
            unmapped_footprints.push(fp.refdes.clone());
            continue;
        };
        let (cw, ch) = fp.rotation.apply_size(
            def.footprint.courtyard_half_w * 2,
            def.footprint.courtyard_half_h * 2,
        );
        let sx = to_mm(cw * 85 / 100).max(0.2);
        let sy = to_mm(ch * 85 / 100).max(0.2);
        let sz = match def.footprint.body_height {
            Some(h) if h > 0 => to_mm(h),
            _ => {
                unknown_height_fallbacks.push(UnknownHeightFallback {
                    refdes: fp.refdes.clone(),
                    component_id: fp.component_id.clone(),
                    fallback_height_mm: FALLBACK_BODY_HEIGHT_MM,
                });
                FALLBACK_BODY_HEIGHT_MM
            }
        };
        let cx = to_mm(fp.position.x);
        let cy = to_mm(fp.position.y);
        let (hx, hy) = (sx / 2.0, sy / 2.0);
        // Boxes of the body: x and y ranges, and heights above the board.
        let mut boxes = vec![((cx - hx, cx + hx), (cy - hy, cy + hy), (0.0, sz))];
        let court = def.footprint.courtyard_area();
        let room = def.footprint.cavity();
        let place = |a: &eak_core::Area| a.placed(fp.position, fp.rotation, fp.side).bbox();
        if let Some((o, i, head)) =
            room.and_then(|c| Some((place(&court)?, place(&c.area)?, c.headroom)))
        {
            // A shield can: four walls, and the lid above the room when there is one.
            let (ox, oy) = (
                (to_mm(o.min.x), to_mm(o.max.x)),
                (to_mm(o.min.y), to_mm(o.max.y)),
            );
            let (ix, iy) = (
                (to_mm(i.min.x), to_mm(i.max.x)),
                (to_mm(i.min.y), to_mm(i.max.y)),
            );
            boxes = vec![
                ((ox.0, ix.0), oy, (0.0, sz)),
                ((ix.1, ox.1), oy, (0.0, sz)),
                (ix, (oy.0, iy.0), (0.0, sz)),
                (ix, (iy.1, oy.1), (0.0, sz)),
            ];
            if let Headroom::Below(clear) = head {
                boxes.push((ix, iy, (to_mm(clear), sz)));
            }
            boxes.retain(|(x, y, z)| x.1 - x.0 > 1e-3 && y.1 - y.0 > 1e-3 && z.1 - z.0 > 1e-3);
        }
        let safe_name = fp.refdes.replace('\'', "_");
        for (x, y, z) in boxes {
            let corners = [(x.0, y.0), (x.1, y.0), (x.1, y.1), (x.0, y.1)];
            let (z0, z1) = match fp.side {
                Side::Top => z,
                Side::Bottom => (-thickness_mm - z.1, -thickness_mm - z.0),
            };
            solids.push(w.extrude_prism(&safe_name, &corners, z0, z1));
        }
        component_count += 1;
    }

    let origin = w.point(0.0, 0.0, 0.0);
    let z_dir = w.direction(0.0, 0.0, 1.0);
    let x_dir = w.direction(1.0, 0.0, 0.0);
    let ax = w.push(&format!(
        "AXIS2_PLACEMENT_3D('',#{origin},#{z_dir},#{x_dir})"
    ));
    let mut rep_items = vec![ax];
    rep_items.extend(solids);
    let ctx = w.push("(GEOMETRIC_REPRESENTATION_CONTEXT(3)GLOBAL_UNCERTAINTY_ASSIGNED_CONTEXT((#999999))GLOBAL_UNIT_ASSIGNED_CONTEXT((#999997,#999998))REPRESENTATION_CONTEXT('EAK','3D'))");
    let len_unit = w.push("(LENGTH_UNIT()NAMED_UNIT(*)SI_UNIT(.MILLI.,.METRE.))");
    let ang_unit = w.push("(NAMED_UNIT(*)PLANE_ANGLE_UNIT()SI_UNIT($,.RADIAN.))");
    let unc = w.push(&format!("UNCERTAINTY_MEASURE_WITH_UNIT(LENGTH_MEASURE(1.E-06),#{len_unit},'distance_accuracy_value','confusion accuracy')"));
    let _shape_rep = w.push(&format!(
        "ADVANCED_BREP_SHAPE_REPRESENTATION('EAK_PCB',({}),#{ctx})",
        join_refs(&rep_items)
    ));
    let body_text = w
        .body
        .replace("#999997", &format!("#{len_unit}"))
        .replace("#999998", &format!("#{ang_unit}"))
        .replace("#999999", &format!("#{unc}"));

    let proj_name = if project.name.trim().is_empty() {
        "eak_board"
    } else {
        project.name.trim()
    };
    let mut step_text = String::with_capacity(body_text.len() + 512);
    writeln!(step_text, "ISO-10303-21;").unwrap();
    writeln!(step_text, "HEADER;").unwrap();
    writeln!(step_text, "FILE_DESCRIPTION(('EAK PCB Assembly'),'2;1');").unwrap();
    writeln!(
        step_text,
        "FILE_NAME('{proj_name}.step','2026-01-01T00:00:00',('EAK'),('Tusk Innovations'),'EAK STEP AP214','EAK','');"
    )
    .unwrap();
    writeln!(
        step_text,
        "FILE_SCHEMA(('AUTOMOTIVE_DESIGN {{ 1 0 10303 214 1 1 1 1 }}'));"
    )
    .unwrap();
    writeln!(step_text, "ENDSEC;").unwrap();
    writeln!(step_text, "DATA;").unwrap();
    step_text.push_str(&body_text);
    writeln!(step_text, "ENDSEC;").unwrap();
    writeln!(step_text, "END-ISO-10303-21;").unwrap();

    Ok(StepExportOutput {
        step_text,
        report: StepExportReport {
            substrate_vertices: pts_mm.len(),
            board_thickness_mm: thickness_mm,
            component_count,
            unknown_height_fallbacks,
            unmapped_footprints,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use eak_core::builtin;
    use eak_core::geom::{Point, Rotation};
    use eak_core::pcb_objects::OutlineArc;
    use eak_core::FootprintInstance;
    use std::collections::BTreeMap;

    #[test]
    fn step_export_preserves_flattened_arc_substrate_and_reports_unknown_body_heights() {
        let mut p = Project::new("step-demo");
        p.pcb.board.outline = vec![
            Point::mm(0.0, 0.0),
            Point::mm(30.0, 0.0),
            Point::mm(30.0, 20.0),
            Point::mm(0.0, 20.0),
        ];
        p.pcb.board.outline_arcs = vec![OutlineArc {
            edge: 1,
            sweep_deg: 90.0,
        }];
        let mut conn = builtin::get("CONN_1x02_P2.54").unwrap();
        conn.footprint.body_height = None;
        p.library.insert(conn.id.clone(), conn);
        p.pcb.footprints.insert(
            "fp1".into(),
            FootprintInstance {
                id: "fp1".into(),
                symbol_id: "s1".into(),
                component_id: "CONN_1x02_P2.54".into(),
                refdes: "J1".into(),
                position: Point::mm(10.0, 10.0),
                rotation: Rotation::R0,
                side: Side::Top,
                pad_nets: BTreeMap::new(),
                locked: false,
            },
        );

        let out = export_step(&p).expect("step export");
        assert!(out.step_text.starts_with("ISO-10303-21;"));
        assert!(out.step_text.contains("AUTOMOTIVE_DESIGN"));
        assert!(out
            .step_text
            .contains("MANIFOLD_SOLID_BREP('PCB_SUBSTRATE'"));
        assert!(out.step_text.contains("MANIFOLD_SOLID_BREP('J1'"));
        assert!(out.step_text.trim_end().ends_with("END-ISO-10303-21;"));
        assert!(
            out.report.substrate_vertices > 4,
            "flattened arc edge should expand substrate vertices"
        );
        assert_eq!(out.report.component_count, 1);
        assert_eq!(out.report.unknown_height_fallbacks.len(), 1);
        assert_eq!(out.report.unknown_height_fallbacks[0].refdes, "J1");
        assert_eq!(
            out.report.unknown_height_fallbacks[0].fallback_height_mm,
            1.0
        );
    }

    #[test]
    fn step_export_empty_outline_returns_error() {
        let p = Project::new("empty");
        assert_eq!(export_step(&p), Err(StepExportError::EmptyOutline));
    }
}
