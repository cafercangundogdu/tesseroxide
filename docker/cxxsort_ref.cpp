// Reference generator for src/cxxsort.rs: prints the order in which the platform's C++ standard
// library std::sort and std::make_heap + std::sort_heap place EQUAL-KEYED elements.
// Output format (per line): "<kind> <k> <n>: <original indices...>"   kind = sort | heap
// Input: 32 bit LCG (x = x*1103515245 + 12345), key = (x >> 16) % k  -> plenty of equality.
//
// Usage:  c++ -O2 -std=c++17 docker/cxxsort_ref.cpp -o /tmp/cxxsort_ref && /tmp/cxxsort_ref > ref.txt
//            TESSEROXIDE_CXXSORT_REF=ref.txt cargo test --release --lib cxxsort
// (MSVC: cl /O2 /EHsc /std:c++17 docker\cxxsort_ref.cpp)
#include <algorithm>
#include <cstdint>
#include <cstdio>
#include <vector>

struct E {
  int key;
  int idx;
};

int main() {
  const int ns[] = {0,  1,  2,  3,  4,  5,  6,  7,  8,   15,  16,  17,  23,  24,
                    25, 31, 32, 33, 40, 41, 60, 64, 100, 129, 150, 300, 1000};
  const int ks[] = {2, 3, 5, 17, 1000};
  uint32_t x = 12345;
  for (int kind = 0; kind < 2; ++kind) {
    for (int k : ks) {
      for (int n : ns) {
        std::vector<E> v(n);
        for (int i = 0; i < n; ++i) {
          x = x * 1103515245u + 12345u;
          v[i] = E{static_cast<int>((x >> 16) % static_cast<uint32_t>(k)), i};
        }
        // Pointer array + lambda comparator as in Tesseract (ELIST::sort, recodebeam)
        std::vector<const E *> p(n);
        for (int i = 0; i < n; ++i)
          p[i] = &v[i];
        auto less = [](const E *a, const E *b) { return a->key < b->key; };
        if (kind == 0) {
          std::sort(p.begin(), p.end(), less);
        } else {
          std::make_heap(p.begin(), p.end(), less);
          std::sort_heap(p.begin(), p.end(), less);
        }
        std::printf("%s %d %d:", kind == 0 ? "sort" : "heap", k, n);
        for (auto *e : p)
          std::printf(" %d", e->idx);
        std::printf("\n");
      }
    }
  }
  // std::nth_element (n/2-th element): placement of equal-keyed elements
  for (int k : ks) {
    for (int n : ns) {
      std::vector<E> v(n);
      for (int i = 0; i < n; ++i) {
        x = x * 1103515245u + 12345u;
        v[i] = E{static_cast<int>((x >> 16) % static_cast<uint32_t>(k)), i};
      }
      std::vector<const E *> p(n);
      for (int i = 0; i < n; ++i)
        p[i] = &v[i];
      auto less = [](const E *a, const E *b) { return a->key < b->key; };
      std::nth_element(p.begin(), p.begin() + n / 2, p.end(), less);
      std::printf("nth %d %d:", k, n);
      for (auto *e : p)
        std::printf(" %d", e->idx);
      std::printf("\n");
    }
  }
  return 0;
}
