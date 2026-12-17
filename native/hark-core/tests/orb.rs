//! Orb geometry seam: symbol polylines in the -1..1 box + arc-length sampling.
//!
//! Expected values are hard-coded literals executed from the JS engine at
//! `src/engine/02a_orb_theme.js:1-59` (`GL_TAU`, `harkArc`, `harkBox`,
//! `harkGear`, `GL_SYMBOLS`), `:278-303` (`harkSample`), and
//! `src/engine/02c_orb.js:122,185-186` (`wrap`, `crossing`, `partner`).
//! JS semantics are kept verbatim: arc/box/gear include both endpoints,
//! box appends one closing point, sampling walks segments by cumulative
//! length at bucket midpoints, and an unknown kind is an error (JS throws
//! `TypeError: GL_SYMBOLS[kind] is not iterable`).

use hark_core::orb::{arc, box_path, crossing, gear, partner, sample, symbol, wrap, Point, GL_TAU};

fn near(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-12
}

fn near_pt(p: Point, x: f64, y: f64) -> bool {
    near(p.0, x) && near(p.1, y)
}

#[test]
fn tau_matches_js_math_pi_times_two() {
    assert_eq!(GL_TAU, 6.283185307179586);
}

#[test]
fn arc_ring_includes_both_endpoints() {
    let ring = arc(0.0, 0.0, 0.8, 0.8, 0.0, GL_TAU);
    assert_eq!(ring.len(), 41);
    assert!(near_pt(ring[0], 0.8, 0.0), "first={:?}", ring[0]);
    assert!(near_pt(ring[10], 0.0, 0.8), "i=10 {:?}", ring[10]);
    assert!(near_pt(ring[40], 0.8, 0.0), "last={:?}", ring[40]);
}

#[test]
fn box_has_four_corners_plus_closing_point() {
    let b = box_path(-0.92, -0.74, 0.92, 0.74, 0.16);
    assert_eq!(b.len(), 165);
    assert!(near_pt(b[0], 0.76, -0.74), "first={:?}", b[0]);
    assert!(near_pt(b[41], 0.92, 0.58), "seam={:?}", b[41]);
    assert!(near_pt(b[82], -0.76, 0.74), "third={:?}", b[82]);
    assert!(near_pt(b[164], 0.76, -0.74), "last={:?}", b[164]);
}

#[test]
fn gear_has_161_points_starting_on_axis() {
    let g = gear();
    assert_eq!(g.len(), 161);
    assert!(near_pt(g[0], 0.72, 0.0), "first={:?}", g[0]);
    assert!(near_pt(g[20], 0.509116882454314, 0.509116882454314), "i=20 {:?}", g[20]);
    assert!(near_pt(g[160], 0.72, 0.0), "last={:?}", g[160]);
}

#[test]
fn symbol_table_covers_probed_kinds_with_probed_sizes() {
    // (kind, paths, total points, perimeter) executed from GL_SYMBOLS.
    let expect: &[(&str, usize, usize, f64)] = &[
        ("ring", 1, 41, 5.021382126582),
        ("idle", 1, 41, 1.631949191139),
        ("file", 3, 12, 8.598822509939),
        ("audio", 6, 12, 6.680000000000),
        ("todo", 6, 15, 5.419726170226),
        ("board", 3, 495, 11.284834476220),
        ("tool", 2, 202, 12.234972701047),
    ];
    for &(kind, paths, pts, perimeter) in expect {
        let sym = symbol(kind).unwrap_or_else(|| panic!("missing kind {kind}"));
        assert_eq!(sym.len(), paths, "{kind} paths");
        assert_eq!(sym.iter().map(|p| p.len()).sum::<usize>(), pts, "{kind} points");
        let mut total = 0.0;
        for path in sym {
            for w in path.windows(2) {
                total += (w[1].0 - w[0].0).hypot(w[1].1 - w[0].1);
            }
        }
        assert!((total - perimeter).abs() < 1e-9, "{kind} perimeter {total} != {perimeter}");
    }
    assert!(symbol("nope").is_none());
    assert!(symbol("RING").is_none());
}

#[test]
fn sample_ring_five_points_hit_executed_golden() {
    let pts = sample("ring", 5).expect("ring");
    assert_eq!(pts.len(), 5);
    let golden: [(f64, f64); 5] = [
        (0.647213595499958, 0.470228201833978),
        (-0.247213595499957, 0.760845213036123),
        (-0.8, 0.0),
        (-0.247213595499960, -0.760845213036122),
        (0.647213595499957, -0.470228201833980),
    ];
    for (p, (x, y)) in pts.iter().zip(golden.iter()) {
        assert!(near_pt(*p, *x, *y), "got {:?} want ({x},{y})", p);
    }
}

#[test]
fn sample_terminal_and_tool_match_executed_golden() {
    let t = sample("terminal", 7).expect("terminal");
    assert_eq!(t.len(), 7);
    assert!(near_pt(t[0], 0.92, -0.269186625497941), "t0={:?}", t[0]);
    assert!(near_pt(t[5], 0.578125963994951, -0.74), "t5={:?}", t[5]);
    assert!(near_pt(t[6], -0.455871431700483, 0.268697145360386), "t6={:?}", t[6]);
    let g = sample("tool", 9).expect("tool");
    assert_eq!(g.len(), 9);
    assert!(near_pt(g[0], 0.698956701581029, 0.282943327095185), "g0={:?}", g[0]);
    assert!(near_pt(g[8], -0.192048833823185, -0.229284708033301), "g8={:?}", g[8]);
}

#[test]
fn sample_edges_match_js() {
    // n=1: midpoint of the whole perimeter — far side of the idle ring.
    let one = sample("idle", 1).expect("idle");
    assert_eq!(one.len(), 1);
    assert!(near_pt(one[0], -0.26, 0.0), "one={:?}", one[0]);
    // n=0 and unknown kind: JS returns [] / throws; the port is None / empty.
    assert!(sample("ring", 0).expect("ring").is_empty());
    assert!(sample("nope", 3).is_none());
}

#[test]
fn wrap_matches_js_atan2_sin_cos() {
    // Executed literals from 02c_orb.js:122 `wrap = a => Math.atan2(Math.sin(a), Math.cos(a))`.
    let cases: &[(f64, f64)] = &[
        (0.0, 0.0),
        (1.5707963267948966, 1.5707963267948966),
        (3.141592653589793, 3.141592653589793),
        (-1.5707963267948966, -1.5707963267948966),
        (6.283185307179586, -2.4492935982947064e-16),
        (-6.283185307179586, 2.4492935982947064e-16),
        (7.853981633974483, 1.5707963267948963),
        (-7.853981633974483, -1.5707963267948963),
        (9.42477796076938, 3.1415926535897927),
        (7.0, 0.7168146928204135),
        (-7.0, -0.7168146928204135),
        (100.0, -0.5309649148733837),
        (-100.0, 0.5309649148733837),
        (0.1, 0.1),
        (-0.1, -0.1),
        (3.1415895119971395, 3.1415895119971395),
        (1e-9, 1e-9),
    ];
    for &(a, want) in cases {
        let got = wrap(a);
        assert!(near(got, want), "wrap({a}) = {got} want {want}");
    }
    assert!(wrap(f64::NAN).is_nan());
    assert!(wrap(f64::INFINITY).is_nan());
    assert!(wrap(f64::NEG_INFINITY).is_nan());
}

#[test]
fn crossing_matches_js_including_negative_remainders() {
    // Executed literals from 02c_orb.js:185; JS `%` keeps the dividend's sign.
    assert_eq!(crossing(0), [(0, 3, 0.0), (1, 4, 0.3)]);
    assert_eq!(crossing(1), [(1, 4, 0.0), (2, 5, 0.3)]);
    assert_eq!(crossing(5), [(5, 2, 0.0), (0, 3, 0.3)]);
    assert_eq!(crossing(6), [(0, 3, 0.0), (1, 4, 0.3)]);
    assert_eq!(crossing(-1), [(-1, 2, 0.0), (0, 3, 0.3)]);
    assert_eq!(crossing(-4), [(-4, -1, 0.0), (-3, 0, 0.3)]);
    assert_eq!(crossing(100), [(4, 1, 0.0), (5, 2, 0.3)]);
}

#[test]
fn partner_finds_first_pair_or_none() {
    // Executed literals from 02c_orb.js:186 `pairs.find(p => p[0] === place || p[1] === place)`.
    assert_eq!(partner(&crossing(0), 0), Some(&(0, 3, 0.0)));
    assert_eq!(partner(&crossing(0), 4), Some(&(1, 4, 0.3)));
    assert_eq!(partner(&crossing(0), 2), None);
    assert_eq!(partner(&crossing(1), 1), Some(&(1, 4, 0.0)));
    assert_eq!(partner(&crossing(2), 5), Some(&(2, 5, 0.0)));
    assert_eq!(partner(&crossing(3), 3), Some(&(3, 0, 0.0)));
    assert_eq!(partner(&crossing(6), 2), None);
}
