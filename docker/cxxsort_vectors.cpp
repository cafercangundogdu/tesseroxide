// Extended reference vectors for src/cxxsort.rs (`extended_vectors_match_real_output`): records the
// order in which the platform's C++ standard library std::sort, std::make_heap + std::sort_heap and
// std::nth_element place elements, over inputs chosen to reach every branch of the algorithms:
//   small   n = 0..40, 13 key distributions (heavy ties, sorted, reversed, organ pipe, ...)
//   nth     nth_element at every position, n = 1..40
//   thresh  sizes around the insertion-sort thresholds (3/4, 15..18, 31..34, 48/49)
//   large   n = 1000 .. 100000 (lines with more than 2000 elements print a 64-bit FNV-1a of the ids)
//   anti    McIlroy's adaptive adversary ("A killer adversary for quicksort", 1999) run against
//           std::sort / std::nth_element: it decides comparison results lazily and so produces an
//           input that drives the partitioning into its worst case (exhausting the depth limit);
//           the recorded input is then sorted/heap-sorted/nth-selected as a fixed input, also with
//           its keys halved (ties on the depth-limit path)
//   hash    std::hash<std::string> for lengths 0..64 and some long strings, bytes 0..255
// Output: one line per case, then "fnv <category> <hex>" (FNV-1a 64 over the category's lines,
// each with '\n'); the Rust test produces the same lines and compares the summaries.
//
// Usage:  c++ -O2 -std=c++17 docker/cxxsort_vectors.cpp -o /tmp/cxxsort_vectors && /tmp/cxxsort_vectors > vec.txt
//            TESSEROXIDE_CXXSORT_VECTORS=vec.txt cargo test --release --lib cxxsort   (line-by-line diff)
#include <algorithm>
#include <cstdint>
#include <cstdio>
#include <functional>
#include <map>
#include <string>
#include <vector>

struct Rng {
  uint64_t s;
  uint64_t next() {
    s += 0x9e3779b97f4a7c15ull;
    uint64_t z = s;
    z = (z ^ (z >> 30)) * 0xbf58476d1ce4e5b9ull;
    z = (z ^ (z >> 27)) * 0x94d049bb133111ebull;
    return z ^ (z >> 31);
  }
  uint32_t below(uint64_t m) { return static_cast<uint32_t>(next() % m); }
};

struct E {
  uint32_t key;
  uint32_t idx;
};

static const int ND = 13;

static std::vector<uint32_t> keys(Rng &r, size_t n, int d) {
  std::vector<uint32_t> k(n);
  for (size_t i = 0; i < n; ++i) {
    switch (d) {
    case 0:
      k[i] = static_cast<uint32_t>(r.next());
      break;
    case 1:
      k[i] = 7;
      break;
    case 2:
      k[i] = r.below(2);
      break;
    case 3:
      k[i] = r.below(3);
      break;
    case 4:
      k[i] = r.below(5);
      break;
    case 5:
      k[i] = r.below(n + 1);
      break;
    case 6:
      k[i] = static_cast<uint32_t>(i);
      break;
    case 7:
      k[i] = static_cast<uint32_t>(n - 1 - i);
      break;
    case 8:
      k[i] = static_cast<uint32_t>(std::min(i, n - 1 - i));
      break;
    case 9:
      k[i] = static_cast<uint32_t>(i % 7);
      break;
    case 10:
      k[i] = static_cast<uint32_t>(i / 3);
      break;
    case 11:
      k[i] = static_cast<uint32_t>((n - i) / 4);
      break;
    default:
      k[i] = r.below(4) * 1000;
      break;
    }
  }
  return k;
}

static uint64_t fnv_bytes(uint64_t h, const std::string &s) {
  for (unsigned char c : s) {
    h ^= c;
    h *= 0x100000001b3ull;
  }
  return h;
}

static std::map<std::string, uint64_t> sums;
static std::vector<std::string> order;

static void emit(const std::string &cat, const std::string &line) {
  if (!sums.count(cat)) {
    sums[cat] = 0xcbf29ce484222325ull;
    order.push_back(cat);
  }
  sums[cat] = fnv_bytes(sums[cat], line + "\n");
  std::fputs(line.c_str(), stdout);
  std::fputc('\n', stdout);
}

// " i0 i1 ..." or, for more than 2000 elements, " #<fnv of the decimal ids>"
static std::string ids(const std::vector<uint32_t> &v) {
  std::string s;
  for (uint32_t x : v)
    s += " " + std::to_string(x);
  if (v.size() <= 2000)
    return s;
  char b[32];
  std::snprintf(b, sizeof b, " #%016llx",
                static_cast<unsigned long long>(fnv_bytes(0xcbf29ce484222325ull, s)));
  return b;
}

static std::vector<E> mk(const std::vector<uint32_t> &k) {
  std::vector<E> v(k.size());
  for (size_t i = 0; i < k.size(); ++i)
    v[i] = E{k[i], static_cast<uint32_t>(i)};
  return v;
}

// op: 0 sort, 1 heap (make_heap + sort_heap), 2 nth_element at `at`
static std::vector<uint32_t> run(std::vector<E> v, int op, size_t at) {
  auto less = [](const E &a, const E &b) { return a.key < b.key; };
  if (op == 0) {
    std::sort(v.begin(), v.end(), less);
  } else if (op == 1) {
    std::make_heap(v.begin(), v.end(), less);
    std::sort_heap(v.begin(), v.end(), less);
  } else {
    std::nth_element(v.begin(), v.begin() + at, v.end(), less);
  }
  std::vector<uint32_t> out(v.size());
  for (size_t i = 0; i < v.size(); ++i)
    out[i] = v[i].idx;
  return out;
}

static const char *OPS[] = {"sort", "heap", "nth"};

static std::string head(const char *cat, int op, size_t n, long a, long b) {
  return std::string(cat) + " " + OPS[op] + " " + std::to_string(n) + " " + std::to_string(a) +
         " " + std::to_string(b) + ":";
}

// McIlroy's adversary; op 0 = sort, 2 = nth_element at `at`. Returns the keys; *ncmp = comparisons.
static std::vector<uint32_t> antiqsort(size_t n, int op, size_t at, uint64_t *ncmp) {
  const uint32_t GAS = 0xffffffffu;
  std::vector<uint32_t> val(n, GAS);
  uint32_t nsolid = 0;
  size_t cand = 0;
  uint64_t nc = 0;
  auto less = [&](uint32_t x, uint32_t y) {
    ++nc;
    if (val[x] == GAS && val[y] == GAS)
      val[x == cand ? x : y] = nsolid++;
    if (val[x] == GAS)
      cand = x;
    else if (val[y] == GAS)
      cand = y;
    return val[x] < val[y];
  };
  std::vector<uint32_t> ids(n);
  for (size_t i = 0; i < n; ++i)
    ids[i] = static_cast<uint32_t>(i);
  if (op == 0)
    std::sort(ids.begin(), ids.end(), less);
  else
    std::nth_element(ids.begin(), ids.begin() + at, ids.end(), less);
  *ncmp = nc;
  return val;
}

int main() {
  Rng r{0x5eed};
  // small
  for (size_t n = 0; n <= 40; ++n)
    for (int d = 0; d < ND; ++d)
      for (int rep = 0; rep < 3; ++rep) {
        auto v = mk(keys(r, n, d));
        for (int op = 0; op < 2; ++op)
          emit("small", head("small", op, n, d, rep) + ids(run(v, op, 0)));
      }
  // nth at every position
  for (size_t n = 1; n <= 40; ++n)
    for (int d = 0; d < ND; ++d)
      for (int rep = 0; rep < 2; ++rep) {
        auto v = mk(keys(r, n, d));
        for (size_t at = 0; at <= n; ++at)
          emit("nth", head("nth", 2, n, d, static_cast<long>(at)) + ids(run(v, 2, at)));
      }
  // thresholds
  const size_t tn[] = {3, 4, 5, 15, 16, 17, 18, 31, 32, 33, 34, 48, 49};
  for (size_t n : tn)
    for (int rep = 0; rep < 300; ++rep) {
      int d = rep % ND;
      auto v = mk(keys(r, n, d));
      size_t at = r.below(n);
      for (int op = 0; op < 3; ++op)
        emit("thresh",
             head("thresh", op, n, d, op == 2 ? static_cast<long>(at) : rep) + ids(run(v, op, at)));
    }
  // large
  const size_t ln[] = {1000, 4097, 20000, 100000};
  for (size_t n : ln)
    for (int d = 0; d < ND; ++d) {
      auto v = mk(keys(r, n, d));
      for (int op = 0; op < 2; ++op)
        emit("large", head("large", op, n, d, 0) + ids(run(v, op, 0)));
      const size_t ats[] = {0, n / 3, n / 2, n - 1};
      for (size_t at : ats)
        emit("large", head("large", 2, n, d, static_cast<long>(at)) + ids(run(v, 2, at)));
    }
  // adversary
  const size_t an[] = {17, 18, 33, 64, 100, 257, 1000, 4096, 20000};
  for (size_t n : an)
    for (int op = 0; op <= 2; op += 2) {
      std::vector<size_t> ats = {n / 2};
      if (op == 2) {
        ats.push_back(n / 3);
        ats.push_back(0);
        ats.push_back(1);
        ats.push_back(n - 2);
        ats.push_back(n - 1);
      }
      for (size_t at : ats) {
        uint64_t nc = 0;
        auto k = antiqsort(n, op, at, &nc);
        emit("anti", head("anti", op, n, static_cast<long>(at), static_cast<long>(nc)) + ids(k));
        auto v = mk(k);
        for (int op2 = 0; op2 < 3; ++op2)
          emit("anti", head("antifix", op2, n, static_cast<long>(at), op) + ids(run(v, op2, at)));
        for (auto &e : v)
          e.key /= 2;
        for (int op2 = 0; op2 < 3; ++op2)
          emit("anti", head("antitie", op2, n, static_cast<long>(at), op) + ids(run(v, op2, at)));
      }
    }
  // std::hash<std::string> (own generator: checked by a test in src/render)
  Rng hr{0x4a5b};
  std::vector<size_t> hl;
  for (size_t l = 0; l <= 64; ++l)
    hl.push_back(l);
  for (size_t l : {100, 255, 256, 257, 1000, 4096, 65536})
    hl.push_back(l);
  for (int pass = 0; pass < 2; ++pass)
    for (size_t l : hl) {
      std::string s(l, '\0');
      for (size_t i = 0; i < l; ++i)
        s[i] = pass == 0 ? static_cast<char>(hr.next()) : static_cast<char>('a' + (i * 7 + l) % 26);
      emit("hash", "hash " + std::to_string(pass) + " " + std::to_string(l) + ": " +
                       std::to_string(std::hash<std::string>{}(s)));
    }
  for (auto &c : order)
    std::printf("fnv %s %016llx\n", c.c_str(), static_cast<unsigned long long>(sums[c]));
  return 0;
}
