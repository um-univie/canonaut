//! Portable inner-loop primitives for nauty's hot paths.
//!
//! All operations treat slices as flat arrays of machine-word (usize) elements.
//! Small sizes (len ≤ 4) are handled with inlined unrolled fast paths that
//! compile to straight-line code.  Larger sizes use plain scalar loops that
//! LLVM auto-vectorizes for whatever target the crate is built for — for
//! example vcntq_u8 on aarch64 for and_popcount, 128-bit AND/OR elsewhere.
//!
//! Nothing here is tuned to a particular CPU.  The one target difference
//! handled explicitly is popcount: baseline x86-64 (plain builds and Python
//! wheels) and RISC-V without Zbb count bits in software, so the popcount
//! helpers take a `SOFTWARE` parameter (see [`SOFTWARE_POPCOUNT`]) that adds
//! empty-word tests, and dense refinement switches to a POPCNT-enabled copy
//! when the CPU has the instruction (`refine::refine`).

/// Whether `count_ones` compiles to a bit trick rather than one instruction:
/// x86 without POPCNT (the x86-64 baseline that plain builds and Python wheels
/// target) and RISC-V without Zbb.  Code that enables POPCNT at run time
/// (see `refine::refine`) passes `false` for its own copy instead.
pub(crate) const SOFTWARE_POPCOUNT: bool = cfg!(any(
    all(
        any(target_arch = "x86", target_arch = "x86_64"),
        not(target_feature = "popcnt")
    ),
    all(
        any(target_arch = "riscv32", target_arch = "riscv64"),
        not(target_feature = "zbb")
    )
));

/// Population count of a word that is often zero.
///
/// Without a hardware popcount (baseline x86-64, RISC-V without Zbb),
/// `count_ones` is a dozen-instruction bit trick, so an empty word is worth
/// testing first, as nauty's `refine1` does.  With hardware popcount the
/// test would only add a branch.  `SOFTWARE` says which case applies.
#[inline(always)]
pub(crate) fn popcount_often_zero<const SOFTWARE: bool>(word: usize) -> u32 {
    if SOFTWARE && word == 0 {
        return 0;
    }
    word.count_ones()
}

/// Computes `sum_i popcount(left[i] & right[i])` over `word_count` words.
///
/// Fast paths for word_count ≤ 4 are inlined.  For word_count > 4 the plain loop lets LLVM
/// emit vcntq_u8 + horizontal reduction on aarch64 (same as C nauty's compiler).
/// `SOFTWARE` is whether popcount is done in software, as for
/// [`popcount_often_zero`].
#[inline(always)]
pub fn and_popcount<const SOFTWARE: bool>(
    left: &[usize],
    right: &[usize],
    word_count: usize,
) -> u32 {
    match word_count {
        1 => popcount_often_zero::<SOFTWARE>(left[0] & right[0]),
        2 => {
            popcount_often_zero::<SOFTWARE>(left[0] & right[0])
                + popcount_often_zero::<SOFTWARE>(left[1] & right[1])
        }
        3 => {
            popcount_often_zero::<SOFTWARE>(left[0] & right[0])
                + popcount_often_zero::<SOFTWARE>(left[1] & right[1])
                + popcount_often_zero::<SOFTWARE>(left[2] & right[2])
        }
        4 => {
            popcount_often_zero::<SOFTWARE>(left[0] & right[0])
                + popcount_often_zero::<SOFTWARE>(left[1] & right[1])
                + popcount_often_zero::<SOFTWARE>(left[2] & right[2])
                + popcount_often_zero::<SOFTWARE>(left[3] & right[3])
        }
        _ => {
            // Without a hardware popcount, `count_ones` costs a dozen
            // instructions per word.  Refinement mostly intersects rows with
            // small cells, so many intersections are empty: test that first,
            // as nauty's `setinter` skips empty words, but over the whole row
            // so the counting loop below stays branch-free and vectorized.
            if SOFTWARE
                && left[..word_count]
                    .iter()
                    .zip(&right[..word_count])
                    .fold(0, |any, (&l, &r)| any | (l & r))
                    == 0
            {
                return 0;
            }
            let mut popcount_sum = 0u32;
            for (&left_word, &right_word) in
                left[..word_count].iter().zip(right[..word_count].iter())
            {
                popcount_sum += (left_word & right_word).count_ones();
            }
            popcount_sum
        }
    }
}

/// Computes `target[i] &= source[i]` for `word_count` words, in place.
#[inline(always)]
pub fn intersect_inplace(target: &mut [usize], source: &[usize], word_count: usize) {
    match word_count {
        1 => target[0] &= source[0],
        2 => {
            target[0] &= source[0];
            target[1] &= source[1];
        }
        3 => {
            target[0] &= source[0];
            target[1] &= source[1];
            target[2] &= source[2];
        }
        4 => {
            target[0] &= source[0];
            target[1] &= source[1];
            target[2] &= source[2];
            target[3] &= source[3];
        }
        _ => {
            for (target_word, &source_word) in target[..word_count]
                .iter_mut()
                .zip(source[..word_count].iter())
            {
                *target_word &= source_word;
            }
        }
    }
}

/// Returns `true` if `fixed_points` is **not** a subset of `other_fixed_points` over `word_count` words.
///
/// Equivalent to `any bit set in (fixed_points[i] & !other_fixed_points[i])`.
#[inline(always)]
pub fn andn_any(fixed_points: &[usize], other_fixed_points: &[usize], word_count: usize) -> bool {
    match word_count {
        1 => fixed_points[0] & !other_fixed_points[0] != 0,
        2 => {
            (fixed_points[0] & !other_fixed_points[0]) | (fixed_points[1] & !other_fixed_points[1])
                != 0
        }
        3 => {
            (fixed_points[0] & !other_fixed_points[0])
                | (fixed_points[1] & !other_fixed_points[1])
                | (fixed_points[2] & !other_fixed_points[2])
                != 0
        }
        4 => {
            (fixed_points[0] & !other_fixed_points[0])
                | (fixed_points[1] & !other_fixed_points[1])
                | (fixed_points[2] & !other_fixed_points[2])
                | (fixed_points[3] & !other_fixed_points[3])
                != 0
        }
        _ => {
            let mut any_bits = 0usize;
            for (&fixed_word, &other_word) in fixed_points[..word_count]
                .iter()
                .zip(other_fixed_points[..word_count].iter())
            {
                any_bits |= fixed_word & !other_word;
            }
            any_bits != 0
        }
    }
}

/// Computes `(any(mask_bits[i] & row[i]), any(mask_bits[i] & !row[i]))` over `word_count` words.
#[inline(always)]
pub fn or_reduce_masked(mask_bits: &[usize], row: &[usize], word_count: usize) -> (bool, bool) {
    match word_count {
        1 => ((mask_bits[0] & row[0]) != 0, (mask_bits[0] & !row[0]) != 0),
        2 => (
            (mask_bits[0] & row[0]) | (mask_bits[1] & row[1]) != 0,
            (mask_bits[0] & !row[0]) | (mask_bits[1] & !row[1]) != 0,
        ),
        3 => (
            (mask_bits[0] & row[0]) | (mask_bits[1] & row[1]) | (mask_bits[2] & row[2]) != 0,
            (mask_bits[0] & !row[0]) | (mask_bits[1] & !row[1]) | (mask_bits[2] & !row[2]) != 0,
        ),
        4 => (
            (mask_bits[0] & row[0])
                | (mask_bits[1] & row[1])
                | (mask_bits[2] & row[2])
                | (mask_bits[3] & row[3])
                != 0,
            (mask_bits[0] & !row[0])
                | (mask_bits[1] & !row[1])
                | (mask_bits[2] & !row[2])
                | (mask_bits[3] & !row[3])
                != 0,
        ),
        _ => {
            let mut any_and = 0usize;
            let mut any_andnot = 0usize;
            for (&mask_word, &row_word) in
                mask_bits[..word_count].iter().zip(row[..word_count].iter())
            {
                any_and |= mask_word & row_word;
                any_andnot |= mask_word & !row_word;
            }
            (any_and != 0, any_andnot != 0)
        }
    }
}
