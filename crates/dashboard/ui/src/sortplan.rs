//! The maths of a sortable list (`Grip` in `common.rs`), kept apart from the page so tests can run it.
//! Rows are in page order. Tops and heights are in pixels at the start of the drag. A row with `block`
//! carries the next `block` rows with it (a category and its channels).

/// A row of the list as it stood when the drag began.
#[derive(Clone, Debug)]
pub struct Geo {
    /// The row's key (`data-i`).
    pub k: usize,
    pub top: f64,
    pub h: f64,
    /// Rows that follow and move with this one. `Some` also marks a place a block can land at.
    pub block: Option<usize>,
    /// Never a landing place (a row that keeps its place).
    pub fixed: bool,
    /// The element that holds the row; rows with the same value share a list.
    pub parent: usize,
}

/// Where the dragged row (and its block) lands: between the rows `prev` and `next` of the new order.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Landing {
    pub from: usize,
    pub prev: Option<usize>,
    pub next: Option<usize>,
}

impl Landing {
    /// The final index of the row in a list whose keys are 0, 1, 2, ... in order.
    pub fn pair(self) -> (usize, usize) {
        let to = self
            .prev
            .map_or(0, |p| if p > self.from { p } else { p + 1 });
        (self.from, to)
    }
}

/// What the rows do while the dragged one is held at `mid`.
#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    /// How far each row moves to make room (0 for the rest), in the same order as the rows.
    pub shift: Vec<f64>,
    /// The row the orange line sits on: below it (true), or above it. None while the row would stay.
    pub line: Option<(usize, bool)>,
    /// The row is held where it was: nothing moves and nothing changes on release.
    pub stay: bool,
    /// Where the dragged row's top ends up, so it glides there on release.
    pub top: f64,
    pub landing: Landing,
}

fn end(rows: &[Geo], i: usize, block: bool) -> usize {
    if block {
        (i + rows[i].block.unwrap_or(0)).min(rows.len() - 1)
    } else {
        i
    }
}

/// The plan for row `d` (with the `u` rows after it that move along) held with its middle at `mid`.
/// `pitch` is the room it leaves: its height and the gap after it. None when no row can be a place.
pub fn plan(rows: &[Geo], d: usize, pitch: f64, mid: f64) -> Option<Plan> {
    let block = rows.get(d)?.block.is_some();
    let u = end(rows, d, block) - d;
    let last_of = |i: usize| end(rows, i, block);
    // The places: every other row, or, for a block, every other block.
    let centre = |i: usize| {
        let e = last_of(i);
        (rows[i].top + rows[e].top + rows[e].h) / 2.0
    };
    let t = (0..rows.len())
        .filter(|&i| (i < d || i > d + u) && !rows[i].fixed && (!block || rows[i].block.is_some()))
        .min_by(|&a, &b| (centre(a) - mid).abs().total_cmp(&(centre(b) - mid).abs()))?;
    let own = (rows[d].top + rows[d + u].top + rows[d + u].h) / 2.0;
    if (own - mid).abs() <= (centre(t) - mid).abs() {
        let at = |i: Option<usize>| i.and_then(|i| rows.get(i)).map(|r| r.k);
        let landing = Landing {
            from: rows[d].k,
            prev: at(d.checked_sub(1)),
            next: at(Some(d + u + 1)),
        };
        return Some(Plan {
            shift: vec![0.0; rows.len()],
            line: None,
            stay: true,
            top: rows[d].top,
            landing,
        });
    }
    let after = t > d;
    let mut shift = vec![0.0; rows.len()];
    let (p, q) = if after {
        let e = last_of(t);
        for s in &mut shift[d + u + 1..=e] {
            *s = -pitch;
        }
        (Some(e), (e + 1 < rows.len()).then_some(e + 1))
    } else {
        for s in &mut shift[t..d] {
            *s = pitch;
        }
        (t.checked_sub(1), Some(t))
    };
    let top = match (p, q) {
        // Right before the row after it, as that row stands once the room is made.
        (_, Some(q))
            if block
                || p.is_none_or(|p| {
                    rows[p].parent == rows[q].parent || rows[p].block.is_some()
                }) =>
        {
            rows[q].top + shift[q] - pitch
        }
        // Last in its list: right after the row before it.
        (Some(p), _) => {
            rows[p].top
                + shift[p]
                + rows[p].h
                + (pitch - (rows[d + u].top + rows[d + u].h - rows[d].top))
        }
        (None, Some(q)) => rows[q].top + shift[q] - pitch,
        (None, None) => rows[d].top,
    };
    Some(Plan {
        shift,
        line: Some(if after {
            (last_of(t), true)
        } else {
            (t, false)
        }),
        stay: false,
        top,
        landing: Landing {
            from: rows[d].k,
            prev: p.map(|p| rows[p].k),
            next: q.map(|q| rows[q].k),
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(n: usize) -> Vec<Geo> {
        (0..n)
            .map(|k| Geo {
                k,
                top: k as f64 * 50.0,
                h: 40.0,
                block: None,
                fixed: false,
                parent: 0,
            })
            .collect()
    }

    #[test]
    fn a_row_moves_down_and_up_in_a_plain_list() {
        let rows = list(5);
        // Row 1 held near row 3: rows 2 and 3 move up, row 1 lands below row 3.
        let p = plan(&rows, 1, 50.0, 3.0 * 50.0 + 20.0).unwrap();
        assert_eq!(p.shift, [0.0, 0.0, -50.0, -50.0, 0.0]);
        assert_eq!(p.top, 150.0 + 50.0 - 50.0);
        assert_eq!(
            p.landing,
            Landing {
                from: 1,
                prev: Some(3),
                next: Some(4)
            }
        );
        assert_eq!(p.landing.pair(), (1, 3));
        assert_eq!(p.line, Some((3, true)));
        // Row 3 held near row 1: rows 1 and 2 move down, row 3 lands above row 1.
        let p = plan(&rows, 3, 50.0, 70.0).unwrap();
        assert_eq!(p.shift, [0.0, 50.0, 50.0, 0.0, 0.0]);
        assert_eq!(p.top, 50.0);
        assert_eq!(p.landing.pair(), (3, 1));
        assert_eq!(p.line, Some((1, false)));
        // The last place: the row lands where the last row stood.
        let p = plan(&rows, 0, 50.0, 400.0).unwrap();
        assert_eq!(p.top, 200.0);
        assert_eq!(p.landing.pair(), (0, 4));
    }

    #[test]
    fn a_row_held_where_it_was_stays() {
        let p = plan(&list(3), 1, 50.0, 80.0).unwrap();
        assert!(p.stay && p.line.is_none() && p.shift.iter().all(|s| *s == 0.0));
        assert_eq!(
            p.landing,
            Landing {
                from: 1,
                prev: Some(0),
                next: Some(2)
            }
        );
    }

    #[test]
    fn small_rows_with_no_gap_make_room_by_their_own_height() {
        let rows: Vec<Geo> = (0..6)
            .map(|k| Geo {
                k,
                top: k as f64 * 26.0,
                h: 26.0,
                block: None,
                fixed: false,
                parent: 0,
            })
            .collect();
        let p = plan(&rows, 4, 26.0, 26.0 * 1.5).unwrap();
        assert_eq!(p.shift, [0.0, 26.0, 26.0, 26.0, 0.0, 0.0]);
        assert_eq!(p.top, 26.0);
        assert_eq!(p.landing.pair(), (4, 1));
    }

    #[test]
    fn a_fixed_row_is_never_a_place() {
        let mut rows = list(4);
        rows[0].fixed = true;
        let p = plan(&rows, 2, 50.0, 0.0).unwrap();
        assert_eq!(p.landing.pair(), (2, 1));
    }

    #[test]
    fn a_block_moves_among_blocks_and_carries_its_rows() {
        // Two categories (blocks of 2 and 1 rows) after one loose row.
        let mut rows = list(7);
        rows[1].block = Some(2);
        rows[4].block = Some(1);
        rows[6].block = Some(0);
        // Block 1 (rows 1 to 3) held low: block 4 (rows 4, 5) moves up, the block lands after it.
        let p = plan(&rows, 1, 150.0, 4.5 * 50.0 + 20.0).unwrap();
        assert_eq!(p.shift, [0.0, 0.0, 0.0, 0.0, -150.0, -150.0, 0.0]);
        assert_eq!(
            p.landing,
            Landing {
                from: 1,
                prev: Some(5),
                next: Some(6)
            }
        );
        assert_eq!(p.top, 300.0 - 150.0);
        // The loose row is not a place for a block.
        let p = plan(&rows, 4, 100.0, 0.0).unwrap();
        assert_eq!(p.landing.prev, Some(0));
        assert_eq!(p.shift[1..4], [100.0, 100.0, 100.0]);
    }

    #[test]
    fn a_row_can_land_in_another_list() {
        // Header (block 1) with one row in list 1, header with one row in list 2 (a gap between the lists).
        let rows = vec![
            Geo {
                k: 10,
                top: 0.0,
                h: 40.0,
                block: Some(1),
                fixed: false,
                parent: 0,
            },
            Geo {
                k: 0,
                top: 60.0,
                h: 40.0,
                block: None,
                fixed: false,
                parent: 1,
            },
            Geo {
                k: 11,
                top: 160.0,
                h: 40.0,
                block: Some(1),
                fixed: false,
                parent: 0,
            },
            Geo {
                k: 1,
                top: 220.0,
                h: 40.0,
                block: None,
                fixed: false,
                parent: 2,
            },
        ];
        // Row 0 held at the bottom: it goes after row 1 (last in the second list).
        let p = plan(&rows, 1, 40.0, 300.0).unwrap();
        assert_eq!(
            p.landing,
            Landing {
                from: 0,
                prev: Some(1),
                next: None
            }
        );
        assert_eq!(p.top, 220.0 - 40.0 + 40.0);
        // Held at the second header: it lands right after that header (first in the list).
        let p = plan(&rows, 1, 40.0, 180.0).unwrap();
        assert_eq!(
            p.landing,
            Landing {
                from: 0,
                prev: Some(11),
                next: Some(1)
            }
        );
        assert_eq!(p.top, 220.0 - 40.0);
    }
}
