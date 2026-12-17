//! Orb geometry: symbol polylines in the -1..1 box, arc-length sampling, and
//! the six-blob swap helpers.
//!
//! Ported from `src/engine/02a_orb_theme.js:1-59` and `:278-303` with JS
//! semantics preserved: both-endpoint arcs, the box closing point, and
//! bucket-midpoint sampling; an unknown kind is `None` (JS throws). Swap
//! helpers from `src/engine/02c_orb.js:122,185-186` keep JS `%` (sign of the
//! dividend) and `atan2(sin(a), cos(a))` wrapping verbatim.

use std::f64::consts::PI;

/// Halo angle constant (`GL_TAU = Math.PI * 2`).
pub const GL_TAU: f64 = PI * 2.0;

/// One point in symbol space: `(x, y)` inside the -1..1 box.
pub type Point = (f64, f64);

/// Ellipse arc from `from` to `to` radians, 41 points inclusive (`harkArc`).
pub fn arc(x: f64, y: f64, rx: f64, ry: f64, from: f64, to: f64) -> Vec<Point> {
    (0..=40)
        .map(|i| {
            let a = from + (to - from) * i as f64 / 40.0;
            (x + a.cos() * rx, y + a.sin() * ry)
        })
        .collect()
}

/// Rounded rectangle outline plus one closing point (`harkBox`).
pub fn box_path(l: f64, t: f64, r: f64, b: f64, c: f64) -> Vec<Point> {
    let q = PI / 2.0;
    let mut pts = arc(r - c, t + c, c, c, -q, 0.0);
    pts.extend(arc(r - c, b - c, c, c, 0.0, q));
    pts.extend(arc(l + c, b - c, c, c, q, q * 2.0));
    pts.extend(arc(l + c, t + c, c, c, q * 2.0, q * 3.0));
    pts.push((r - c, t));
    pts
}

/// Eight-tooth gear outline, 161 points closed (`harkGear`).
pub fn gear() -> Vec<Point> {
    (0..=160)
        .map(|i| {
            let a = i as f64 / 160.0 * GL_TAU;
            let scale = 0.72 + 0.22 * ((a * 8.0).sin() * 3.0).clamp(-1.0, 1.0);
            (a.cos() * scale, a.sin() * scale)
        })
        .collect()
}

/// The fixed symbol paths for one kind (`GL_SYMBOLS[kind]`).
pub fn symbol(kind: &str) -> Option<&'static [Vec<Point>]> {
    // Leaked once per kind on first view; geometry is fixed, so the box is stable.
    fn leak(paths: Vec<Vec<Point>>) -> &'static [Vec<Point>] {
        Box::leak(paths.into_boxed_slice())
    }
    Some(match kind {
        "ring" => leak(vec![arc(0.0, 0.0, 0.8, 0.8, 0.0, GL_TAU)]),
        "idle" => leak(vec![arc(0.0, 0.0, 0.26, 0.26, 0.0, GL_TAU)]),
        "terminal" => leak(vec![
            box_path(-0.92, -0.74, 0.92, 0.74, 0.16),
            vec![(-0.52, -0.32), (-0.12, 0.0), (-0.52, 0.32)],
            vec![(0.04, 0.34), (0.52, 0.34)],
        ]),
        "web" => leak(vec![
            arc(0.0, 0.0, 0.94, 0.94, 0.0, GL_TAU),
            arc(0.0, 0.0, 0.4, 0.94, 0.0, GL_TAU),
            vec![(-0.94, 0.0), (0.94, 0.0)],
        ]),
        "file" => leak(vec![
            vec![
                (0.2, -0.94), (-0.68, -0.94), (-0.68, 0.94), (0.68, 0.94),
                (0.68, -0.46), (0.2, -0.94), (0.2, -0.46), (0.68, -0.46),
            ],
            vec![(-0.36, 0.06), (0.36, 0.06)],
            vec![(-0.36, 0.48), (0.36, 0.48)],
        ]),
        "search" => leak(vec![
            arc(-0.16, -0.16, 0.66, 0.66, 0.0, GL_TAU),
            vec![(0.31, 0.31), (0.92, 0.92)],
        ]),
        "memory" => leak(vec![
            arc(0.0, -0.62, 0.78, 0.3, 0.0, GL_TAU),
            vec![(-0.78, -0.62), (-0.78, 0.62)],
            vec![(0.78, -0.62), (0.78, 0.62)],
            arc(0.0, 0.62, 0.78, 0.3, 0.0, PI),
            arc(0.0, 0.0, 0.78, 0.3, 0.0, PI),
        ]),
        "mcp" => leak(vec![
            vec![(-0.3, -0.96), (-0.3, -0.42)],
            vec![(0.3, -0.96), (0.3, -0.42)],
            vec![(-0.64, -0.42), (0.64, -0.42)],
            arc(0.0, -0.42, 0.64, 0.98, 0.0, PI),
            vec![(0.0, 0.56), (0.0, 0.96)],
        ]),
        "phone" => leak(vec![
            box_path(-0.52, -0.96, 0.52, 0.96, 0.18),
            vec![(-0.16, -0.72), (0.16, -0.72)],
            vec![(-0.2, 0.72), (0.2, 0.72)],
        ]),
        "agent" => leak(vec![
            arc(0.0, -0.46, 0.44, 0.44, 0.0, GL_TAU),
            arc(0.0, 0.94, 0.84, 0.92, PI, GL_TAU),
            vec![(-0.84, 0.94), (0.84, 0.94)],
        ]),
        "code" => leak(vec![
            vec![(-0.36, -0.62), (-0.94, 0.0), (-0.36, 0.62)],
            vec![(0.36, -0.62), (0.94, 0.0), (0.36, 0.62)],
            vec![(0.18, -0.8), (-0.18, 0.8)],
        ]),
        "edit" => leak(vec![
            vec![
                (-0.8, 0.8), (-0.62, 0.2), (0.38, -0.8),
                (0.8, -0.38), (-0.2, 0.62), (-0.8, 0.8),
            ],
            vec![(0.16, -0.58), (0.58, -0.16)],
        ]),
        "browser" => leak(vec![
            box_path(-0.94, -0.76, 0.94, 0.76, 0.14),
            vec![(-0.94, -0.34), (0.94, -0.34)],
            vec![(-0.5, 0.06), (0.5, 0.06)],
            vec![(-0.5, 0.38), (0.18, 0.38)],
        ]),
        "screen" => leak(vec![
            box_path(-0.94, -0.76, 0.94, 0.4, 0.1),
            vec![(0.0, 0.4), (0.0, 0.82)],
            vec![(-0.42, 0.82), (0.42, 0.82)],
        ]),
        "pointer" => leak(vec![vec![
            (-0.5, -0.92), (-0.5, 0.6), (-0.12, 0.24), (0.14, 0.88),
            (0.42, 0.76), (0.14, 0.14), (0.62, 0.14), (-0.5, -0.92),
        ]]),
        "image" => leak(vec![
            box_path(-0.94, -0.76, 0.94, 0.76, 0.12),
            vec![(-0.94, 0.52), (-0.3, -0.1), (0.1, 0.3), (0.4, 0.0), (0.94, 0.52)],
            arc(0.42, -0.36, 0.16, 0.16, 0.0, GL_TAU),
        ]),
        "eye" => leak(vec![
            arc(0.0, 0.0, 0.96, 0.54, 0.0, GL_TAU),
            arc(0.0, 0.0, 0.26, 0.26, 0.0, GL_TAU),
        ]),
        "video" => leak(vec![
            box_path(-0.94, -0.76, 0.94, 0.76, 0.14),
            vec![(-0.26, -0.38), (0.42, 0.0), (-0.26, 0.38), (-0.26, -0.38)],
        ]),
        "audio" => leak(
            [(-0.8, 0.26), (-0.48, 0.6), (-0.16, 0.92), (0.16, 0.5), (0.48, 0.76), (0.8, 0.3)]
                .iter()
                .map(|&(x, h)| vec![(x, -h), (x, h)])
                .collect(),
        ),
        "skill" => leak(vec![vec![
            (0.0, -0.6), (-0.4, -0.82), (-0.94, -0.72), (-0.94, 0.7), (-0.4, 0.6), (0.0, 0.82),
            (0.4, 0.6), (0.94, 0.7), (0.94, -0.72), (0.4, -0.82), (0.0, -0.6), (0.0, 0.82),
        ]]),
        "todo" => leak(
            [-0.62, 0.0, 0.62]
                .iter()
                .flat_map(|&y| [
                    vec![(-0.88, y), (-0.7, y + 0.18), (-0.42, y - 0.2)],
                    vec![(-0.16, y), (0.92, y)],
                ])
                .collect(),
        ),
        "clock" => leak(vec![
            arc(0.0, 0.0, 0.94, 0.94, 0.0, GL_TAU),
            vec![(0.0, -0.58), (0.0, 0.0), (0.4, 0.26)],
        ]),
        "calendar" => leak(vec![
            box_path(-0.84, -0.74, 0.84, 0.9, 0.12),
            vec![(-0.84, -0.3), (0.84, -0.3)],
            vec![(-0.42, -0.96), (-0.42, -0.54)],
            vec![(0.42, -0.96), (0.42, -0.54)],
            vec![(-0.42, 0.14), (0.42, 0.14)],
            vec![(-0.42, 0.5), (0.1, 0.5)],
        ]),
        "board" => leak(vec![
            box_path(-0.94, -0.84, -0.38, 0.84, 0.1),
            box_path(-0.28, -0.84, 0.28, 0.3, 0.1),
            box_path(0.38, -0.84, 0.94, 0.56, 0.1),
        ]),
        "message" => leak(vec![
            box_path(-0.94, -0.78, 0.94, 0.44, 0.24),
            vec![(-0.42, 0.44), (-0.52, 0.92), (0.04, 0.44)],
        ]),
        "question" => leak(vec![
            arc(0.0, -0.42, 0.48, 0.48, PI, PI * 2.5),
            vec![(0.0, 0.06), (0.0, 0.34)],
            arc(0.0, 0.72, 0.1, 0.1, 0.0, GL_TAU),
        ]),
        "folder" => leak(vec![vec![
            (-0.94, -0.64), (-0.34, -0.64), (-0.14, -0.38), (0.94, -0.38),
            (0.94, 0.76), (-0.94, 0.76), (-0.94, -0.64),
        ]]),
        "home" => leak(vec![
            vec![(-0.94, -0.04), (0.0, -0.9), (0.94, -0.04)],
            vec![(-0.66, -0.24), (-0.66, 0.86), (0.66, 0.86), (0.66, -0.24)],
            vec![(-0.2, 0.86), (-0.2, 0.28), (0.2, 0.28), (0.2, 0.86)],
        ]),
        "tool" => leak(vec![gear(), arc(0.0, 0.0, 0.3, 0.3, 0.0, GL_TAU)]),
        _ => return None,
    })
}

/// Wrap an angle to [-π, π] via `atan2(sin(a), cos(a))` (`wrap`, 02c:122).
pub fn wrap(a: f64) -> f64 {
    a.sin().atan2(a.cos())
}

/// One swap pair `(place, partner_place, delay)` for a cycle (`crossing`, 02c:185).
pub type SwapPair = (i64, i64, f64);

/// The two opposite pairs crossing on swap cycle `n` (`crossing`, 02c:185).
pub fn crossing(n: i64) -> [SwapPair; 2] {
    const BLOBS: i64 = 6;
    [(n % BLOBS, (n + 3) % BLOBS, 0.0), ((n + 1) % BLOBS, (n + 4) % BLOBS, 0.3)]
}

/// First pair containing `place`, or `None` (`partner`, 02c:186).
pub fn partner<'a>(pairs: &'a [SwapPair], place: i64) -> Option<&'a SwapPair> {
    pairs.iter().find(|p| p.0 == place || p.1 == place)
}

/// `n` points spaced evenly along the symbol's lines (`harkSample`): bucket
/// midpoints of the total perimeter; `None` for an unknown kind (JS throws).
pub fn sample(kind: &str, n: usize) -> Option<Vec<Point>> {
    let paths = symbol(kind)?;
    let mut segments: Vec<(Point, Point, f64, f64)> = Vec::new();
    let mut total = 0.0;
    for path in paths {
        for w in path.windows(2) {
            let length = (w[1].0 - w[0].0).hypot(w[1].1 - w[0].1);
            if length > 0.0 {
                segments.push((w[0], w[1], length, total));
                total += length;
            }
        }
    }
    let mut points = Vec::with_capacity(n);
    let mut k = 0usize;
    for i in 0..n {
        let at = (i as f64 + 0.5) * total / n as f64;
        while k + 1 < segments.len() && segments[k].3 + segments[k].2 < at {
            k += 1;
        }
        let (a, b, length, start) = segments[k];
        let f = (at - start) / length;
        points.push((a.0 + (b.0 - a.0) * f, a.1 + (b.1 - a.1) * f));
    }
    Some(points)
}
