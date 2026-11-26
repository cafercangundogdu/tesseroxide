#include <tesseract/baseapi.h>
#include <leptonica/allheaders.h>
#include <chrono>
#include <cstdio>
#include <cstdlib>
#include <string>
#include <vector>
#include <fstream>
#include <sstream>
#include <algorithm>
using clk = std::chrono::steady_clock;
static std::string rd(const std::string &p) {
  std::ifstream f(p);
  std::stringstream s;
  s << f.rdbuf();
  return s.str();
}
static int lev(const std::string &a, const std::string &b) {
  std::vector<int> p(b.size() + 1), c(b.size() + 1);
  for (size_t j = 0; j <= b.size(); j++)
    p[j] = j;
  for (size_t i = 1; i <= a.size(); i++) {
    c[0] = i;
    for (size_t j = 1; j <= b.size(); j++)
      c[j] = std::min({p[j] + 1, c[j - 1] + 1, p[j - 1] + (a[i - 1] != b[j - 1])});
    std::swap(p, c);
  }
  return p[b.size()];
}
static std::string norm(std::string s) {
  std::string o;
  bool sp = false;
  for (char ch : s) {
    if (isspace((unsigned char)ch)) {
      sp = true;
      continue;
    }
    if (sp && !o.empty())
      o += ' ';
    sp = false;
    o += ch;
  }
  return o;
}
int main(int argc, char **argv) {
  // bench <tessdata> <lang> <psm> <reps> <img...>   env: NOINV=1 NODICT=1
  const char *td = argv[1];
  const char *lang = argv[2];
  int psm = atoi(argv[3]);
  int reps = atoi(argv[4]);
  tesseract::TessBaseAPI api;
  std::vector<std::string> vn, vv;
  if (getenv("NODICT")) {
    vn = {"load_system_dawg", "load_freq_dawg"};
    vv = {"0", "0"};
  }
  auto t0 = clk::now();
  if (api.Init(td, lang, tesseract::OEM_LSTM_ONLY, nullptr, 0, &vn, &vv, false)) {
    puts("init fail");
    return 1;
  }
  double tinit = std::chrono::duration<double, std::milli>(clk::now() - t0).count();
  api.SetPageSegMode((tesseract::PageSegMode)psm);
  if (getenv("NOINV"))
    api.SetVariable("tessedit_do_invert", "0");
  long err = 0, tot = 0;
  std::vector<double> ts;
  for (int a = 5; a < argc; a++) {
    Pix *pix = pixRead(argv[a]);
    std::string gtp = argv[a];
    gtp = gtp.substr(0, gtp.size() - 4) + ".gt";
    std::string gt = norm(rd(gtp));
    for (int r = 0; r < reps; r++) {
      auto s = clk::now();
      api.SetImage(pix);
      char *txt = api.GetUTF8Text();
      ts.push_back(std::chrono::duration<double, std::milli>(clk::now() - s).count());
      if (r == 0) {
        std::string o = norm(txt);
        err += lev(o, gt);
        tot += gt.size();
        if (getenv("SHOW"))
          printf("%s\n", o.c_str());
      }
      delete[] txt;
    }
    pixDestroy(&pix);
  }
  std::sort(ts.begin(), ts.end());
  printf("init=%.1fms  n=%zu  p50=%.2fms  p90=%.2fms  min=%.2fms  CER=%.3f%%\n", tinit, ts.size(),
         ts[ts.size() / 2], ts[ts.size() * 9 / 10], ts[0], 100.0 * err / tot);
}
