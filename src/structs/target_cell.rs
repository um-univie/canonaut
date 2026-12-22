/// The target cells of the nodes on the current search path, one bitset per
/// level of the tree.
///
/// Call [`reset`](Self::reset) at the start of each search; the bitsets are
/// then reused, so a warm search allocates nothing.
#[derive(Debug, Default)]
pub struct TargetCellNodePool {
    /// `cells[level - 1]` belongs to `level`.
    cells: Vec<Vec<usize>>,
    /// Number of leading `cells` that have been set up in this search.
    ready: usize,
}

impl TargetCellNodePool {
    pub fn new() -> Self {
        Self::default()
    }

    /// Prepares for a new search in O(1). The cells are cleared when their
    /// level is first reached.
    #[inline]
    pub fn reset(&mut self) {
        self.ready = 0;
    }

    /// Makes sure that levels `1..=level` have a cell. The cell of a level
    /// reached for the first time in this search is exactly `words` zeroed
    /// words: one left wider by a larger graph would name vertices that the
    /// current graph does not have.
    #[inline]
    pub fn ensure_level(&mut self, level: usize, words: usize) {
        while self.ready < level {
            match self.cells.get_mut(self.ready) {
                Some(cell) => {
                    cell.clear();
                    cell.resize(words, 0);
                }
                None => self.cells.push(vec![0; words]),
            }
            self.ready += 1;
        }
    }

    /// The target cell at `level`, counted from 1.
    ///
    /// # Panics
    ///
    /// Panics if no search has reached `level`.
    #[inline]
    pub fn cell_mut(&mut self, level: usize) -> &mut [usize] {
        &mut self.cells[level - 1]
    }
}
