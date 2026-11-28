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
    /// The areas of opaque BGRA `pixels`, measured with `reach`.
    pub fn of(width: usize, height: usize, pixels: &'a [u8], reach: usize) -> Self {
        let count = width * height;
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
                let left = (x > 0 && apart(colour, at(i - 1)) <= ALIKE).then(|| label[i - 1]);
                let up = (y > 0 && apart(colour, at(i - width)) <= ALIKE).then(|| label[i - width]);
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
        ("parallelogram", &|t| Some((0.2 * (1.0 - t), 1.0 - 0.2 * t))),
        ("parallelogram", &|t| Some((0.2 * t, 0.8 + 0.2 * t))),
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
            if best >= 0.86 && ends >= 0.008 && middle < 0.02 {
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
