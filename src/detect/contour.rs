//! Pixel-center border tracing and closed-contour simplification.
//!
//! The simplification follows OpenCV 4.11 `approxPolyDP` via `orono-ocr-web/src/contour.mjs`
//! (see NOTICE for attribution).

pub(crate) type Point = [i32; 2];

// Starting with the west neighbor makes the first exterior walk head south.
const DIRECTIONS: [[i32; 2]; 8] = [
    [-1, 0],
    [-1, 1],
    [0, 1],
    [1, 1],
    [1, 0],
    [1, -1],
    [0, -1],
    [-1, -1],
];

/// Traces the exterior border of region `id`, starting at its raster-first pixel `start`.
///
/// Returns an empty vector for inputs that cannot describe a closed contour: a
/// label map whose length is not `width * height`, an out-of-range `start`, or a
/// walk cut short by the anti-hang guard. A partial chain is never reported as a
/// closed contour.
pub(crate) fn contour_for_label(
    labels: &[i32],
    width: usize,
    height: usize,
    id: i32,
    start: usize,
) -> Vec<Point> {
    if width == 0 || width.checked_mul(height) != Some(labels.len()) || start >= labels.len() {
        return Vec::new();
    }
    let mut x = (start % width) as i32;
    let mut y = (start / width) as i32;
    let mut back = 0usize;
    let mut first_next: Option<usize> = None;
    let mut chain: Vec<(i32, i32, usize)> = Vec::new();
    // Guards against non-terminating walks on malformed label maps.
    let max_steps = width
        .saturating_mul(height)
        .saturating_mul(8)
        .saturating_add(16);
    loop {
        if chain.len() > max_steps {
            return Vec::new();
        }
        let mut found = false;
        for step in 0..8 {
            let direction = (back + step) % 8;
            let [dx, dy] = DIRECTIONS[direction];
            let (nx, ny) = (x + dx, y + dy);
            if nx < 0
                || nx >= width as i32
                || ny < 0
                || ny >= height as i32
                || labels[ny as usize * width + nx as usize] != id
            {
                continue;
            }
            let next = ny as usize * width + nx as usize;
            match first_next {
                None => first_next = Some(next),
                Some(first) if y as usize * width + x as usize == start && next == first => {
                    return compress_chain(&chain);
                }
                _ => {}
            }
            chain.push((x, y, direction));
            // The preceding scanned site becomes the backtrack neighbor at the new position.
            let [px, py] = DIRECTIONS[(direction + 7) % 8];
            back = DIRECTIONS
                .iter()
                .position(|&[bx, by]| bx == px - dx && by == py - dy)
                .unwrap_or(0);
            x = nx;
            y = ny;
            found = true;
            break;
        }
        if !found {
            return vec![[x, y]];
        }
    }
}

fn compress_chain(chain: &[(i32, i32, usize)]) -> Vec<Point> {
    let n = chain.len();
    (0..n)
        .filter(|&i| chain[i].2 != chain[(i + n - 1) % n].2)
        .map(|i| [chain[i].0, chain[i].1])
        .collect()
}

/// Douglas-Peucker simplification of a closed contour with `epsilon = 0.002 * arcLength`.
pub(crate) fn approximate_contour(points: &[Point]) -> Vec<Point> {
    let n = points.len();
    if n == 0 {
        return Vec::new();
    }
    let mut perimeter = 0f64;
    for i in 0..n {
        let [x, y] = points[i];
        let [nx, ny] = points[(i + 1) % n];
        let d = f64::from(nx - x).powi(2) + f64::from(ny - y).powi(2);
        perimeter += f64::from(d.sqrt() as f32);
    }
    let epsilon2 = (0.002 * perimeter).powi(2);

    let mut start = 0usize;
    let mut farthest = 0usize;
    let mut distance2 = 0f64;
    for _ in 0..3 {
        start = farthest;
        distance2 = 0.0;
        for step in 1..n {
            let index = (start + step) % n;
            let dx = f64::from(points[index][0] - points[start][0]);
            let dy = f64::from(points[index][1] - points[start][1]);
            let d = dx * dx + dy * dy;
            if d > distance2 {
                farthest = index;
                distance2 = d;
            }
        }
    }
    if distance2 <= epsilon2 {
        return vec![points[start]];
    }

    let mut stack = vec![(farthest, start), (start, farthest)];
    let mut result: Vec<Point> = Vec::new();
    while let Some((begin, end)) = stack.pop() {
        let [x0, y0] = points[begin];
        let dx = f64::from(points[end][0] - x0);
        let dy = f64::from(points[end][1] - y0);
        let mut max = 0f64;
        let mut split = begin;
        let mut i = (begin + 1) % n;
        while i != end {
            let [x, y] = points[i];
            let cross = (f64::from(y - y0) * dx - f64::from(x - x0) * dy).abs();
            if cross > max {
                max = cross;
                split = i;
            }
            i = (i + 1) % n;
        }
        if max * max <= epsilon2 * (dx * dx + dy * dy) {
            result.push(points[begin]);
        } else {
            stack.push((split, end));
            stack.push((begin, split));
        }
    }

    // The final pass removes vertices on nearly straight diagonals.
    let count = result.len();
    let mut write = 0usize;
    let mut pos = 1 % count;
    let mut length = count;
    let [mut ax, mut ay] = result[count - 1];
    let [mut bx, mut by] = result[0];
    let mut i = 0usize;
    while i < count && length > 2 {
        let [cx, cy] = result[pos];
        pos = (pos + 1) % count;
        let dx = f64::from(cx - ax);
        let dy = f64::from(cy - ay);
        let cross = f64::from(bx - ax) * dy - f64::from(by - ay) * dx;
        let dot = f64::from(bx - ax) * f64::from(cx - bx) + f64::from(by - ay) * f64::from(cy - by);
        if cross * cross <= 0.5 * epsilon2 * (dx * dx + dy * dy)
            && dx != 0.0
            && dy != 0.0
            && dot >= 0.0
        {
            result[write] = [cx, cy];
            ax = cx;
            ay = cy;
            [bx, by] = result[pos];
            pos = (pos + 1) % count;
            length -= 1;
            i += 1;
        } else {
            result[write] = [bx, by];
            ax = bx;
            ay = by;
            bx = cx;
            by = cy;
        }
        write = (write + 1) % count;
        i += 1;
    }
    result.truncate(length);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect_labels(w: usize, h: usize, x0: usize, y0: usize, x1: usize, y1: usize) -> Vec<i32> {
        let mut labels = vec![0; w * h];
        for y in y0..=y1 {
            for x in x0..=x1 {
                labels[y * w + x] = 1;
            }
        }
        labels
    }

    #[test]
    fn rectangle_contour_collapses_to_four_corners() {
        let labels = rect_labels(20, 20, 3, 4, 12, 15);
        let start = 4 * 20 + 3;
        let traced = contour_for_label(&labels, 20, 20, 1, start);
        assert!(traced.len() >= 4);
        let approx = approximate_contour(&traced);
        let mut corners = approx.clone();
        corners.sort();
        assert_eq!(corners, vec![[3, 4], [3, 15], [12, 4], [12, 15]]);
    }

    #[test]
    fn single_pixel_returns_one_point_and_never_hangs() {
        let labels = rect_labels(5, 5, 2, 2, 2, 2);
        assert_eq!(contour_for_label(&labels, 5, 5, 1, 12), vec![[2, 2]]);
        assert_eq!(approximate_contour(&[[2, 2]]), vec![[2, 2]]);
        assert!(approximate_contour(&[]).is_empty());
    }

    #[test]
    fn malformed_label_maps_yield_no_contour() {
        let labels = rect_labels(5, 5, 2, 2, 2, 2);
        assert!(contour_for_label(&labels[..24], 5, 5, 1, 12).is_empty());
        assert!(contour_for_label(&labels, 5, 5, 1, 25).is_empty());
        assert!(contour_for_label(&labels, 0, 5, 1, 0).is_empty());
    }

    #[test]
    fn region_touching_image_border_is_traced() {
        let labels = rect_labels(6, 6, 0, 0, 5, 5);
        let traced = contour_for_label(&labels, 6, 6, 1, 0);
        let approx = approximate_contour(&traced);
        assert_eq!(approx.len(), 4);
    }
}
