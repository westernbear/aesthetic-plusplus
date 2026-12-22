//! Bounding volume hierarchies, over a shape's triangles or a frame's instances, built by
//! binned SAH.

/// The low and high corner of a box.
pub type Bounds = ([f32; 3], [f32; 3]);

/// A node: bounds, and either two children at `first` and `first + 1` (`count` 0) or the
/// items `first..first + count` of the reordered list.
/// Laid out as the shader reads it.
#[repr(C)]
#[derive(Debug, Default, Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Node {
    pub lo: [f32; 3],
    pub first: u32,
    pub hi: [f32; 3],
    pub count: u32,
}

const BINS: usize = 16;

fn grow(b: &mut Bounds, p: [f32; 3]) {
    b.0 = [0, 1, 2].map(|k| b.0[k].min(p[k]));
    b.1 = [0, 1, 2].map(|k| b.1[k].max(p[k]));
}

fn empty() -> Bounds {
    ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3])
}

fn area(b: &Bounds) -> f32 {
    let d = [0, 1, 2].map(|k| (b.1[k] - b.0[k]).max(0.0));
    d[0] * d[1] + d[1] * d[2] + d[2] * d[0]
}

/// The smallest box around `points`.
pub fn bounds(points: impl Iterator<Item = [f32; 3]>) -> Bounds {
    points.fold(empty(), |mut b, p| {
        grow(&mut b, p);
        b
    })
}

/// The nodes over items with these `boxes`, root first, and the item order the leaves index.
/// A leaf has at most `leaf` items.
pub fn build(boxes: &[Bounds], leaf: usize) -> (Vec<Node>, Vec<u32>) {
    let centers: Vec<[f32; 3]> = boxes.iter().map(|b| [0, 1, 2].map(|k| (b.0[k] + b.1[k]) / 2.0)).collect();
    let mut order: Vec<u32> = (0..boxes.len() as u32).collect();
    let mut nodes = vec![Node { lo: [0.0; 3], first: 0, hi: [0.0; 3], count: boxes.len() as u32 }];
    let mut todo = vec![0usize];
    while let Some(n) = todo.pop() {
        let (first, count) = (nodes[n].first as usize, nodes[n].count as usize);
        let mut b = empty();
        let mut c = empty();
        for &t in &order[first..first + count] {
            let (lo, hi) = boxes[t as usize];
            grow(&mut b, lo);
            grow(&mut b, hi);
            grow(&mut c, centers[t as usize]);
        }
        (nodes[n].lo, nodes[n].hi) = b;
        if count <= leaf {
            continue;
        }
        // The cheapest of BINS - 1 planes on each axis, by surface area times count.
        let mut best = (f32::INFINITY, 0, 0.0);
        for (axis, (lo, hi)) in c.0.into_iter().zip(c.1).enumerate() {
            if hi - lo < 1e-12 {
                continue;
            }
            let k = BINS as f32 / (hi - lo);
            let bin = |t: u32| (((centers[t as usize][axis] - lo) * k) as usize).min(BINS - 1);
            let mut bins = [(empty(), 0usize); BINS];
            for &t in &order[first..first + count] {
                let e = &mut bins[bin(t)];
                grow(&mut e.0, boxes[t as usize].0);
                grow(&mut e.0, boxes[t as usize].1);
                e.1 += 1;
            }
            for split in 1..BINS {
                let (mut l, mut r) = (empty(), empty());
                let (mut nl, mut nr) = (0, 0);
                for (i, (bb, n)) in bins.iter().enumerate() {
                    if *n == 0 {
                        continue;
                    }
                    let side = if i < split { (&mut l, &mut nl) } else { (&mut r, &mut nr) };
                    grow(side.0, bb.0);
                    grow(side.0, bb.1);
                    *side.1 += n;
                }
                let cost = area(&l) * nl as f32 + area(&r) * nr as f32;
                if nl > 0 && nr > 0 && cost < best.0 {
                    best = (cost, axis, lo + split as f32 / k);
                }
            }
        }
        let (axis, plane) = (best.1, best.2);
        let slice = &mut order[first..first + count];
        let mut i = 0;
        for j in 0..slice.len() {
            if centers[slice[j] as usize][axis] < plane {
                slice.swap(i, j);
                i += 1;
            }
        }
        // Items with one center: no plane parts them, so halve them as they come.
        if i == 0 || i == count {
            i = count / 2;
        }
        let left = nodes.len();
        nodes.push(Node { lo: [0.0; 3], first: first as u32, hi: [0.0; 3], count: i as u32 });
        nodes.push(Node { lo: [0.0; 3], first: (first + i) as u32, hi: [0.0; 3], count: (count - i) as u32 });
        nodes[n].first = left as u32;
        nodes[n].count = 0;
        todo.extend([left, left + 1]);
    }
    (nodes, order)
}

#[cfg(test)]
mod tests {
    #[test]
    fn every_triangle_sits_in_one_leaf_inside_its_bounds() {
        // A grid of 400 small triangles.
        let mut positions = vec![];
        let mut triangles = vec![];
        for i in 0..400u32 {
            let (x, z) = ((i % 20) as f32, (i / 20) as f32);
            positions.extend([[x, 0.0, z], [x + 0.5, 0.0, z], [x, 0.5, z + 0.5]]);
            triangles.push([3 * i, 3 * i + 1, 3 * i + 2]);
        }
        let boxes: Vec<_> =
            triangles.iter().map(|t| super::bounds(t.iter().map(|i: &u32| positions[*i as usize]))).collect();
        let (nodes, order) = super::build(&boxes, 4);
        let mut seen = vec![0; triangles.len()];
        for n in nodes.iter().filter(|n| n.count > 0) {
            assert!(n.count <= 4);
            for &t in &order[n.first as usize..(n.first + n.count) as usize] {
                seen[t as usize] += 1;
                for p in triangles[t as usize].map(|i| positions[i as usize]) {
                    assert!((0..3).all(|k| n.lo[k] <= p[k] && p[k] <= n.hi[k]));
                }
            }
        }
        assert!(seen.iter().all(|s| *s == 1));
        assert!(nodes.len() < 400);
    }

    #[test]
    fn items_no_plane_parts_still_end_in_leaves_of_the_size_asked_for() {
        let (nodes, order) = super::build(&[([0.0; 3], [1.0; 3]); 9], 1);
        assert!(nodes.iter().all(|n| n.count <= 1));
        assert_eq!(order.len(), 9);
    }
}
