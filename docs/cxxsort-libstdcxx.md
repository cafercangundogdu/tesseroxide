# Element order of the `libstdcxx` sort module

C++ does not define the order in which `std::sort`, `std::nth_element`,
`std::make_heap` and `std::sort_heap` leave elements that compare equal, and
Tesseract's output depends on it. `src/cxxsort.rs` therefore has one module per
C++ standard library. This page describes the module `libstdcxx`, which is used
on the targets where Tesseract is normally built with GCC (Linux, MinGW).

Notation: half-open index ranges `[first, last)`; `comp(x, y)` is the strict
"x goes before y" predicate. Names that start with `__` are functions of the
HP/SGI STL 3.x (`stl_algo.h`, `stl_heap.h`), from which the module is derived.

## 1. Algorithms taken from the HP/SGI STL

- Insertion sorts: `__insertion_sort` (with `__linear_insert`),
  `__unguarded_insertion_sort` and `__final_insertion_sort`, with the threshold
  constant 16.
- The scanning and swapping loop of `__unguarded_partition` (given a pivot).
- The comparison tree of `__median(a, b, c, comp)`: which of three elements is
  chosen, including when some of them compare equal.
- The depth limit: `2 * floor(log2(n))` for a range of `n` elements.
- The introsort driver: loop while the range is longer than 16; when the depth
  limit has reached zero, heap-sort the current range and stop; otherwise
  decrement the limit, partition, recurse into the right part `[cut, last)` and
  continue the loop on the left part `[first, cut)`. After the driver, one final
  insertion sort pass over the whole range. An empty range is left untouched.
- The heap algorithms: `__push_heap`, `__adjust_heap`, `__pop_heap`,
  `make_heap`, `sort_heap`, and the selection phase of `partial_sort`. The heap
  sort at depth exhaustion is `make_heap` followed by `sort_heap` on that range.

## 2. Partition step

`sort` and `nth_element` use the same partition step on a range `[first, last)`,
with `mid = first + (last - first) / 2`:

1. The candidates are the elements at `first + 1`, `mid` and `last - 1`.
2. `__median` chooses one of them, with the operands in that order.
3. The chosen element is swapped with the element at `first`, where it stays as
   the pivot.
4. The loop of `__unguarded_partition` runs on `[first + 1, last)` against the
   pivot. The index it returns is the `cut`. The pivot is not moved to the cut
   afterwards, so it remains in the left part.

## 3. `nth_element(first, nth, last)`

1. If the range is empty or `nth == last`, nothing is done.
2. The depth limit starts at `2 * floor(log2(last - first))`.
3. While `last - first > 3`:
   - If the depth limit is zero, the rest is done by heap selection: with
     `middle = nth + 1`, `make_heap` builds a heap over `[first, middle)`; then,
     for each `i` from `middle` to `last - 1` in increasing order, if
     `comp(v[i], v[first])`, `v[i]` receives the heap top and its old value is
     sifted into the heap from the root. Finally `v[first]` and `v[nth]` are
     swapped.
   - Otherwise the depth limit is decremented and one partition step (section 2)
     gives `cut`; if `cut <= nth`, `first` becomes `cut`, otherwise `last` does.
4. `__insertion_sort` sorts the remaining range (at most 3 elements).

## 4. `std::hash<std::string>` (64-bit)

The value is the public-domain `MurmurHash64A(data, len, seed)` by Austin
Appleby (`MurmurHash2.cpp` of the SMHasher project) with `seed = 0xc70f6907`,
bytes read as little-endian 64-bit words. It is implemented in
`src/render/pagexml.rs` (`libstdcxx_hash`).

## 5. Tests

`docker/cxxsort_ref.cpp` and `docker/cxxsort_vectors.cpp` call the standard
functions and print the resulting order for inputs with many equal keys, for
every size up to 40, sizes around the thresholds and large sizes, for
`nth_element` at every position, and for inputs that exhaust the depth limit of
`sort` and `nth_element` (made by an adaptive adversary comparator). The tests
in `src/cxxsort.rs` and `src/render/tests.rs` compare the Rust code with the
output of these programs built with GCC 13.3 (Ubuntu 24.04). CI repeats the
comparison with `docker/cxxsort_ref.cpp` on its Linux runners.
