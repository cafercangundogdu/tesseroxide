// Derived from LLVM libc++ (https://libcxx.llvm.org/, as shipped with Xcode 26):
// libcxx/include/__algorithm/sort.h, sift_down.h, pop_heap.h, push_heap.h (module libcxx), and from
// Microsoft STL (https://github.com/microsoft/STL, main branch): stl/inc/algorithm,
// stl/inc/__msvc_heap_algorithms.hpp (module msvc); Apache License v2.0 with LLVM Exceptions.
//   Copyright (c) Microsoft Corporation.
// Module libstdcxx is derived from the HP/SGI STL 3.x (stl_algo.h, stl_heap.h); its notices are
// reproduced in that module's documentation.
// Translated to Rust and modified by the tesseroxide Authors. See NOTICE, section 7.

//! Bit-exact imitation of the `std::sort` algorithms of the C++ standard libraries.
//!
//! `std::sort` is not stable: the final order of EQUAL-keyed elements depends on the library's
//! algorithm. Tesseract uses it in places such as `ELIST::sort` (x order of blobs, textord) and `RecodeBeamSearch`
//! (`extractSymbolChoices`: equal-scoring nodes); a bit-exact result requires the SAME permutation
//! as the library Tesseract was built with.
//!
//! | library | where | algorithm |
//! |---|---|---|
//! | [`Stl::Libcxx`] (LLVM libc++, Xcode 26) | macOS/iOS, Android, FreeBSD | introsort, sorting networks for small arrays (3/4/5), insertion sort below `< 24`, ninther `> 128`, `partition_left/right` |
//! | [`Stl::Libstdcxx`] (GCC libstdc++ 13) | Linux glibc/musl, MinGW | introsort (threshold 16, median of three `first+1, mid, last-1`), a single final insertion sort pass |
//! | [`Stl::Msvc`] (Microsoft STL) | Windows MSVC | insertion sort threshold 32, Tukey ninther `> 40`, "fat" (equal-collecting) partition — **not verified**, see below |
//!
//! All of them fall back to heap sort (make_heap + sort_heap) once the depth limit is exceeded; that path is
//! also imitated with each library's own heap algorithm.
//!
//! Verification: `docker/cxxsort_ref.cpp` sorts inputs with plenty of equality using the platform library;
//! the summaries of the libc++ (macOS Xcode 26) and libstdc++ (Ubuntu 24.04 GCC 13) outputs are embedded
//! in the tests below; `docker/cxxsort_vectors.cpp` adds libstdc++ vectors for every size up to 40,
//! the thresholds, large and patterned inputs, `nth_element` at every position and adversarial
//! inputs that exhaust the depth limit of `sort` and `nth_element`. The MSVC STL was ported from the source (microsoft/STL `main`, `_Sort_unchecked`);
//! on Windows CI it is checked against the real MSVC output via `TESSEROXIDE_CXXSORT_REF`.
//!
//! Which library is used is chosen from the build target ([`STL`]): the assumption is "how a distribution/user
//! compiles Tesseract on this platform". To map to a Tesseract built with a different toolchain
//! (e.g. clang + libc++ on Linux), [`sort_with`] can be called directly.

/// C++ standard library.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Stl {
    /// LLVM libc++ (Apple Xcode, Android NDK, FreeBSD)
    Libcxx,
    /// GNU libstdc++ (Linux distributions, MinGW)
    Libstdcxx,
    /// Microsoft STL (MSVC)
    Msvc,
}

/// The C++ library Tesseract links against by default on this build target.
pub const STL: Stl = if cfg!(any(
    target_vendor = "apple",
    target_os = "android",
    target_os = "freebsd"
)) {
    Stl::Libcxx
} else if cfg!(target_env = "msvc") {
    Stl::Msvc
} else {
    Stl::Libstdcxx
};

/// `std::sort(v.begin(), v.end(), less)` — with this platform's library ([`STL`]).
#[inline]
pub fn sort<T: Copy>(v: &mut [T], less: impl Fn(&T, &T) -> bool) {
    sort_with(STL, v, less)
}

/// A specific library's `std::sort`.
pub fn sort_with<T: Copy>(stl: Stl, v: &mut [T], less: impl Fn(&T, &T) -> bool) {
    match stl {
        Stl::Libcxx => libcxx::sort(v, &less),
        Stl::Libstdcxx => libstdcxx::sort(v, &less),
        Stl::Msvc => msvc::sort(v, &less),
    }
}

/// `std::make_heap` + `std::sort_heap` (introsort's depth limit path; also exposed separately for tests).
pub fn heap_sort_with<T: Copy>(stl: Stl, v: &mut [T], less: impl Fn(&T, &T) -> bool) {
    let n = v.len();
    match stl {
        Stl::Libcxx => {
            libcxx::make_heap(v, 0, n, &less);
            libcxx::sort_heap(v, 0, n, &less);
        }
        Stl::Libstdcxx => {
            libstdcxx::make_heap(v, 0, n, &less);
            libstdcxx::sort_heap(v, 0, n, &less);
        }
        Stl::Msvc => {
            msvc::make_heap(v, 0, n, &less);
            msvc::sort_heap(v, 0, n, &less);
        }
    }
}

/// `std::nth_element(first, first + nth, last, less)` — libstdc++ and MSVC STL imitations. libc++'s
/// (the branching `__nth_element`) is in `crate::page::sort::nth_element` and this function calls it when the
/// platform is not libc++. With equal keys, which element ends up at `nth` depends on the library
/// (e.g. the median point in `DetLineFit::ConstrainedFit`).
pub fn nth_element_with<T: Copy>(stl: Stl, v: &mut [T], nth: usize, less: impl Fn(&T, &T) -> bool) {
    match stl {
        Stl::Libstdcxx => libstdcxx::nth_element(v, nth, &less),
        Stl::Msvc => msvc::nth_element(v, nth, &less),
        Stl::Libcxx => panic!("libc++ nth_element: crate::page::sort::nth_element"),
    }
}

/// floor(log2(n)), n > 0
fn log2(n: usize) -> i64 {
    (usize::BITS - 1 - n.leading_zeros()) as i64
}

// =============================================================================================
/// LLVM libc++ (`__algorithm/sort.h`, `sift_down.h`, `pop_heap.h`, `push_heap.h`; Xcode 26).
/// The branchless path is only for arithmetic types + `std::less`; since Tesseract uses pointers +
/// a lambda, the branching path is imitated.
mod libcxx {
    type C<'a, T> = &'a dyn Fn(&T, &T) -> bool;

    fn sort3<T: Copy>(v: &mut [T], x: usize, y: usize, z: usize, c: C<T>) -> bool {
        if !c(&v[y], &v[x]) {
            if !c(&v[z], &v[y]) {
                return false;
            }
            v.swap(y, z);
            if c(&v[y], &v[x]) {
                v.swap(x, y);
            }
            return true;
        }
        if c(&v[z], &v[y]) {
            v.swap(x, z);
            return true;
        }
        v.swap(x, y);
        if c(&v[z], &v[y]) {
            v.swap(y, z);
        }
        true
    }
    fn sort4<T: Copy>(v: &mut [T], x1: usize, x2: usize, x3: usize, x4: usize, c: C<T>) {
        sort3(v, x1, x2, x3, c);
        if c(&v[x4], &v[x3]) {
            v.swap(x3, x4);
            if c(&v[x3], &v[x2]) {
                v.swap(x2, x3);
                if c(&v[x2], &v[x1]) {
                    v.swap(x1, x2);
                }
            }
        }
    }
    fn sort5<T: Copy>(v: &mut [T], x: [usize; 5], c: C<T>) {
        sort4(v, x[0], x[1], x[2], x[3], c);
        if c(&v[x[4]], &v[x[3]]) {
            v.swap(x[3], x[4]);
            if c(&v[x[3]], &v[x[2]]) {
                v.swap(x[2], x[3]);
                if c(&v[x[2]], &v[x[1]]) {
                    v.swap(x[1], x[2]);
                    if c(&v[x[1]], &v[x[0]]) {
                        v.swap(x[0], x[1]);
                    }
                }
            }
        }
    }
    fn insertion_sort<T: Copy>(v: &mut [T], first: usize, last: usize, c: C<T>) {
        if first == last {
            return;
        }
        for i in first + 1..last {
            let mut j = i - 1;
            if c(&v[i], &v[j]) {
                let t = v[i];
                let mut k = j;
                j = i;
                loop {
                    v[j] = v[k];
                    j = k;
                    if j == first {
                        break;
                    }
                    k -= 1;
                    if !c(&t, &v[k]) {
                        break;
                    }
                }
                v[j] = t;
            }
        }
    }
    fn insertion_sort_unguarded<T: Copy>(v: &mut [T], first: usize, last: usize, c: C<T>) {
        if first == last {
            return;
        }
        for i in first + 1..last {
            let mut j = i - 1;
            if c(&v[i], &v[j]) {
                let t = v[i];
                let mut k = j;
                j = i;
                loop {
                    v[j] = v[k];
                    j = k;
                    k -= 1;
                    if !c(&t, &v[k]) {
                        break;
                    }
                }
                v[j] = t;
            }
        }
    }
    fn insertion_sort_incomplete<T: Copy>(v: &mut [T], first: usize, last: usize, c: C<T>) -> bool {
        match last - first {
            0 | 1 => return true,
            2 => {
                if c(&v[last - 1], &v[first]) {
                    v.swap(first, last - 1);
                }
                return true;
            }
            3 => {
                sort3(v, first, first + 1, last - 1, c);
                return true;
            }
            4 => {
                sort4(v, first, first + 1, first + 2, last - 1, c);
                return true;
            }
            5 => {
                sort5(v, [first, first + 1, first + 2, first + 3, last - 1], c);
                return true;
            }
            _ => {}
        }
        let mut j = first + 2;
        sort3(v, first, first + 1, j, c);
        let mut count = 0;
        let mut i = j + 1;
        while i != last {
            if c(&v[i], &v[j]) {
                let t = v[i];
                let mut k = j;
                j = i;
                loop {
                    v[j] = v[k];
                    j = k;
                    if j == first {
                        break;
                    }
                    k -= 1;
                    if !c(&t, &v[k]) {
                        break;
                    }
                }
                v[j] = t;
                count += 1;
                if count == 8 {
                    return i + 1 == last;
                }
            }
            j = i;
            i += 1;
        }
        true
    }
    fn partition_right<T: Copy>(
        v: &mut [T],
        first0: usize,
        last0: usize,
        c: C<T>,
    ) -> (usize, bool) {
        let begin = first0;
        let pivot = v[first0];
        let mut first = first0;
        let mut last = last0;
        loop {
            first += 1;
            if !c(&v[first], &pivot) {
                break;
            }
        }
        if begin == first - 1 {
            while first < last {
                last -= 1;
                if c(&v[last], &pivot) {
                    break;
                }
            }
        } else {
            loop {
                last -= 1;
                if c(&v[last], &pivot) {
                    break;
                }
            }
        }
        let already = first >= last;
        while first < last {
            v.swap(first, last);
            loop {
                first += 1;
                if !c(&v[first], &pivot) {
                    break;
                }
            }
            loop {
                last -= 1;
                if c(&v[last], &pivot) {
                    break;
                }
            }
        }
        let pp = first - 1;
        if begin != pp {
            v[begin] = v[pp];
        }
        v[pp] = pivot;
        (pp, already)
    }
    fn partition_left<T: Copy>(v: &mut [T], first0: usize, last0: usize, c: C<T>) -> usize {
        let begin = first0;
        let pivot = v[first0];
        let mut first = first0;
        let mut last = last0;
        if c(&pivot, &v[last - 1]) {
            loop {
                first += 1;
                if c(&pivot, &v[first]) {
                    break;
                }
            }
        } else {
            loop {
                first += 1;
                if first >= last || c(&pivot, &v[first]) {
                    break;
                }
            }
        }
        if first < last {
            loop {
                last -= 1;
                if !c(&pivot, &v[last]) {
                    break;
                }
            }
        }
        while first < last {
            v.swap(first, last);
            loop {
                first += 1;
                if c(&pivot, &v[first]) {
                    break;
                }
            }
            loop {
                last -= 1;
                if !c(&pivot, &v[last]) {
                    break;
                }
            }
        }
        let pp = first - 1;
        if begin != pp {
            v[begin] = v[pp];
        }
        v[pp] = pivot;
        first
    }

    /// `__sift_down(first, comp, len, start)` (with relative indices)
    fn sift_down<T: Copy>(v: &mut [T], f: usize, len: usize, start0: usize, c: C<T>) {
        let mut start = start0;
        let mut child = start - f;
        if len < 2 || (len - 2) / 2 < child {
            return;
        }
        child = 2 * child + 1;
        let mut ci = f + child;
        if child + 1 < len && c(&v[ci], &v[ci + 1]) {
            ci += 1;
            child += 1;
        }
        if c(&v[ci], &v[start]) {
            return;
        }
        let top = v[start];
        loop {
            v[start] = v[ci];
            start = ci;
            if (len - 2) / 2 < child {
                break;
            }
            child = 2 * child + 1;
            ci = f + child;
            if child + 1 < len && c(&v[ci], &v[ci + 1]) {
                ci += 1;
                child += 1;
            }
            if c(&v[ci], &top) {
                break;
            }
        }
        v[start] = top;
    }
    pub(super) fn make_heap<T: Copy>(v: &mut [T], f: usize, l: usize, c: C<T>) {
        let n = l - f;
        if n > 1 {
            let mut s = (n - 2) / 2;
            loop {
                sift_down(v, f, n, f + s, c);
                if s == 0 {
                    break;
                }
                s -= 1;
            }
        }
    }
    fn floyd_sift_down<T: Copy>(v: &mut [T], f: usize, len: usize, c: C<T>) -> usize {
        let mut hole = f;
        let mut ci = f;
        let mut child = 0usize;
        loop {
            ci += child + 1;
            child = 2 * child + 1;
            if child + 1 < len && c(&v[ci], &v[ci + 1]) {
                ci += 1;
                child += 1;
            }
            v[hole] = v[ci];
            hole = ci;
            if child > (len - 2) / 2 {
                return hole;
            }
        }
    }
    /// `__sift_up(first, last, comp, len)`
    fn sift_up<T: Copy>(v: &mut [T], f: usize, last0: usize, len0: usize, c: C<T>) {
        if len0 > 1 {
            let mut len = (len0 - 2) / 2;
            let mut ptr = f + len;
            let mut last = last0 - 1;
            if c(&v[ptr], &v[last]) {
                let t = v[last];
                loop {
                    v[last] = v[ptr];
                    last = ptr;
                    if len == 0 {
                        break;
                    }
                    len = (len - 1) / 2;
                    ptr = f + len;
                    if !c(&v[ptr], &t) {
                        break;
                    }
                }
                v[last] = t;
            }
        }
    }
    fn pop_heap<T: Copy>(v: &mut [T], f: usize, last0: usize, len: usize, c: C<T>) {
        if len > 1 {
            let top = v[f];
            let mut hole = floyd_sift_down(v, f, len, c);
            let last = last0 - 1;
            if hole == last {
                v[hole] = top;
            } else {
                v[hole] = v[last];
                hole += 1;
                v[last] = top;
                sift_up(v, f, hole, hole - f, c);
            }
        }
    }
    pub(super) fn sort_heap<T: Copy>(v: &mut [T], f: usize, l: usize, c: C<T>) {
        let mut last = l;
        let mut n = l - f;
        while n > 1 {
            pop_heap(v, f, last, n, c);
            last -= 1;
            n -= 1;
        }
    }

    fn introsort<T: Copy>(
        v: &mut [T],
        mut first: usize,
        mut last: usize,
        c: C<T>,
        mut depth: i64,
        mut leftmost: bool,
    ) {
        const LIMIT: usize = 24;
        const NINTHER: usize = 128;
        loop {
            let len = last - first;
            match len {
                0 | 1 => return,
                2 => {
                    if c(&v[last - 1], &v[first]) {
                        v.swap(first, last - 1);
                    }
                    return;
                }
                3 => {
                    sort3(v, first, first + 1, last - 1, c);
                    return;
                }
                4 => {
                    sort4(v, first, first + 1, first + 2, last - 1, c);
                    return;
                }
                5 => {
                    sort5(v, [first, first + 1, first + 2, first + 3, last - 1], c);
                    return;
                }
                _ => {}
            }
            if len < LIMIT {
                if leftmost {
                    insertion_sort(v, first, last, c);
                } else {
                    insertion_sort_unguarded(v, first, last, c);
                }
                return;
            }
            if depth == 0 {
                // __partial_sort(first, last, last): make_heap + sort_heap
                make_heap(v, first, last, c);
                sort_heap(v, first, last, c);
                return;
            }
            depth -= 1;
            let half = len / 2;
            if len > NINTHER {
                sort3(v, first, first + half, last - 1, c);
                sort3(v, first + 1, first + half - 1, last - 2, c);
                sort3(v, first + 2, first + half + 1, last - 3, c);
                sort3(v, first + half - 1, first + half, first + half + 1, c);
                v.swap(first, first + half);
            } else {
                sort3(v, first + half, first, last - 1, c);
            }
            if !leftmost && !c(&v[first - 1], &v[first]) {
                first = partition_left(v, first, last, c);
                continue;
            }
            let (i, already) = partition_right(v, first, last, c);
            if already {
                let fs = insertion_sort_incomplete(v, first, i, c);
                if insertion_sort_incomplete(v, i + 1, last, c) {
                    if fs {
                        return;
                    }
                    last = i;
                    continue;
                } else if fs {
                    first = i + 1;
                    continue;
                }
            }
            introsort(v, first, i, c, depth, leftmost);
            leftmost = false;
            first = i + 1;
        }
    }

    pub(super) fn sort<T: Copy>(v: &mut [T], c: C<T>) {
        let n = v.len();
        let depth = if n == 0 { 0 } else { 2 * super::log2(n) };
        introsort(v, 0, n, c, depth, true);
    }
}

// =============================================================================================
/// GNU libstdc++ ordering (`std::sort`, `std::nth_element`, `std::make_heap`, `std::sort_heap`).
///
/// Reproduces, element for element, the permutation that a program linked against GNU libstdc++
/// obtains, including the order of equal-keyed elements (compared with the output of such programs
/// in the tests below). Derived from the HP/SGI STL 3.x algorithms (`stl_algo.h`, `stl_heap.h`);
/// `docs/cxxsort-libstdcxx.md` describes the algorithm.
///
/// The HP/SGI STL sources carry the following notices:
///
/// ```text
/// Copyright (c) 1994
/// Hewlett-Packard Company
///
/// Permission to use, copy, modify, distribute and sell this software
/// and its documentation for any purpose is hereby granted without fee,
/// provided that the above copyright notice appear in all copies and
/// that both that copyright notice and this permission notice appear
/// in supporting documentation.  Hewlett-Packard Company makes no
/// representations about the suitability of this software for any
/// purpose.  It is provided "as is" without express or implied warranty.
///
/// Copyright (c) 1996, 1997
/// Silicon Graphics Computer Systems, Inc.
///
/// Permission to use, copy, modify, distribute and sell this software
/// and its documentation for any purpose is hereby granted without fee,
/// provided that the above copyright notice appear in all copies and
/// that both that copyright notice and this permission notice appear
/// in supporting documentation.  Silicon Graphics makes no
/// representations about the suitability of this software for any
/// purpose.  It is provided "as is" without express or implied warranty.
/// ```
mod libstdcxx {
    /// Keeps one arm of a comparison tree a separate branch. The empty `asm!` (an assembler
    /// comment: no instruction, no operands) cannot be speculated, so the tree is not if-converted
    /// into a chain of dependent compare/select steps that would delay every partition scan; as
    /// branches they are well predicted on ordered or tied input.
    macro_rules! arm {
        ($comment:literal) => {
            #[cfg(any(
                target_arch = "x86",
                target_arch = "x86_64",
                target_arch = "arm",
                target_arch = "aarch64",
                target_arch = "riscv64"
            ))]
            // SAFETY: an assembler comment; it emits nothing and touches no register or memory.
            unsafe {
                core::arch::asm!($comment, options(nomem, nostack, preserves_flags))
            }
        };
    }

    /// Ranges of at most this many elements are left to the final insertion sort.
    const THRESHOLD: usize = 16;

    /// Depth limit of the introspective loops: `2 * floor(log2(n))`, `n > 0`.
    #[inline]
    fn depth_limit(n: usize) -> usize {
        2 * super::log2(n) as usize
    }

    /// The SGI `__median` comparison tree over the elements at `a`, `b`, `c`: the position of the
    /// chosen element and its value.
    #[inline(always)]
    fn median_of<T: Copy, F: Fn(&T, &T) -> bool>(
        v: &[T],
        a: usize,
        b: usize,
        c: usize,
        lt: &F,
    ) -> (usize, T) {
        let (x, y, z) = (v[a], v[b], v[c]);
        if lt(&x, &y) {
            if lt(&y, &z) {
                arm!("/* median 1 */");
                (b, y)
            } else if lt(&x, &z) {
                arm!("/* median 2 */");
                (c, z)
            } else {
                arm!("/* median 3 */");
                (a, x)
            }
        } else if lt(&x, &z) {
            arm!("/* median 4 */");
            (a, x)
        } else if lt(&y, &z) {
            arm!("/* median 5 */");
            (c, z)
        } else {
            arm!("/* median 6 */");
            (b, y)
        }
    }

    /// One partition step on `[lo, hi)` (`hi - lo > 3`): the median of `lo + 1`, the middle and
    /// `hi - 1` is swapped to `lo` and stays there as the pivot; `[lo + 1, hi)` is partitioned
    /// around it with the SGI unguarded loop. Returns the cut.
    #[inline]
    fn partition_step<T: Copy, F: Fn(&T, &T) -> bool>(
        v: &mut [T],
        lo: usize,
        hi: usize,
        lt: &F,
    ) -> usize {
        lo + partition(&mut v[lo..hi], lt)
    }

    /// [`partition_step`] on a whole slice (`s.len() > 3`); returns the cut relative to `s`.
    #[inline]
    fn partition<T: Copy, F: Fn(&T, &T) -> bool>(s: &mut [T], lt: &F) -> usize {
        let n = s.len();
        let (m, pivot) = median_of(s, 1, n / 2, n - 1, lt);
        // Swap the median to the front. It never moves during the scan (the left scan starts
        // after it, the right scan stops at it at the latest), so comparing against the copy
        // `pivot` is the same as comparing against the element in place.
        s[m] = s[0];
        s[0] = pivot;
        let mut i = 1;
        let mut j = n;
        loop {
            while lt(&s[i], &pivot) {
                i += 1;
            }
            j -= 1;
            while lt(&pivot, &s[j]) {
                j -= 1;
            }
            if i >= j {
                return i;
            }
            s.swap(i, j);
            i += 1;
        }
    }

    /// SGI `__unguarded_linear_insert` of `val == v[hole]`: moves it down while it is less than
    /// the element before it; something not greater than `val` must exist further left.
    #[inline(always)]
    fn shift_down_unguarded<T: Copy, F: Fn(&T, &T) -> bool>(
        v: &mut [T],
        mut hole: usize,
        val: T,
        lt: &F,
    ) {
        let mut prev = hole - 1;
        if !lt(&val, &v[prev]) {
            return; // already in place
        }
        loop {
            v[hole] = v[prev];
            hole = prev;
            prev = prev.wrapping_sub(1);
            if !lt(&val, &v[prev]) {
                break;
            }
        }
        v[hole] = val;
    }

    /// SGI `__insertion_sort` (with `__linear_insert`) on `[lo, hi)`.
    fn insertion_sort<T: Copy, F: Fn(&T, &T) -> bool>(v: &mut [T], lo: usize, hi: usize, lt: &F) {
        let s = &mut v[lo..hi];
        if s.is_empty() {
            return;
        }
        for i in 1..s.len() {
            let val = s[i];
            if lt(&val, &s[0]) {
                let mut j = i;
                while j > 0 {
                    s[j] = s[j - 1];
                    j -= 1;
                }
                s[0] = val;
            } else {
                shift_down_unguarded(s, i, val, lt);
            }
        }
    }

    /// SGI `__final_insertion_sort` on the whole slice.
    fn final_insertion_sort<T: Copy, F: Fn(&T, &T) -> bool>(v: &mut [T], lt: &F) {
        let n = v.len();
        if n > THRESHOLD {
            insertion_sort(v, 0, THRESHOLD, lt);
            // `__unguarded_insertion_sort`: after the introsort loop the first block holds the
            // minimum of the whole range, so no scan can run off the front.
            for i in THRESHOLD..n {
                let val = v[i];
                shift_down_unguarded(v, i, val, lt);
            }
        } else {
            insertion_sort(v, 0, n, lt);
        }
    }

    /// SGI `__push_heap` over the heap `h`: lifts `val` from `hole` (`< h.len()`) towards `top`.
    ///
    /// The heap functions index without bounds checks: every index is either `hole`, checked on
    /// entry to [`adjust_heap`], a child below `h.len()` by the loop condition, or a parent of an
    /// index already in bounds. None depends on what the comparator returns.
    #[inline(always)]
    fn push_heap<T: Copy, F: Fn(&T, &T) -> bool>(
        h: &mut [T],
        mut hole: usize,
        top: usize,
        val: T,
        lt: &F,
    ) {
        while hole > top {
            let parent = (hole - 1) / 2;
            // SAFETY: parent < hole < h.len()
            unsafe {
                if !lt(h.get_unchecked(parent), &val) {
                    break;
                }
                *h.get_unchecked_mut(hole) = *h.get_unchecked(parent);
            }
            hole = parent;
        }
        // SAFETY: hole < h.len()
        unsafe { *h.get_unchecked_mut(hole) = val };
    }

    /// SGI `__adjust_heap`: moves the hole at `hole` down to a leaf along the larger children,
    /// then pushes `val` back up from there.
    #[inline]
    fn adjust_heap<T: Copy, F: Fn(&T, &T) -> bool>(h: &mut [T], mut hole: usize, val: T, lt: &F) {
        let len = h.len();
        assert!(hole < len);
        let top = hole;
        let mut child = 2 * hole + 2;
        while child < len {
            // SAFETY: child - 1 < child < len
            let left = unsafe { lt(h.get_unchecked(child), h.get_unchecked(child - 1)) };
            // The same choice either way; measured: a predicted branch is faster for elements of
            // up to 4 bytes, a select for larger ones.
            if size_of::<T>() <= 4 {
                if left {
                    arm!("/* heap: left child */");
                    child -= 1;
                }
            } else {
                child -= left as usize;
            }
            // SAFETY: child < len; hole < len (on entry, then a former child)
            unsafe { *h.get_unchecked_mut(hole) = *h.get_unchecked(child) };
            hole = child;
            child = 2 * child + 2;
        }
        if child == len {
            h[hole] = h[child - 1];
            hole = child - 1;
        }
        push_heap(h, hole, top, val, lt);
    }

    /// SGI three-iterator `__pop_heap`: the top of the heap `[base, base + len)` goes to `out`,
    /// `val` is sifted into the heap from the root.
    #[inline]
    fn pop_heap_into<T: Copy, F: Fn(&T, &T) -> bool>(
        v: &mut [T],
        base: usize,
        len: usize,
        out: usize,
        val: T,
        lt: &F,
    ) {
        v[out] = v[base];
        adjust_heap(&mut v[base..base + len], 0, val, lt);
    }

    /// `make_heap` on `v[f..l]`.
    pub(super) fn make_heap<T: Copy, F: Fn(&T, &T) -> bool>(
        v: &mut [T],
        f: usize,
        l: usize,
        lt: &F,
    ) {
        let h = &mut v[f..l];
        let len = h.len();
        if len < 2 {
            return;
        }
        let mut parent = (len - 2) / 2;
        loop {
            let val = h[parent];
            adjust_heap(h, parent, val, lt);
            if parent == 0 {
                return;
            }
            parent -= 1;
        }
    }

    /// `sort_heap` on the heap `v[f..l]`.
    pub(super) fn sort_heap<T: Copy, F: Fn(&T, &T) -> bool>(
        v: &mut [T],
        f: usize,
        l: usize,
        lt: &F,
    ) {
        let mut h = &mut v[f..l];
        while h.len() > 1 {
            // pop_heap: the top goes to the last slot, the last element is sifted in from the root
            let (heap, last) = h.split_at_mut(h.len() - 1);
            let val = last[0];
            last[0] = heap[0];
            adjust_heap(heap, 0, val, lt);
            h = heap;
        }
    }

    /// Depth-limit fallback of the introsort loop: `partial_sort(lo, hi, hi)`, whose selection
    /// loop is empty, i.e. `make_heap` + `sort_heap`.
    #[cold]
    #[inline(never)]
    fn heap_sort<T: Copy, F: Fn(&T, &T) -> bool>(v: &mut [T], lo: usize, hi: usize, lt: &F) {
        make_heap(v, lo, hi, lt);
        sort_heap(v, lo, hi, lt);
    }

    /// Introsort loop over `[lo, hi)`; the left part is continued in place, the right part recursed.
    fn introsort_loop<T: Copy, F: Fn(&T, &T) -> bool>(
        v: &mut [T],
        lo: usize,
        mut hi: usize,
        mut depth: usize,
        lt: &F,
    ) {
        while hi - lo > THRESHOLD {
            if depth == 0 {
                heap_sort(v, lo, hi, lt);
                return;
            }
            depth -= 1;
            let cut = partition_step(v, lo, hi, lt);
            introsort_loop(v, cut, hi, depth, lt);
            hi = cut;
        }
    }

    pub(super) fn sort<T: Copy, F: Fn(&T, &T) -> bool>(v: &mut [T], lt: &F) {
        let n = v.len();
        if n == 0 {
            return;
        }
        if n > THRESHOLD {
            introsort_loop(v, 0, n, depth_limit(n), lt);
        }
        final_insertion_sort(v, lt);
    }

    /// Depth-limit fallback of [`nth_element`] on `[lo, hi)`: a max-heap over `[lo, nth]` keeps
    /// the smallest elements seen (SGI `partial_sort` selection phase), then the heap top, the
    /// largest of them, is swapped to `nth`.
    #[cold]
    #[inline(never)]
    fn heap_select<T: Copy, F: Fn(&T, &T) -> bool>(
        v: &mut [T],
        lo: usize,
        nth: usize,
        hi: usize,
        lt: &F,
    ) {
        let mid = nth + 1;
        make_heap(v, lo, mid, lt);
        for i in mid..hi {
            if lt(&v[i], &v[lo]) {
                let val = v[i];
                pop_heap_into(v, lo, mid - lo, i, val, lt);
            }
        }
        v.swap(lo, nth);
    }

    pub(super) fn nth_element<T: Copy, F: Fn(&T, &T) -> bool>(v: &mut [T], nth: usize, lt: &F) {
        let (mut lo, mut hi) = (0, v.len());
        if lo == hi || nth == hi {
            return;
        }
        let mut depth = depth_limit(hi);
        while hi - lo > 3 {
            if depth == 0 {
                heap_select(v, lo, nth, hi, lt);
                return;
            }
            depth -= 1;
            let cut = partition_step(v, lo, hi, lt);
            if cut <= nth {
                lo = cut;
            } else {
                hi = cut;
            }
        }
        insertion_sort(v, lo, hi, lt);
    }
}

// =============================================================================================
/// Microsoft STL (`<algorithm>` `_Sort_unchecked`, `__msvc_heap_algorithms.hpp`; microsoft/STL main).
/// NOT VERIFIED: no local MSVC; Windows CI compares against `TESSEROXIDE_CXXSORT_REF`.
mod msvc {
    type C<'a, T> = &'a dyn Fn(&T, &T) -> bool;
    const ISORT_MAX: usize = 32;

    fn insertion_sort<T: Copy>(v: &mut [T], first: usize, last: usize, c: C<T>) {
        if first == last {
            return;
        }
        for mid in first + 1..last {
            let val = v[mid];
            if c(&val, &v[first]) {
                v.copy_within(first..mid, first + 1);
                v[first] = val;
            } else {
                let mut hole = mid;
                let mut prev = hole - 1;
                while c(&val, &v[prev]) {
                    v[hole] = v[prev];
                    hole = prev;
                    prev -= 1;
                }
                v[hole] = val;
            }
        }
    }
    fn med3<T: Copy>(v: &mut [T], first: usize, mid: usize, last: usize, c: C<T>) {
        if c(&v[mid], &v[first]) {
            v.swap(mid, first);
        }
        if c(&v[last], &v[mid]) {
            v.swap(last, mid);
            if c(&v[mid], &v[first]) {
                v.swap(mid, first);
            }
        }
    }
    fn guess_median<T: Copy>(v: &mut [T], first: usize, mid: usize, last: usize, c: C<T>) {
        let count = last - first;
        if 40 < count {
            let step = (count + 1) >> 3;
            let two = step << 1;
            med3(v, first, first + step, first + two, c);
            med3(v, mid - step, mid, mid + step, c);
            med3(v, last - two, last - step, last, c);
            med3(v, first + step, mid, last - step, c);
        } else {
            med3(v, first, mid, last, c);
        }
    }
    /// `_Partition_by_pivot_unchecked(first, pfirst, last)` -> (pfirst, plast): equals in the middle
    fn partition_by_pivot<T: Copy>(
        v: &mut [T],
        first: usize,
        mut pfirst: usize,
        last: usize,
        c: C<T>,
    ) -> (usize, usize) {
        let mut plast = pfirst + 1;
        while first < pfirst && !c(&v[pfirst - 1], &v[pfirst]) && !c(&v[pfirst], &v[pfirst - 1]) {
            pfirst -= 1;
        }
        while plast < last && !c(&v[plast], &v[pfirst]) && !c(&v[pfirst], &v[plast]) {
            plast += 1;
        }
        let mut gfirst = plast;
        let mut glast = pfirst;
        loop {
            while gfirst < last {
                if c(&v[pfirst], &v[gfirst]) {
                } else if c(&v[gfirst], &v[pfirst]) {
                    break;
                } else if plast != gfirst {
                    v.swap(plast, gfirst);
                    plast += 1;
                } else {
                    plast += 1;
                }
                gfirst += 1;
            }
            while first < glast {
                let gp = glast - 1;
                if c(&v[gp], &v[pfirst]) {
                } else if c(&v[pfirst], &v[gp]) {
                    break;
                } else {
                    pfirst -= 1;
                    if pfirst != gp {
                        v.swap(pfirst, gp);
                    }
                }
                glast -= 1;
            }
            if glast == first && gfirst == last {
                return (pfirst, plast);
            }
            if glast == first {
                if plast != gfirst {
                    v.swap(pfirst, plast);
                }
                plast += 1;
                v.swap(pfirst, gfirst);
                pfirst += 1;
                gfirst += 1;
            } else if gfirst == last {
                glast -= 1;
                pfirst -= 1;
                if glast != pfirst {
                    v.swap(glast, pfirst);
                }
                plast -= 1;
                v.swap(pfirst, plast);
            } else {
                glast -= 1;
                v.swap(gfirst, glast);
                gfirst += 1;
            }
        }
    }
    fn push_heap_by_index<T: Copy>(
        v: &mut [T],
        f: usize,
        mut hole: usize,
        top: usize,
        val: T,
        c: C<T>,
    ) {
        while top < hole {
            let idx = (hole - 1) >> 1;
            if !c(&v[f + idx], &val) {
                break;
            }
            v[f + hole] = v[f + idx];
            hole = idx;
        }
        v[f + hole] = val;
    }
    fn pop_heap_hole_by_index<T: Copy>(
        v: &mut [T],
        f: usize,
        mut hole: usize,
        bottom: usize,
        val: T,
        c: C<T>,
    ) {
        let top = hole;
        let mut idx = hole;
        let max_non_leaf = (bottom - 1) >> 1;
        while idx < max_non_leaf {
            idx = 2 * idx + 2;
            if c(&v[f + idx], &v[f + idx - 1]) {
                idx -= 1;
            }
            v[f + hole] = v[f + idx];
            hole = idx;
        }
        if idx == max_non_leaf && bottom.is_multiple_of(2) {
            v[f + hole] = v[f + bottom - 1];
            hole = bottom - 1;
        }
        push_heap_by_index(v, f, hole, top, val, c);
    }
    pub(super) fn make_heap<T: Copy>(v: &mut [T], f: usize, l: usize, c: C<T>) {
        let bottom = l - f;
        let mut hole = bottom >> 1;
        while hole > 0 {
            hole -= 1;
            let val = v[f + hole];
            pop_heap_hole_by_index(v, f, hole, bottom, val, c);
        }
    }
    pub(super) fn sort_heap<T: Copy>(v: &mut [T], f: usize, mut l: usize, c: C<T>) {
        while l - f >= 2 {
            // _Pop_heap_unchecked(first, last)
            l -= 1;
            let val = v[l];
            v[l] = v[f];
            pop_heap_hole_by_index(v, f, 0, l - f, val, c);
        }
    }
    fn sort_unchecked<T: Copy>(
        v: &mut [T],
        mut first: usize,
        mut last: usize,
        mut ideal: isize,
        c: C<T>,
    ) {
        loop {
            if last - first <= ISORT_MAX {
                insertion_sort(v, first, last, c);
                return;
            }
            if ideal <= 0 {
                make_heap(v, first, last, c);
                sort_heap(v, first, last, c);
                return;
            }
            let mid = first + ((last - first) >> 1);
            guess_median(v, first, mid, last - 1, c);
            let (m0, m1) = partition_by_pivot(v, first, mid, last, c);
            ideal = (ideal >> 1) + (ideal >> 2);
            if m0 - first < last - m1 {
                sort_unchecked(v, first, m0, ideal, c);
                first = m1;
            } else {
                sort_unchecked(v, m1, last, ideal, c);
                last = m0;
            }
        }
    }
    pub(super) fn sort<T: Copy>(v: &mut [T], c: C<T>) {
        let n = v.len();
        sort_unchecked(v, 0, n, n as isize, c);
    }
    /// `_Nth_element_unchecked`. The median-of-medians path MSVC takes on pathological input
    /// (`_Nth_element_median_of_medians`) was not ported; there it falls back to insertion sort (the nth value is the same,
    /// the placement of equal elements may differ).
    pub(super) fn nth_element<T: Copy>(v: &mut [T], nth: usize, c: C<T>) {
        let (mut first, mut last) = (0usize, v.len());
        if nth == last {
            return;
        }
        let mut ideal = (last - first) as isize;
        loop {
            let len = last - first;
            if len <= ISORT_MAX || ideal < (len >> 1) as isize {
                insertion_sort(v, first, last, c);
                return;
            }
            let mid = first + (len >> 1);
            guess_median(v, first, mid, last - 1, c);
            let (m0, m1) = partition_by_pivot(v, first, mid, last, c);
            if m1 <= nth {
                first = m1;
            } else if m0 <= nth {
                return;
            } else {
                last = m0;
            }
            ideal = (ideal >> 1) + (ideal >> 2);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NS: [usize; 27] = [
        0, 1, 2, 3, 4, 5, 6, 7, 8, 15, 16, 17, 23, 24, 25, 31, 32, 33, 40, 41, 60, 64, 100, 129,
        150, 300, 1000,
    ];
    const KS: [u32; 5] = [2, 3, 5, 17, 1000];

    /// Same inputs and same output format as `docker/cxxsort_ref.cpp`.
    fn dump(stl: Stl) -> Vec<String> {
        let mut x: u32 = 12345;
        let mut out = vec![];
        for kind in 0..2 {
            for &k in &KS {
                for &n in &NS {
                    let v: Vec<(u32, usize)> = (0..n)
                        .map(|i| {
                            x = x.wrapping_mul(1103515245).wrapping_add(12345);
                            ((x >> 16) % k, i)
                        })
                        .collect();
                    let mut p = v.clone();
                    if kind == 0 {
                        sort_with(stl, &mut p, |a, b| a.0 < b.0);
                    } else {
                        heap_sort_with(stl, &mut p, |a, b| a.0 < b.0);
                    }
                    assert!(
                        p.windows(2).all(|w| w[0].0 <= w[1].0),
                        "{stl:?} not sorted k={k} n={n}"
                    );
                    let mut s = format!("{} {k} {n}:", if kind == 0 { "sort" } else { "heap" });
                    for e in &p {
                        s += &format!(" {}", e.1);
                    }
                    out.push(s);
                }
            }
        }
        out
    }

    /// The "nth" lines of `docker/cxxsort_ref.cpp` (the LCG continues where it left off after the sort/heap lines).
    /// libc++ can only be produced when the platform is libc++ (`crate::page::sort::nth_element`).
    fn dump_nth(stl: Stl) -> Option<Vec<String>> {
        let mut x: u32 = 12345;
        // the LCG steps consumed by the sort/heap lines
        for _ in 0..2 * KS.len() {
            for &n in &NS {
                for _ in 0..n {
                    x = x.wrapping_mul(1103515245).wrapping_add(12345);
                }
            }
        }
        let mut out = vec![];
        for &k in &KS {
            for &n in &NS {
                let mut p: Vec<(u32, usize)> = (0..n)
                    .map(|i| {
                        x = x.wrapping_mul(1103515245).wrapping_add(12345);
                        ((x >> 16) % k, i)
                    })
                    .collect();
                match stl {
                    Stl::Libcxx if STL == Stl::Libcxx => {
                        crate::page::sort::nth_element(&mut p, n / 2, |a, b| a.0 < b.0)
                    }
                    Stl::Libcxx => return None,
                    _ => nth_element_with(stl, &mut p, n / 2, |a, b| a.0 < b.0),
                }
                if n > 0 {
                    assert!(
                        p[..n / 2].iter().all(|e| e.0 <= p[n / 2].0)
                            && p[n / 2..].iter().all(|e| e.0 >= p[n / 2].0)
                    );
                }
                let mut s = format!("nth {k} {n}:");
                for e in &p {
                    s += &format!(" {}", e.1);
                }
                out.push(s);
            }
        }
        Some(out)
    }

    const FNV_NTH_LIBCXX: u64 = 0x060c_00b0_1614_5bff;
    const FNV_NTH_LIBSTDCXX: u64 = 0xc89a_0e44_2289_9785;

    #[test]
    fn nth_element_matches_real_output() {
        assert_eq!(fnv(&dump_nth(Stl::Libstdcxx).unwrap()), FNV_NTH_LIBSTDCXX);
        if let Some(d) = dump_nth(Stl::Libcxx) {
            assert_eq!(fnv(&d), FNV_NTH_LIBCXX);
        }
        dump_nth(Stl::Msvc).unwrap();
    }

    /// FNV-1a 64 (lines with '\n')
    fn fnv(lines: &[String]) -> u64 {
        let mut h = 0xcbf2_9ce4_8422_2325u64;
        for l in lines {
            for b in l.bytes().chain(std::iter::once(b'\n')) {
                h ^= b as u64;
                h = h.wrapping_mul(0x100_0000_01b3);
            }
        }
        h
    }

    /// Summaries of the real library outputs (docker/cxxsort_ref.cpp):
    /// libc++: macOS Xcode 26 (Apple clang 17); libstdc++: Ubuntu 24.04 GCC 13.3.
    const FNV_LIBCXX: u64 = 0x4990_cb7b_0317_0fdf;
    const FNV_LIBSTDCXX: u64 = 0xf380_7ac7_1deb_b815;

    #[test]
    fn libcxx_matches_real_output() {
        assert_eq!(fnv(&dump(Stl::Libcxx)), FNV_LIBCXX);
    }

    #[test]
    fn libstdcxx_matches_real_output() {
        assert_eq!(fnv(&dump(Stl::Libstdcxx)), FNV_LIBSTDCXX);
    }

    /// MSVC STL: the real compiler is not available locally. This summary is the output of a bit-exact copy of the
    /// `_Sort_unchecked` / `_Make_heap_unchecked` / `_Sort_heap_unchecked` functions from the microsoft/STL `main`
    /// source with the macros expanded, compiled with clang (real MSVC: Windows CI).
    const FNV_MSVC_SOURCE: u64 = 0xac34_b643_af21_48df;

    #[test]
    fn msvc_matches_source_copy() {
        assert_eq!(fnv(&dump(Stl::Msvc)), FNV_MSVC_SOURCE);
    }

    #[test]
    fn msvc_sorted_and_permutation() {
        for l in dump(Stl::Msvc) {
            let (_, rest) = l.split_once(':').unwrap();
            let mut idx: Vec<usize> = rest
                .split_whitespace()
                .map(|t| t.parse().unwrap())
                .collect();
            let n = idx.len();
            idx.sort();
            assert_eq!(idx, (0..n).collect::<Vec<_>>());
        }
    }

    /// `TESSEROXIDE_CXXSORT_REF=<file>`: this target's default [`STL`] is compared line by line against
    /// the platform's real C++ output (docker/cxxsort_ref.cpp) (on CI, on every platform).
    #[test]
    fn platform_ref_file() {
        let Some(p) = std::env::var_os("TESSEROXIDE_CXXSORT_REF") else {
            return;
        };
        // TESSEROXIDE_CXXSORT_STL=libcxx|libstdcxx|msvc: compare against another library instead of the default
        let stl = match std::env::var("TESSEROXIDE_CXXSORT_STL").as_deref() {
            Ok("libcxx") => Stl::Libcxx,
            Ok("libstdcxx") => Stl::Libstdcxx,
            Ok("msvc") => Stl::Msvc,
            _ => STL,
        };
        let want = std::fs::read_to_string(p).unwrap();
        let mut got = dump(stl);
        let want: Vec<&str> = want.lines().collect();
        // nth lines (absent from old reference files)
        if want.len() > got.len() {
            got.extend(dump_nth(stl).expect("libc++ nth_element only on the libc++ platform"));
        }
        assert_eq!(want.len(), got.len());
        for (g, w) in got.iter().zip(&want) {
            assert_eq!(g.trim_end(), w.trim_end(), "{stl:?}");
        }
    }

    // ---- extended vectors: `docker/cxxsort_vectors.cpp` (same generator, same line format) ----

    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let mut z = self.0;
            z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            z ^ (z >> 31)
        }
        fn below(&mut self, m: u64) -> u32 {
            (self.next() % m) as u32
        }
    }

    const ND: u32 = 13;

    fn vkeys(r: &mut Rng, n: usize, d: u32) -> Vec<u32> {
        (0..n)
            .map(|i| match d {
                0 => r.next() as u32,
                1 => 7,
                2 => r.below(2),
                3 => r.below(3),
                4 => r.below(5),
                5 => r.below(n as u64 + 1),
                6 => i as u32,
                7 => (n - 1 - i) as u32,
                8 => i.min(n - 1 - i) as u32,
                9 => (i % 7) as u32,
                10 => (i / 3) as u32,
                11 => ((n - i) / 4) as u32,
                _ => r.below(4) * 1000,
            })
            .collect()
    }

    fn fnv_str(mut h: u64, s: &str) -> u64 {
        for b in s.bytes() {
            h ^= b as u64;
            h = h.wrapping_mul(0x100_0000_01b3);
        }
        h
    }

    fn vids(v: &[u32]) -> String {
        let s: String = v.iter().map(|x| format!(" {x}")).collect();
        if v.len() <= 2000 {
            s
        } else {
            format!(" #{:016x}", fnv_str(0xcbf2_9ce4_8422_2325, &s))
        }
    }

    /// op: 0 sort, 1 make_heap + sort_heap, 2 nth_element at `at`; returns the original indices.
    fn vrun(stl: Stl, keys: &[u32], op: usize, at: usize) -> Vec<u32> {
        let mut v: Vec<(u32, u32)> = keys
            .iter()
            .enumerate()
            .map(|(i, &k)| (k, i as u32))
            .collect();
        let less = |a: &(u32, u32), b: &(u32, u32)| a.0 < b.0;
        match op {
            0 => sort_with(stl, &mut v, less),
            1 => heap_sort_with(stl, &mut v, less),
            _ => nth_element_with(stl, &mut v, at, less),
        }
        v.iter().map(|e| e.1).collect()
    }

    fn vhead(cat: &str, op: usize, n: usize, a: u64, b: u64) -> String {
        format!("{cat} {} {n} {a} {b}:", ["sort", "heap", "nth"][op])
    }

    /// McIlroy's adversary against `sort` (op 0) / `nth_element` at `at` (op 2): (keys, comparisons).
    fn antiqsort(stl: Stl, n: usize, op: usize, at: usize) -> (Vec<u32>, u64) {
        use std::cell::Cell;
        const GAS: u32 = u32::MAX;
        let val: Vec<Cell<u32>> = (0..n).map(|_| Cell::new(GAS)).collect();
        let (nsolid, cand, nc) = (Cell::new(0u32), Cell::new(0usize), Cell::new(0u64));
        let less = |a: &u32, b: &u32| {
            let (x, y) = (*a as usize, *b as usize);
            nc.set(nc.get() + 1);
            if val[x].get() == GAS && val[y].get() == GAS {
                val[if x == cand.get() { x } else { y }].set(nsolid.get());
                nsolid.set(nsolid.get() + 1);
            }
            if val[x].get() == GAS {
                cand.set(x);
            } else if val[y].get() == GAS {
                cand.set(y);
            }
            val[x].get() < val[y].get()
        };
        let mut ids: Vec<u32> = (0..n as u32).collect();
        if op == 0 {
            sort_with(stl, &mut ids, less);
        } else {
            nth_element_with(stl, &mut ids, at, less);
        }
        (val.iter().map(Cell::get).collect(), nc.get())
    }

    /// (category, line) in the order of `docker/cxxsort_vectors.cpp` (without the `hash` category,
    /// which is checked in `render::tests`).
    fn vectors(stl: Stl) -> Vec<(&'static str, String)> {
        let mut out = vec![];
        let mut r = Rng(0x5eed);
        for n in 0..=40 {
            for d in 0..ND {
                for rep in 0..3 {
                    let k = vkeys(&mut r, n, d);
                    for op in 0..2 {
                        out.push((
                            "small",
                            vhead("small", op, n, d as u64, rep) + &vids(&vrun(stl, &k, op, 0)),
                        ));
                    }
                }
            }
        }
        for n in 1..=40 {
            for d in 0..ND {
                for _rep in 0..2 {
                    let k = vkeys(&mut r, n, d);
                    for at in 0..=n {
                        out.push((
                            "nth",
                            vhead("nth", 2, n, d as u64, at as u64) + &vids(&vrun(stl, &k, 2, at)),
                        ));
                    }
                }
            }
        }
        for n in [3, 4, 5, 15, 16, 17, 18, 31, 32, 33, 34, 48, 49] {
            for rep in 0..300u64 {
                let d = (rep % ND as u64) as u32;
                let k = vkeys(&mut r, n, d);
                let at = r.below(n as u64) as usize;
                for op in 0..3 {
                    let b = if op == 2 { at as u64 } else { rep };
                    out.push((
                        "thresh",
                        vhead("thresh", op, n, d as u64, b) + &vids(&vrun(stl, &k, op, at)),
                    ));
                }
            }
        }
        for n in [1000, 4097, 20000, 100000] {
            for d in 0..ND {
                let k = vkeys(&mut r, n, d);
                for op in 0..2 {
                    out.push((
                        "large",
                        vhead("large", op, n, d as u64, 0) + &vids(&vrun(stl, &k, op, 0)),
                    ));
                }
                for at in [0, n / 3, n / 2, n - 1] {
                    out.push((
                        "large",
                        vhead("large", 2, n, d as u64, at as u64) + &vids(&vrun(stl, &k, 2, at)),
                    ));
                }
            }
        }
        for n in [17, 18, 33, 64, 100, 257, 1000, 4096, 20000] {
            for op in [0, 2] {
                let ats = if op == 0 {
                    vec![n / 2]
                } else {
                    vec![n / 2, n / 3, 0, 1, n - 2, n - 1]
                };
                for at in ats {
                    let (k, nc) = antiqsort(stl, n, op, at);
                    out.push(("anti", vhead("anti", op, n, at as u64, nc) + &vids(&k)));
                    for op2 in 0..3 {
                        out.push((
                            "anti",
                            vhead("antifix", op2, n, at as u64, op as u64)
                                + &vids(&vrun(stl, &k, op2, at)),
                        ));
                    }
                    let half: Vec<u32> = k.iter().map(|x| x / 2).collect();
                    for op2 in 0..3 {
                        out.push((
                            "anti",
                            vhead("antitie", op2, n, at as u64, op as u64)
                                + &vids(&vrun(stl, &half, op2, at)),
                        ));
                    }
                }
            }
        }
        out
    }

    /// FNV-1a summaries of `docker/cxxsort_vectors.cpp` run against GNU libstdc++
    /// (Ubuntu 24.04, GCC 13.3, aarch64): the `fnv <category>` lines of its output.
    const VECTORS_LIBSTDCXX: [(&str, u64); 5] = [
        ("small", 0x4e9f_5fe2_4a2e_92f1),
        ("nth", 0x3a4c_fbf7_7dc7_2deb),
        ("thresh", 0x7bb3_c058_ad57_4fee),
        ("large", 0xe8ad_f60c_6bdd_2d44),
        ("anti", 0x5a29_2ad9_202b_57e3),
    ];

    #[test]
    fn extended_vectors_match_real_output() {
        let lines = vectors(Stl::Libstdcxx);
        for (cat, want) in VECTORS_LIBSTDCXX {
            let got = lines
                .iter()
                .filter(|l| l.0 == cat)
                .fold(0xcbf2_9ce4_8422_2325, |h, l| {
                    fnv_str(fnv_str(h, &l.1), "\n")
                });
            assert_eq!(got, want, "libstdc++ {cat}: {got:016x}");
        }
        // TESSEROXIDE_CXXSORT_VECTORS=<generator output>: line-by-line comparison (to locate a difference)
        if let Some(p) = std::env::var_os("TESSEROXIDE_CXXSORT_VECTORS") {
            let want = std::fs::read_to_string(p).unwrap();
            let want: Vec<&str> = want
                .lines()
                .filter(|l| !l.starts_with("fnv ") && !l.starts_with("hash "))
                .collect();
            assert_eq!(want.len(), lines.len());
            for (g, w) in lines.iter().zip(want) {
                assert_eq!(g.1, w);
            }
        }
    }

    #[test]
    fn stl_per_target() {
        if cfg!(target_os = "macos") {
            assert_eq!(STL, Stl::Libcxx);
        }
        if cfg!(all(target_os = "linux", target_env = "gnu")) {
            assert_eq!(STL, Stl::Libstdcxx);
        }
        if cfg!(all(windows, target_env = "msvc")) {
            assert_eq!(STL, Stl::Msvc);
        }
    }
}
