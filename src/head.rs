//! Head tracking view: a mannequin that follows the wearer. Display only, it never affects sound.
use crate::theme::*;
use eframe::egui::*;
use std::time::Instant;

type V3 = [f32; 3];

/// Rotation as w, x, y, z.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Quat(pub [f32; 4]);

impl Quat {
    pub const NONE: Quat = Quat([1.0, 0.0, 0.0, 0.0]);

    pub fn about(axis: V3, angle: f32) -> Self {
        let (s, c) = (angle / 2.0).sin_cos();
        Quat([c, axis[0] * s, axis[1] * s, axis[2] * s])
    }
    /// None unless it is close to a real rotation.
    pub fn checked(v: [f32; 4]) -> Option<Self> {
        let n = v.iter().map(|x| x * x).sum::<f32>().sqrt();
        (0.9..1.1).contains(&n).then(|| Quat(v.map(|x| x / n)))
    }
    pub fn inverse(self) -> Self {
        let [w, x, y, z] = self.0;
        Quat([w, -x, -y, -z])
    }
    pub fn then(self, b: Quat) -> Self {
        let ([aw, ax, ay, az], [bw, bx, by, bz]) = (self.0, b.0);
        Quat([
            aw * bw - ax * bx - ay * by - az * bz,
            aw * bx + ax * bw + ay * bz - az * by,
            aw * by - ax * bz + ay * bw + az * bx,
            aw * bz + ax * by - ay * bx + az * bw,
        ])
    }
    pub fn turn(self, v: V3) -> V3 {
        let [_, x, y, z] = self.then(Quat([0.0, v[0], v[1], v[2]])).then(self.inverse()).0;
        [x, y, z]
    }
    /// Part of the way towards `to`, by the shorter route.
    fn towards(self, to: Quat, t: f32) -> Self {
        let dot: f32 = self.0.iter().zip(to.0).map(|(a, b)| a * b).sum();
        let sign = if dot < 0.0 { -1.0 } else { 1.0 };
        let v: [f32; 4] = std::array::from_fn(|i| self.0[i] + (to.0[i] * sign - self.0[i]) * t);
        let n = v.iter().map(|x| x * x).sum::<f32>().sqrt();
        if n < 1e-3 { to } else { Quat(v.map(|x| x / n)) }
    }
}

/// How the sensor sits in the headset: turns sensor axes into head axes (x right, y forward, z up).
/// A turn of 63 degrees about the vertical axis, fitted to recorded head movements.
const MOUNT: Quat = Quat([0.853096, 0.0, 0.0, 0.521754]);

/// Head rotation since `center`, in head axes.
fn relative(center: Quat, now: Quat) -> Quat {
    MOUNT.then(center.inverse().then(now)).then(MOUNT.inverse())
}

/// Degrees: turn right, look up, tilt right.
pub fn angles(q: Quat) -> [f32; 3] {
    let (f, r, u) = (q.turn([0.0, 1.0, 0.0]), q.turn([1.0, 0.0, 0.0]), q.turn([0.0, 0.0, 1.0]));
    [f[0].atan2(f[1]), f[2].clamp(-1.0, 1.0).asin(), (-r[2]).atan2(u[2])].map(f32::to_degrees)
}

#[derive(Clone, Copy, PartialEq)]
enum Part {
    Head,
    Cup(f32),
    Band,
}

struct Vertex {
    at: V3,
    normal: V3,
    color: Color32,
}

pub struct HeadView {
    vertices: Vec<Vertex>,
    triangles: Vec<(Part, [usize; 3])>,
    center: Option<Quat>,
    shown: Quat,
    last: Instant,
    pub behind: bool,
}

impl Default for HeadView {
    fn default() -> Self {
        let mut v = HeadView {
            vertices: vec![],
            triangles: vec![],
            center: None,
            shown: Quat::NONE,
            last: Instant::now(),
            behind: false,
        };
        v.build();
        v
    }
}

impl HeadView {
    /// The next pose becomes straight ahead.
    pub fn recenter(&mut self) {
        self.center = None;
    }

    /// Smoothed head rotation for this frame.
    pub fn follow(&mut self, pose: Option<Quat>) -> Quat {
        let dt = self.last.elapsed().as_secs_f32().min(0.1);
        self.last = Instant::now();
        let goal = match pose {
            Some(p) => relative(*self.center.get_or_insert(p), p),
            None => Quat::NONE,
        };
        self.shown = self.shown.towards(goal, 1.0 - (-dt / 0.045).exp());
        self.shown
    }

    /// Add a grid surface. `shape` gives a point and a direction that faces outwards there.
    fn surface(&mut self, part: Part, n: usize, m: usize, color: Color32, shape: impl Fn(f32, f32) -> (V3, V3)) {
        let base = self.vertices.len();
        let e = 0.004;
        for i in 0..=n {
            for j in 0..=m {
                let (u, v) = (i as f32 / n as f32, j as f32 / m as f32);
                let (at, out) = shape(u, v);
                let d = |a: V3, b: V3| sub(a, b);
                let du = d(shape(u + e, v).0, shape(u - e, v).0);
                let dv = d(shape(u, v + e).0, shape(u, v - e).0);
                let c = cross(du, dv);
                let c = if len(c) < 1e-8 { out } else { c };
                let c = if dot(c, out) < 0.0 { c.map(|x| -x) } else { c };
                let l = len(c).max(1e-9);
                self.vertices.push(Vertex { at, normal: c.map(|x| x / l), color });
                if i < n && j < m {
                    let a = base + i * (m + 1) + j;
                    self.triangles.extend([(part, [a, a + 1, a + m + 1]), (part, [a + 1, a + m + 2, a + m + 1])]);
                }
            }
        }
    }

    fn build(&mut self) {
        use std::f32::consts::{PI, TAU};
        let skin = Color32::from_rgb(0xB9, 0xB3, 0xAB);
        let shell = Color32::from_rgb(0x4A, 0x4D, 0x54);
        let pad = Color32::from_rgb(0x2C, 0x2E, 0x33);
        let bump = |x: f32, z: f32, cx: f32, cz: f32, w: f32, h: f32| (-((x - cx) / w).powi(2) - ((z - cz) / h).powi(2)).exp();
        self.surface(Part::Head, 44, 56, skin, move |u, v| {
            let (polar, around) = (u * PI, v * TAU);
            let (ring, up) = (polar.sin(), polar.cos());
            let dir = [ring * around.cos(), ring * around.sin(), up];
            // Narrow towards the chin, which also comes forward.
            let low = (-up).max(0.0);
            let taper = 1.0 - 0.3 * low.powf(1.8);
            let mut p = [dir[0] * 0.74 * taper, dir[1] * 0.9 * taper + 0.13 * low, up * 1.12];
            if dir[1] > 0.0 {
                let (x, z) = (p[0], p[2]);
                let nose = 0.25 * bump(x, z, 0.0, -0.22, 0.11, 0.13) + 0.12 * bump(x, z, 0.0, -0.04, 0.075, 0.2);
                let eyes = bump(x, z, 0.27, 0.06, 0.15, 0.1) + bump(x, z, -0.27, 0.06, 0.15, 0.1);
                let brow = 0.05 * bump(x, z, 0.0, 0.23, 0.45, 0.08);
                let lips = 0.06 * bump(x, z, 0.0, -0.53, 0.17, 0.07);
                let chin = 0.06 * bump(x, z, 0.0, -0.86, 0.2, 0.14);
                p[1] += (nose + brow + lips + chin - 0.1 * eyes) * dir[1].min(0.4) / 0.4;
            }
            (p, dir)
        });
        for side in [-1.0f32, 1.0] {
            // Profile of a cup from the ear outwards: distance from the head, radius.
            let mut ring = |color, a: [f32; 2], b: [f32; 2], out: f32| {
                self.surface(Part::Cup(side), 2, 40, color, move |u, v| {
                    let (s, c) = (v * TAU).sin_cos();
                    let (x, r) = (a[0] + (b[0] - a[0]) * u, a[1] + (b[1] - a[1]) * u);
                    ([side * x, c * r * 0.94 - 0.04, s * r * 1.08 - 0.06], [side * out, c * (1.0 - out), s * (1.0 - out)])
                });
            };
            ring(pad, [0.66, 0.46], [0.8, 0.46], 0.0);
            ring(shell, [0.8, 0.49], [0.95, 0.47], 0.0);
            ring(shell, [0.95, 0.47], [1.02, 0.39], 0.5);
            ring(ACCENT, [1.02, 0.39], [1.03, 0.35], 0.9);
            ring(shell, [1.03, 0.35], [1.05, 0.0], 1.0);
        }
        self.surface(Part::Band, 48, 16, shell, |u, v| {
            let (s, c) = (PI * (0.02 + 0.96 * u)).sin_cos();
            let (a, b) = (v * TAU).sin_cos();
            // A flattened tube bent over the head.
            let (thick, wide) = (0.045, 0.1 + 0.07 * s);
            let out = [c, 0.0, s];
            let center = [c * 0.97, -0.04, s * 1.28 + 0.02];
            ([center[0] + out[0] * b * thick, center[1] + a * wide, center[2] + out[2] * b * thick], [out[0] * b, a, out[2] * b])
        });
    }

    pub fn paint(&self, p: &Painter, rect: Rect, q: Quat, live: f32) {
        let scale = (rect.height() / 3.9).min(rect.width() / 3.2);
        let middle = rect.center() + vec2(0.0, -scale * 0.24);
        let facing = if self.behind { -1.0 } else { 1.0 };
        // Camera slightly above eye level. Seen from the front it is a mirror, so left stays left.
        let (ts, tc) = 0.16f32.sin_cos();
        let view = |v: V3| -> V3 {
            let near = v[1] * facing;
            [v[0], v[2] * tc - near * ts, near * tc + v[2] * ts]
        };
        let place = |v: V3| -> Pos2 {
            let k = scale * 7.0 / (7.0 - v[2]);
            middle + vec2(v[0] * k, -v[1] * k)
        };

        // Floor dial. The marker shows which way the head points.
        let floor = |angle: f32, r: f32| place(view([angle.sin() * r, angle.cos() * r, -1.42]));
        let circle = |r: f32| (0..=72).map(|i| floor(i as f32 * std::f32::consts::TAU / 72.0, r)).collect::<Vec<_>>();
        p.add(Shape::line(circle(1.25), Stroke::new(1.5, LINE)));
        for i in 0..24 {
            let a = (i as f32 * 15.0).to_radians();
            let major = i % 6 == 0;
            let color = if major { FAINT } else { LINE };
            p.line_segment([floor(a, if major { 1.1 } else { 1.17 }), floor(a, 1.25)], Stroke::new(1.5, color));
        }
        let turn = angles(q)[0].to_radians();
        let sweep: Vec<Pos2> = (0..=24).map(|i| floor(turn * i as f32 / 24.0, 1.25)).collect();
        p.add(Shape::line(sweep, Stroke::new(3.0, ACCENT.gamma_multiply(live))));
        p.circle_filled(floor(turn, 1.25), 5.0, ACCENT.gamma_multiply(live));

        let light = unit([-0.45, 0.65, 0.75]);
        let back = unit([0.8, 0.35, -0.5]);
        let seen: Vec<(Pos2, V3, V3, Color32)> = self
            .vertices
            .iter()
            .map(|v| {
                let (at, n) = (view(q.turn(v.at)), view(q.turn(v.normal)));
                let shade = 0.26 + 0.74 * dot(n, light).max(0.0) + 0.22 * dot(n, back).max(0.0);
                let c = [v.color.r(), v.color.g(), v.color.b()].map(|c| (c as f32 * shade).min(255.0) as u8);
                let color = mix(RAISED, Color32::from_rgb(c[0], c[1], c[2]), 0.35 + 0.65 * live);
                (place(at), at, n, color)
            })
            .collect();
        let eye = [0.0, 0.0, 7.0];
        // Parts are drawn whole, back to front, so they meet in clean lines.
        let layer = |part: Part, depth: f32| match part {
            Part::Cup(side) if view(q.turn([side, 0.0, 0.0]))[2] < -0.1 => 0,
            Part::Band if depth < 0.0 => 1,
            Part::Head => 2,
            Part::Band => 3,
            Part::Cup(_) => 4,
        };
        let mut order: Vec<(i32, f32, &[usize; 3])> = self
            .triangles
            .iter()
            .filter(|(_, t)| t.iter().any(|&i| dot(seen[i].2, sub(eye, seen[i].1)) > 0.0))
            .map(|(part, t)| {
                let depth = t.iter().map(|&i| seen[i].1[2]).sum();
                (layer(*part, depth), depth, t)
            })
            .collect();
        order.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)));
        let mut mesh = Mesh::default();
        for (at, _, _, color) in &seen {
            mesh.colored_vertex(*at, *color);
        }
        for (_, _, t) in order {
            mesh.add_triangle(t[0] as u32, t[1] as u32, t[2] as u32);
        }
        p.add(mesh);
    }
}

fn sub(a: V3, b: V3) -> V3 {
    std::array::from_fn(|i| a[i] - b[i])
}
fn dot(a: V3, b: V3) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}
fn len(a: V3) -> f32 {
    dot(a, a).sqrt()
}
fn unit(a: V3) -> V3 {
    let l = len(a);
    a.map(|x| x / l)
}
fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn near(a: [f32; 3], b: [f32; 3]) {
        assert!(a.iter().zip(b).all(|(x, y)| (x - y).abs() < 0.01), "{a:?} is not {b:?}");
    }

    #[test]
    fn angles_have_the_right_signs() {
        let d = f32::to_radians;
        near(angles(Quat::NONE), [0.0, 0.0, 0.0]);
        near(angles(Quat::about([0.0, 0.0, 1.0], d(-30.0))), [30.0, 0.0, 0.0]);
        near(angles(Quat::about([1.0, 0.0, 0.0], d(20.0))), [0.0, 20.0, 0.0]);
        near(angles(Quat::about([0.0, 1.0, 0.0], d(15.0))), [0.0, 0.0, 15.0]);
    }

    #[test]
    fn movement_is_measured_from_the_center() {
        let start = Quat::about([0.0, 0.0, 1.0], 2.0).then(Quat::about([1.0, 0.0, 0.0], 0.4));
        let moved = start.then(Quat::about([0.0, 0.0, 1.0], -0.5));
        near(angles(relative(start, moved)), [0.5f32.to_degrees(), 0.0, 0.0]);
        near(angles(relative(start, start)), [0.0, 0.0, 0.0]);
        // The same rotation with the opposite sign must not cause a jump.
        let flipped = Quat(start.0.map(|x| -x));
        near(angles(start.towards(flipped, 0.5)), angles(start));
    }

    /// Samples recorded from a headset while the wearer turned right, looked up and tilted right.
    #[test]
    fn recorded_movements_go_the_right_way() {
        let angle = |a: [f32; 4], b: [f32; 4]| angles(relative(Quat(a), Quat(b)));
        let right = angle([0.9967, -0.0497, -0.0446, 0.0463], [-0.9541, 0.0478, 0.0224, 0.2947]);
        assert!(right[0] > 25.0 && right[1].abs() < 6.0 && right[2].abs() < 6.0, "{right:?}");
        let up = angle([0.9977, -0.0424, -0.0493, -0.0204], [0.9615, 0.0642, -0.2664, 0.0184]);
        assert!(up[1] > 20.0 && up[0].abs() < 6.0 && up[2].abs() < 6.0, "{up:?}");
        let tilt = angle([0.9986, -0.0213, -0.0247, 0.0411], [0.9039, 0.3777, 0.2007, 0.0042]);
        assert!(tilt[2] > 40.0 && tilt[0].abs() < 8.0 && tilt[1].abs() < 8.0, "{tilt:?}");
    }

    #[test]
    fn nonsense_is_rejected() {
        assert!(Quat::checked([0.0; 4]).is_none());
        assert!(Quat::checked([f32::NAN, 0.0, 0.0, 1.0]).is_none());
        assert!(Quat::checked([5.0, 0.0, 0.0, 0.0]).is_none());
        assert_eq!(Quat::checked([1.02, 0.0, 0.0, 0.0]), Some(Quat::NONE));
    }
}
