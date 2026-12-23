//! The areas of a picture: its pixels joined where those side by side are
//! alike in colour. An area a square of the reach fits in is wide (the
//! ground, the inside of a box, a filled bar); the rest are the strokes of
//! lines and letters and the fringes drawing leaves between colours.

/// How far apart, in each of its channels, two pixels side by side may be
/// and still be of one area.
const ALIKE: i32 = 8;
/// How far from the ground's colour an area touching the picture's edge may
/// be and still be the ground.
const GROUND_ALIKE: i32 = 12;

/// How grainy a picture of opaque BGRA `pixels` is: the difference between
/// two pixels side by side that half of its pairs reach. A drawing is flat
/// between its lines, whatever it was saved as, and gives 0; grain over
/// all of it gives its own measure.
pub(crate) fn grain(width: usize, height: usize, pixels: &[u8]) -> i32 {
    let at = |i: usize| [pixels[4 * i + 2], pixels[4 * i + 1], pixels[4 * i]];
    let mut counts = [0usize; 256];
    let mut pairs = 0usize;
    for y in (0..height).step_by(2) {
        for x in 1..width {
            let i = y * width + x;
            counts[apart(at(i), at(i - 1)) as usize] += 1;
            pairs += 1;
        }
    }
    let mut below = 0;
    for (difference, count) in counts.iter().enumerate() {
        below += count;
        if 2 * below >= pairs {
            return difference as i32;
        }
    }
    0
}

/// The picture without its grain: each pixel takes, of each channel, the
/// middle value of the five by five about it, twice over, which leaves the
/// edge between two colours where it is. A pixel far from that value is a
/// stroke of a line or a letter, thinner than the square, and stays as it
/// is.
pub(crate) fn calmed(width: usize, height: usize, pixels: &[u8], grain: i32) -> Vec<u8> {
    let keep = (6 * grain).max(40);
    let mut out = pixels.to_vec();
    for _ in 0..2 {
        let from = out.clone();
        let mut middles = vec![[0u8; 3]; width];
        for y in 0..height {
            for c in 0..3 {
                middles_along(&from, [width, height], y, c, &mut middles);
            }
            for (x, middle) in middles.iter().enumerate() {
                let i = 4 * (y * width + x);
                let stroke =
                    (0..3).any(|c| (i32::from(pixels[i + c]) - i32::from(middle[c])).abs() > keep);
                if !stroke {
                    out[i..i + 3].copy_from_slice(middle);
                }
            }
        }
    }
    out
}

/// The middle value of channel `c` in the five by five about each pixel of
/// the row `y` of a picture, the pixels at its edges standing for those
/// beyond. How often each value stands in the square is kept from one pixel
/// to the next, of which it loses a column and gains one: sorting the square
/// at every pixel took seconds for a scanned page.
fn middles_along(
    pixels: &[u8],
    [width, height]: [usize; 2],
    y: usize,
    c: usize,
    middles: &mut [[u8; 3]],
) {
    const HALF: usize = 12;
    let rows: [usize; 5] =
        std::array::from_fn(|n| 4 * width * (y + n).saturating_sub(2).min(height - 1) + c);
    // The column `n` columns after the one two before the first.
    let column = |n: usize| {
        let x = 4 * n.saturating_sub(2).min(width - 1);
        rows.map(|row| usize::from(pixels[row + x]))
    };
    let mut held = [0usize; 256];
    for value in (0..5).flat_map(column) {
        held[value] += 1;
    }
    // The middle value, and how many of the square are less.
    let (mut middle, mut less) = (0, 0);
    for (x, found) in middles.iter_mut().enumerate() {
        if x > 0 {
            for value in column(x - 1) {
                held[value] -= 1;
                less -= usize::from(value < middle);
            }
            for value in column(x + 4) {
                held[value] += 1;
                less += usize::from(value < middle);
            }
        }
        while less > HALF {
            middle -= 1;
            less -= held[middle];
        }
        while less + held[middle] <= HALF {
            less += held[middle];
            middle += 1;
        }
        found[c] = middle as u8;
    }
}

/// The largest difference between the channels of two colours.
pub(crate) fn apart(a: [u8; 3], b: [u8; 3]) -> i32 {
    (0..3)
        .map(|i| (i32::from(a[i]) - i32::from(b[i])).abs())
        .max()
        .unwrap_or(0)
}

/// How far a colour is from grey: the spread of its channels.
pub(crate) fn chroma(c: [u8; 3]) -> i32 {
    i32::from(*c.iter().max().unwrap_or(&0)) - i32::from(*c.iter().min().unwrap_or(&0))
}

/// A colour as an extraction writes it: `RRGGBB`.
pub(crate) fn hex(c: [u8; 3]) -> String {
    format!("{:02X}{:02X}{:02X}", c[0], c[1], c[2])
}

/// An area: how many pixels it has, the box they lie in (`[x0, y0, x1, y1]`,
/// the last ones included), its colour (red, green, blue: the mean of its
/// pixels away from its edges, where it has such), how many of its pixels
/// are at the picture's edge and how many have it a reach away to all
/// eight sides.
#[derive(Clone, Debug)]
pub(crate) struct Region {
    pub area: usize,
    pub bounds: [usize; 4],
    pub colour: [u8; 3],
    pub edge: usize,
    pub core: usize,
}

/// The areas of a picture of `width` by `height` pixels, the area each
/// pixel is of, which is the ground and the reach areas are measured with.
pub(crate) struct Regions<'a> {
    pub width: usize,
    pub height: usize,
    pub pixels: &'a [u8],
    pub label: Vec<u32>,
    pub list: Vec<Region>,
    pub ground: usize,
    pub reach: usize,
}

impl<'a> Regions<'a> {
    /// The areas of opaque BGRA `pixels`, measured with `reach`. Pixels
    /// side by side are joined step by step, and across a soft edge the
    /// steps from one colour to another may each be small: a wide area
    /// that so runs into flat areas of other colours is parted from them
    /// ([`Self::leaks`]).
    pub fn of(width: usize, height: usize, pixels: &'a [u8], reach: usize) -> Self {
        let joined = Self::parted(width, height, pixels, reach, None);
        let Some(off) = joined.leaks() else {
            return joined;
        };
        // Only what is wide by itself is parted: the specks and the soft
        // edges of another colour stay of the area they lie in.
        let parts = Self::parted(width, height, pixels, reach, Some(&off));
        let wide: Vec<bool> = off
            .iter()
            .zip(&parts.label)
            .map(|(off, part)| *off && parts.wide(*part as usize))
            .collect();
        if !wide.contains(&true) {
            joined
        } else if wide == off {
            parts
        } else {
            Self::parted(width, height, pixels, reach, Some(&wide))
        }
    }

    /// The pixels of wide areas that are of another colour than their
    /// area, where an area holds flat areas of other colours: none where
    /// no area does. The colour of an area is the one most of it has. A
    /// flat area run into shows as many pixels all as far from that
    /// colour; a colour that changes evenly across an area, as a shaded
    /// fill does, shows pixels at every distance and parts nothing.
    fn leaks(&self) -> Option<Vec<bool>> {
        let wide: Vec<usize> = (0..self.list.len()).filter(|r| self.wide(*r)).collect();
        if wide.is_empty() {
            return None;
        }
        let mut slot = vec![usize::MAX; self.list.len()];
        for (n, r) in wide.iter().enumerate() {
            slot[*r] = n;
        }
        let key = |c: [u8; 3]| {
            (usize::from(c[0] >> 4) << 8) | (usize::from(c[1] >> 4) << 4) | usize::from(c[2] >> 4)
        };
        // The shade most of each wide area has, and the mean colour of
        // its pixels about that shade.
        let mut shades = vec![0u32; 4096 * wide.len()];
        for (i, label) in self.label.iter().enumerate() {
            let n = slot[*label as usize];
            if n != usize::MAX {
                shades[4096 * n + key(self.colour(i))] += 1;
            }
        }
        let most: Vec<[u8; 3]> = (0..wide.len())
            .map(|n| {
                let shade = (0..4096)
                    .max_by_key(|shade| shades[4096 * n + shade])
                    .unwrap_or(0);
                [
                    ((shade >> 8) << 4 | 8) as u8,
                    (((shade >> 4) & 15) << 4 | 8) as u8,
                    ((shade & 15) << 4 | 8) as u8,
                ]
            })
            .collect();
        let mut sums = vec![([0u64; 3], 0u64); wide.len()];
        for (i, label) in self.label.iter().enumerate() {
            let n = slot[*label as usize];
            if n != usize::MAX {
                let colour = self.colour(i);
                if apart(colour, most[n]) <= ALIKE {
                    for (sum, value) in sums[n].0.iter_mut().zip(colour) {
                        *sum += u64::from(value);
                    }
                    sums[n].1 += 1;
                }
            }
        }
        let own: Vec<[u8; 3]> = sums
            .iter()
            .zip(&most)
            .map(|((sum, count), most)| match count {
                0 => *most,
                count => [0, 1, 2].map(|c| ((sum[c] + count / 2) / count) as u8),
            })
            .collect();
        // How many pixels of each area are how far from its colour.
        let mut away = vec![0u32; 256 * wide.len()];
        for (i, label) in self.label.iter().enumerate() {
            let n = slot[*label as usize];
            if n != usize::MAX {
                away[256 * n + apart(self.colour(i), own[n]) as usize] += 1;
            }
        }
        const FLAT: usize = 8;
        let least = (4 * self.reach * self.reach) as u32;
        let leaky: Vec<bool> = (0..wide.len())
            .map(|n| {
                let mut far = away[256 * n..256 * (n + 1)].to_vec();
                far[..=GROUND_ALIKE as usize].fill(0);
                let off: u32 = far.iter().sum();
                // The three stretches of distances that hold most.
                let mut flat = 0;
                for _ in 0..3 {
                    let (from, held) = (0..=256 - FLAT)
                        .map(|from| (from, far[from..from + FLAT].iter().sum::<u32>()))
                        .max_by_key(|(_, held)| *held)
                        .unwrap_or((0, 0));
                    flat += held;
                    far[from..from + FLAT].fill(0);
                }
                off >= least && 10 * flat >= 6 * off
            })
            .collect();
        if !leaky.contains(&true) {
            return None;
        }
        Some(
            self.label
                .iter()
                .enumerate()
                .map(|(i, label)| {
                    let n = slot[*label as usize];
                    n != usize::MAX && leaky[n] && apart(self.colour(i), own[n]) > GROUND_ALIKE
                })
                .collect(),
        )
    }

    /// The areas of [`Self::of`]: no two pixels are joined of which one
    /// is `off` its area and the other is not.
    fn parted(
        width: usize,
        height: usize,
        pixels: &'a [u8],
        reach: usize,
        off: Option<&[bool]>,
    ) -> Self {
        let count = width * height;
        let same = |i: usize, j: usize| off.is_none_or(|off| off[i] == off[j]);
        let at = |i: usize| [pixels[4 * i + 2], pixels[4 * i + 1], pixels[4 * i]];
        let mut parent: Vec<u32> = vec![];
        let mut label = vec![0u32; count];
        fn root(parent: &mut [u32], mut i: u32) -> u32 {
            while parent[i as usize] != i {
                parent[i as usize] = parent[parent[i as usize] as usize];
                i = parent[i as usize];
            }
            i
        }
        for y in 0..height {
            for x in 0..width {
                let i = y * width + x;
                let colour = at(i);
                let left = (x > 0 && apart(colour, at(i - 1)) <= ALIKE && same(i, i - 1))
                    .then(|| label[i - 1]);
                let up = (y > 0 && apart(colour, at(i - width)) <= ALIKE && same(i, i - width))
                    .then(|| label[i - width]);
                label[i] = match (left, up) {
                    (None, None) => {
                        parent.push(parent.len() as u32);
                        parent.len() as u32 - 1
                    }
                    (Some(a), None) | (None, Some(a)) => a,
                    (Some(a), Some(b)) => {
                        let (a, b) = (root(&mut parent, a), root(&mut parent, b));
                        let (low, high) = (a.min(b), a.max(b));
                        parent[high as usize] = low;
                        low
                    }
                };
            }
        }
        // The roots numbered from 0 in the order they are met.
        let mut number = vec![u32::MAX; parent.len()];
        let mut list: Vec<Region> = vec![];
        let mut sums: Vec<[u64; 3]> = vec![];
        for y in 0..height {
            for x in 0..width {
                let i = y * width + x;
                let root = root(&mut parent, label[i]) as usize;
                if number[root] == u32::MAX {
                    number[root] = list.len() as u32;
                    list.push(Region {
                        area: 0,
                        bounds: [x, y, x, y],
                        colour: [0; 3],
                        edge: 0,
                        core: 0,
                    });
                    sums.push([0; 3]);
                }
                let n = number[root];
                label[i] = n;
                let region = &mut list[n as usize];
                region.area += 1;
                region.bounds[0] = region.bounds[0].min(x);
                region.bounds[2] = region.bounds[2].max(x);
                region.bounds[3] = y;
                region.edge += usize::from(x == 0 || y == 0 || x + 1 == width || y + 1 == height);
                let colour = at(i);
                for c in 0..3 {
                    sums[n as usize][c] += u64::from(colour[c]);
                }
            }
        }
        let mean = |sum: &[u64; 3], count: usize| {
            let count = count.max(1) as u64;
            [0, 1, 2].map(|c| ((sum[c] + count / 2) / count) as u8)
        };
        for (region, sum) in list.iter_mut().zip(&sums) {
            region.colour = mean(sum, region.area);
        }
        let mut cores = vec![[0u64; 3]; list.len()];
        let k = reach.max(1);
        if width > 2 * k && height > 2 * k {
            for y in k..height - k {
                for x in k..width - k {
                    let i = y * width + x;
                    let l = label[i];
                    let (up, down) = (i - k * width, i + k * width);
                    if label[i - k] == l
                        && label[i + k] == l
                        && label[up] == l
                        && label[down] == l
                        && label[up - k] == l
                        && label[up + k] == l
                        && label[down - k] == l
                        && label[down + k] == l
                    {
                        list[l as usize].core += 1;
                        let colour = at(i);
                        for c in 0..3 {
                            cores[l as usize][c] += u64::from(colour[c]);
                        }
                    }
                }
            }
        }
        for (region, sum) in list.iter_mut().zip(&cores) {
            if region.core > 0 {
                region.colour = mean(sum, region.core);
            }
        }
        let mut regions = Self {
            width,
            height,
            pixels,
            label,
            list,
            ground: 0,
            reach: k,
        };
        // The ground is the wide area most of the picture's edge is of; the
        // largest where a frame runs along the edge.
        let around = 2 * (width + height);
        regions.ground = (0..regions.list.len())
            .max_by_key(|r| {
                let region = &regions.list[*r];
                (
                    regions.wide(*r),
                    if 4 * region.edge >= around {
                        region.edge
                    } else {
                        0
                    },
                    region.area,
                )
            })
            .unwrap_or(0);
        regions
    }

    /// The colour of the pixel at `i` (red, green, blue).
    pub fn colour(&self, i: usize) -> [u8; 3] {
        [
            self.pixels[4 * i + 2],
            self.pixels[4 * i + 1],
            self.pixels[4 * i],
        ]
    }

    /// Whether the area `r` is wide: no stroke.
    pub fn wide(&self, r: usize) -> bool {
        self.list[r].core >= self.reach.max(4)
    }

    /// Whether the area `r` is the ground, or of its colour at the
    /// picture's edge (the ground a line across the picture parts).
    pub fn grounded(&self, r: usize) -> bool {
        r == self.ground
            || (self.wide(r)
                && self.list[r].edge > 0
                && apart(self.list[r].colour, self.list[self.ground].colour) <= GROUND_ALIKE)
    }

    /// The colour of the ground.
    pub fn ground_colour(&self) -> [u8; 3] {
        self.list[self.ground].colour
    }
}

/// Strokes that touch, whatever their colours: the box they lie in
/// (`[x0, y0, x1, y1]`, the last ones included), how many they are and
/// their mean colour.
#[derive(Clone, Debug)]
pub(crate) struct Lot {
    pub bounds: [usize; 4],
    pub area: usize,
    pub colour: [u8; 3],
}

/// The strokes of a picture: its pixels far from the ground's colour, in
/// lots of those that touch, a letter or a line each. `of` gives the lot
/// of each pixel, numbered from 1; 0 for a pixel that is no stroke.
pub(crate) struct Lots {
    pub of: Vec<u32>,
    pub list: Vec<Lot>,
}

impl Lots {
    /// The strokes of a picture with the areas `regions`: its pixels
    /// `inked` or further from the ground's colour.
    pub fn of(regions: &Regions<'_>, inked: i32) -> Self {
        let (width, height) = (regions.width, regions.height);
        let ground = regions.ground_colour();
        let stroke = |i: usize| apart(regions.colour(i), ground) >= inked;
        let mut of = vec![0u32; width * height];
        let mut list: Vec<Lot> = vec![];
        let mut next = vec![];
        for start in 0..width * height {
            if of[start] != 0 || !stroke(start) {
                continue;
            }
            let id = list.len() as u32 + 1;
            let mut bounds = [usize::MAX, usize::MAX, 0, 0];
            let (mut area, mut sum) = (0usize, [0u64; 3]);
            of[start] = id;
            next.push(start);
            while let Some(i) = next.pop() {
                let (x, y) = (i % width, i / width);
                bounds = [
                    bounds[0].min(x),
                    bounds[1].min(y),
                    bounds[2].max(x),
                    bounds[3].max(y),
                ];
                area += 1;
                let colour = regions.colour(i);
                for c in 0..3 {
                    sum[c] += u64::from(colour[c]);
                }
                for ny in y.saturating_sub(1)..=(y + 1).min(height - 1) {
                    for nx in x.saturating_sub(1)..=(x + 1).min(width - 1) {
                        let j = ny * width + nx;
                        if of[j] == 0 && stroke(j) {
                            of[j] = id;
                            next.push(j);
                        }
                    }
                }
            }
            list.push(Lot {
                bounds,
                area,
                colour: [0, 1, 2].map(|c| (sum[c] / area.max(1) as u64) as u8),
            });
        }
        Self { of, list }
    }
}

/// The rows of an area's pixels: for each row of its box, from where to
/// where its pixels lie (the last one included), holes and all.
#[derive(Clone, Debug)]
pub(crate) struct Spans {
    pub top: usize,
    pub rows: Vec<Option<(usize, usize)>>,
}

impl Spans {
    /// The rows of the area `r`. A row a line cuts short (one that runs
    /// into the area from its side) is as long as the rows the reach above
    /// and below it both are.
    pub fn of(regions: &Regions<'_>, r: usize) -> Self {
        let [x0, y0, x1, y1] = regions.list[r].bounds;
        let rows: Vec<Option<(usize, usize)>> = (y0..=y1)
            .map(|y| {
                let row = &regions.label[y * regions.width..][x0..=x1];
                let first = row.iter().position(|l| *l as usize == r)?;
                let last = row.iter().rposition(|l| *l as usize == r)?;
                Some((x0 + first, x0 + last))
            })
            .collect();
        // Widened to the widest of the rows about each, then narrowed to
        // the narrowest of those: what is narrower than its rows above and
        // below is filled.
        let about = |rows: &[Option<(usize, usize)>], widen: bool| -> Vec<Option<(usize, usize)>> {
            (0..rows.len())
                .map(|y| {
                    // Past the first and last rows there is nothing: no
                    // row there is as narrow as that.
                    if !widen && (y < regions.reach || y + regions.reach >= rows.len()) {
                        return None;
                    }
                    let window = &rows
                        [y.saturating_sub(regions.reach)..(y + regions.reach + 1).min(rows.len())];
                    let mut spans = window.iter().flatten();
                    let first = *spans.next()?;
                    Some(spans.fold(first, |(a, b), (c, d)| {
                        if widen {
                            (a.min(*c), b.max(*d))
                        } else {
                            (a.max(*c), b.min(*d))
                        }
                    }))
                })
                .collect()
        };
        let closed = about(&about(&rows, true), false);
        let rows = rows
            .iter()
            .zip(closed)
            .map(|(row, closed)| match (row, closed) {
                (Some((a, b)), Some((c, d))) => Some(((*a).min(c), (*b).max(d))),
                (row, closed) => row.or(closed),
            })
            .collect();
        Self { top: y0, rows }
    }

    /// The span of row `y`.
    pub fn row(&self, y: usize) -> Option<(usize, usize)> {
        y.checked_sub(self.top)
            .and_then(|i| self.rows.get(i).copied().flatten())
    }

    /// Whether the pixel `(x, y)` is within the rows.
    pub fn holds(&self, x: f64, y: f64) -> bool {
        y >= 0.0
            && self
                .row(y as usize)
                .is_some_and(|(a, b)| x >= a as f64 && x <= b as f64 + 1.0)
    }

    /// The rows grown by `by` pixels to every side: for each row from `by`
    /// above the first, its span.
    pub fn grown(&self, by: usize) -> (usize, Vec<Option<(usize, usize)>>) {
        let top = self.top.saturating_sub(by);
        let bottom = self.top + self.rows.len() + by;
        let rows = (top..bottom)
            .map(|y| {
                let mut span: Option<(usize, usize)> = None;
                for near in y.saturating_sub(by)..=y + by {
                    if let Some((a, b)) = self.row(near) {
                        span = Some(span.map_or((a, b), |(c, d)| (c.min(a), d.max(b))));
                    }
                }
                span.map(|(a, b)| (a.saturating_sub(by), b + by))
            })
            .collect();
        (top, rows)
    }
}

/// The shape rows draw, by how they fill their box: a rectangle, one with
/// its corners rounded, an ellipse, a diamond, a triangle, a parallelogram
/// or a hexagon as Office names them; `other` for a shape like none.
pub(crate) fn geometry(rows: &[Option<(f64, f64)>]) -> &'static str {
    const GRID: usize = 32;
    let spans: Vec<(f64, f64)> = rows.iter().flatten().copied().collect();
    if spans.is_empty() || rows.len() < 2 {
        return "other";
    }
    let left = spans.iter().map(|s| s.0).fold(f64::MAX, f64::min);
    let right = spans.iter().map(|s| s.1).fold(f64::MIN, f64::max);
    let width = right - left;
    if width <= 0.0 {
        return "other";
    }
    // The rows on a grid: for each of its rows, the share of the width
    // covered from and to.
    let grid: Vec<Option<(f64, f64)>> = (0..GRID)
        .map(|g| {
            let at = ((g as f64 + 0.5) / GRID as f64 * rows.len() as f64) as usize;
            rows[at.min(rows.len() - 1)].map(|(a, b)| ((a - left) / width, (b - left) / width))
        })
        .collect();
    // How much of the grid the rows and a shape share, of what either covers.
    let like = |shape: &dyn Fn(f64) -> Option<(f64, f64)>| {
        let (mut both, mut either) = (0.0, 0.0);
        for (g, row) in grid.iter().enumerate() {
            let other = shape((g as f64 + 0.5) / GRID as f64);
            let len = |s: Option<(f64, f64)>| s.map_or(0.0, |(a, b)| (b - a).max(0.0));
            let shared = match (row, other) {
                (Some((a, b)), Some((c, d))) => (b.min(d) - a.max(c)).max(0.0),
                _ => 0.0,
            };
            both += shared;
            either += len(*row) + len(other) - shared;
        }
        if either > 0.0 { both / either } else { 0.0 }
    };
    // Each shape by the span it covers at the height `t` of its box.
    type Span<'a> = &'a dyn Fn(f64) -> Option<(f64, f64)>;
    // How far a parallelogram leans: as far in as its first or its last
    // row begins, whichever begins further in, a fifth of its width where
    // neither tells (a shape of another kind).
    let begins = |row: Option<(f64, f64)>| row.map_or(0.0, |(a, _)| a);
    let lean = begins(grid[0]).max(begins(grid[GRID - 1]));
    let lean = if (0.05..=0.45).contains(&lean) {
        lean
    } else {
        0.2
    };
    let shapes: [(&'static str, Span<'_>); 9] = [
        ("rect", &|_| Some((0.0, 1.0))),
        ("ellipse", &|t| {
            let half = (0.25 - (t - 0.5) * (t - 0.5)).max(0.0).sqrt();
            Some((0.5 - half, 0.5 + half))
        }),
        ("diamond", &|t| {
            let half = 0.5 - (t - 0.5).abs();
            Some((0.5 - half, 0.5 + half))
        }),
        ("triangle", &|t| Some((0.5 - t / 2.0, 0.5 + t / 2.0))),
        ("triangle", &|t| Some((t / 2.0, 1.0 - t / 2.0))),
        ("parallelogram", &|t| {
            Some((lean * (1.0 - t), 1.0 - lean * t))
        }),
        ("parallelogram", &|t| {
            Some((lean * t, 1.0 - lean + lean * t))
        }),
        ("hexagon", &|t| {
            let cut = 0.4 * (0.5 - t).abs();
            Some((cut, 1.0 - cut))
        }),
        ("other", &|_| None),
    ];
    let (name, best) = shapes
        .iter()
        .map(|(name, shape)| (*name, like(*shape)))
        .fold(
            ("other", 0.0),
            |best, next| {
                if next.1 > best.1 { next } else { best }
            },
        );
    match name {
        // A rectangle whose corners alone are cut, each alike, is rounded.
        "rect" => {
            let cut = |row: Option<(f64, f64)>| row.map_or(1.0, |(a, b)| a.max(1.0 - b));
            let ends = cut(grid[0]).min(cut(grid[GRID - 1]));
            let middle = cut(grid[GRID / 2]);
            // As far in as a twentieth of its height: a picture saved
            // with loss, or looked through without its grain, wears the
            // corners of a rectangle a pixel or two.
            let worn = ends * width < 0.05 * rows.len() as f64;
            if best >= 0.86 && ends >= 0.008 && middle < 0.02 && !worn {
                "roundRect"
            } else if best >= 0.93 {
                "rect"
            } else {
                "other"
            }
        }
        _ if best >= 0.88 => name,
        _ => "other",
    }
}

#[cfg(test)]
mod tests {
    use super::{Regions, calmed, geometry, grain, middles_along};

    #[test]
    fn worn_corners_are_no_rounding_and_a_parallelogram_leans_as_it_is_drawn() {
        // A box 200 by 60 whose rows begin and end as `cut` tells of each.
        let rows = |cut: &dyn Fn(usize) -> f64| -> Vec<Option<(f64, f64)>> {
            (0..60).map(|y| Some((cut(y), 200.0 - cut(y)))).collect()
        };
        // Corners worn two pixels, as a picture saved with loss leaves them.
        let worn = rows(&|y| match y.min(59 - y) {
            0 => 2.0,
            1 => 1.0,
            _ => 0.0,
        });
        assert_eq!(geometry(&worn), "rect");
        // Corners rounded ten pixels deep.
        let round = rows(&|y| {
            let in_from_end = y.min(59 - y) as f64;
            if in_from_end < 10.0 {
                10.0 - (100.0 - (10.0 - in_from_end - 0.5).powi(2)).max(0.0).sqrt()
            } else {
                0.0
            }
        });
        assert_eq!(geometry(&round), "roundRect");
        // A parallelogram that leans a third of its height and more.
        let leaning: Vec<Option<(f64, f64)>> = (0..60)
            .map(|y| {
                let off = 0.35 * (59 - y) as f64;
                Some((off, 180.0 + off))
            })
            .collect();
        assert_eq!(geometry(&leaning), "parallelogram");
    }

    /// A picture of `width` by `height` grey pixels, each as `shade` gives.
    fn picture(width: usize, height: usize, shade: impl Fn(usize, usize) -> u8) -> Vec<u8> {
        (0..width * height)
            .flat_map(|i| {
                let value = shade(i % width, i / width);
                [value, value, value, 255]
            })
            .collect()
    }

    /// A square of 30 from (20, 10), filled 225 on a ground of 255.
    fn square(x: usize, y: usize) -> bool {
        (20..50).contains(&x) && (10..40).contains(&y)
    }

    #[test]
    fn a_flat_area_a_soft_edge_runs_into_is_an_area_by_itself() {
        // The edge of the square steps to the ground by 6 a pixel: each
        // step joins, and the square is of the ground but for its colour.
        let soft = |x: usize, y: usize| {
            let out =
                |at: usize, from: usize, to: usize| from.saturating_sub(at) + at.saturating_sub(to);
            let away = out(x, 20, 49).max(out(y, 10, 39));
            (225 + 6 * away.min(5)) as u8
        };
        let pixels = picture(80, 50, soft);
        let regions = Regions::of(80, 50, &pixels, 3);
        let (inside, outside) = (regions.label[25 * 80 + 35], regions.label[0]);
        assert_ne!(inside, outside);
        assert_eq!(outside as usize, regions.ground);
        assert_eq!(regions.list[inside as usize].colour, [225; 3]);
        assert_eq!(regions.ground_colour(), [255; 3]);
        // A fill shaded evenly from one side to the other is one area.
        let pixels = picture(100, 40, |x, _| 150 + x as u8);
        let regions = Regions::of(100, 40, &pixels, 3);
        assert_eq!(regions.list.len(), 1);
    }

    #[test]
    fn the_middle_values_along_a_row_are_those_of_the_sorted_squares() {
        let mut seed = 5u64;
        let mut next = || {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (seed >> 33) as u8
        };
        for (width, height) in [(1, 1), (2, 3), (3, 2), (4, 9), (17, 11), (40, 6)] {
            // Any values, and those of a grainy picture with a few strokes.
            for grainy in [false, true] {
                let pixels: Vec<u8> = (0..4 * width * height)
                    .map(|_| match next() {
                        value if !grainy => value,
                        value if value < 30 => value,
                        value => 240 + value % 16,
                    })
                    .collect();
                for y in 0..height {
                    let mut found = vec![[0u8; 3]; width];
                    for c in 0..3 {
                        middles_along(&pixels, [width, height], y, c, &mut found);
                    }
                    for (x, found) in found.iter().enumerate() {
                        let sorted = [0, 1, 2].map(|c| {
                            let mut near: Vec<u8> = (0..25)
                                .map(|n| {
                                    let nx = (x + n % 5).saturating_sub(2).min(width - 1);
                                    let ny = (y + n / 5).saturating_sub(2).min(height - 1);
                                    pixels[4 * (ny * width + nx) + c]
                                })
                                .collect();
                            near.sort_unstable();
                            near[12]
                        });
                        assert_eq!(*found, sorted, "{width}x{height} at {x}, {y}");
                    }
                }
            }
        }
    }

    #[test]
    fn a_grainy_picture_is_calmed_to_its_areas_and_keeps_its_lines() {
        // Grain of up to 7 either way over a square on white, and a black
        // line a pixel thick down the picture at x = 60.
        let grainy = |x: usize, y: usize| {
            if x == 60 {
                return 0;
            }
            let noise = ((x * 7919 + y * 104_729 + (x * y) % 13) % 15) as i32 - 7;
            (if square(x, y) { 225 } else { 248 } + noise) as u8
        };
        let pixels = picture(80, 50, grainy);
        let flat = picture(80, 50, |x, y| if square(x, y) { 225 } else { 248 });
        assert_eq!(grain(80, 50, &flat), 0);
        let found = grain(80, 50, &pixels);
        assert!(found >= 3, "{found}");
        let calm = calmed(80, 50, &pixels, found);
        let regions = Regions::of(80, 50, &calm, 3);
        let (inside, outside) = (regions.label[25 * 80 + 35], regions.label[0]);
        assert_ne!(inside, outside);
        assert!(regions.wide(inside as usize) && regions.wide(outside as usize));
        assert!((0..50).all(|y| calm[4 * (y * 80 + 60)] == 0));
    }
}
